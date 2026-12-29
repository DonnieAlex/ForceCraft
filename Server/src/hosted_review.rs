//! Optional server-side review store for shared change review.
//!
//! The feature is off unless `FORCECRAFT_REVIEW_SERVICE=1` is set. While off,
//! `open` still reads the state file so corruption is never ignored, but every
//! mutating operation refuses with an explicit opt-in error and every read
//! behaves as if no hosted reviews exist. That keeps local-only deployments
//! unchanged.
//!
//! State lives in `<root>/reviews.json` and is replaced by an atomic rename of
//! a temporary file written with mode `0600` on Unix. Numbers are assigned from
//! monotone counters in the state file; no wall-clock timestamps are recorded.
//! If the file is missing, a fresh empty store is created on the first write.
//! If it exists but is unreadable, malformed or violates the bounds below,
//! `open` fails closed with an error instead of starting from an empty store.
//!
//! Role rules enforced by this module (the server authenticates the actor
//! before calling in):
//!
//! - Creating a review needs a non-empty owner and at least one reviewer who is
//!   not the owner.
//! - Reading, commenting, adding changes and changing state are restricted to
//!   the owner and the listed reviewers.
//! - For a gated review, only a listed reviewer other than the owner may set
//!   the state to `Approved`. The owner and listed reviewers may reject or
//!   reopen a review.
//! - `submit_gate_reason` reports a refusal whenever any gated review covering
//!   the change is not `Approved`.
//!
//! This module uses only the standard library so it can be compiled and tested
//! on its own.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;

/// Opt-in environment variable that enables the hosted review store.
pub const REVIEW_SERVICE_ENV: &str = "FORCECRAFT_REVIEW_SERVICE";

/// Maximum number of reviews kept in the store.
pub const MAX_REVIEWS: usize = 1000;
/// Maximum number of comments attached to one review.
pub const MAX_COMMENTS_PER_REVIEW: usize = 200;
/// Maximum length of a comment in bytes.
pub const MAX_COMMENT_BYTES: usize = 2000;
/// Maximum number of reviewers named on one review.
pub const MAX_REVIEWERS: usize = 50;
/// Maximum number of changes attached to one review.
pub const MAX_CHANGES_PER_REVIEW: usize = 50;

/// File name of the persisted state inside the configured root directory.
const STATE_FILE: &str = "reviews.json";
/// Temporary file used for the atomic replacement of the state file.
const TMP_FILE: &str = "reviews.json.tmp";
/// Version tag recorded in the state file.
const STATE_VERSION: u64 = 1;
/// Nesting limit for the small JSON reader used to validate the state file.
const MAX_JSON_DEPTH: usize = 64;
/// Upper bound on a persisted event detail string.
const MAX_EVENT_DETAIL_BYTES: usize = 4096;

/// True only when the opt-in variable is exactly `1`.
pub fn enabled_from_env() -> bool {
    std::env::var(REVIEW_SERVICE_ENV).ok().as_deref() == Some("1")
}

/// Lifecycle state of a review.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewState {
    Pending,
    Approved,
    Rejected,
}

impl ReviewState {
    /// Stable lowercase tag used in persisted state and event details.
    pub fn as_str(&self) -> &'static str {
        match self {
            ReviewState::Pending => "pending",
            ReviewState::Approved => "approved",
            ReviewState::Rejected => "rejected",
        }
    }
}

/// One comment in a review, numbered from 1 in creation order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewComment {
    pub seq: u64,
    pub author: String,
    pub text: String,
}

/// A review record together with its comments and gate flag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewRecord {
    pub id: u64,
    pub change: u32,
    pub changes: Vec<u32>,
    pub owner: String,
    pub reviewers: Vec<String>,
    pub state: ReviewState,
    pub comments: Vec<ReviewComment>,
    pub gate: bool,
}

/// Audit/notification event emitted by a successful mutation.
///
/// Events carry identifiers and short fixed descriptions only. They never
/// contain comment bodies, file contents or credentials.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewEvent {
    pub action: String,
    pub review_id: u64,
    pub change: u32,
    pub actor: String,
    pub detail: String,
}

#[derive(Clone, Debug)]
struct StoredEvent {
    seq: u64,
    event: ReviewEvent,
}

#[derive(Clone, Debug)]
struct State {
    next_review_id: u64,
    next_comment_seq: u64,
    next_event_seq: u64,
    reviews: Vec<ReviewRecord>,
    events: Vec<StoredEvent>,
}

impl State {
    fn empty() -> Self {
        State {
            next_review_id: 1,
            next_comment_seq: 1,
            next_event_seq: 1,
            reviews: Vec::new(),
            events: Vec::new(),
        }
    }
}

/// Server-side review store backed by one JSON state file.
#[derive(Debug)]
pub struct ReviewStore {
    root: PathBuf,
    path: PathBuf,
    enabled: bool,
    state: State,
}

fn disabled_error() -> String {
    format!("hosted review service is disabled (set {REVIEW_SERVICE_ENV}=1 to opt in)")
}

fn valid_actor(name: &str) -> bool {
    !name.trim().is_empty() && !name.chars().any(|c| c.is_control())
}

fn valid_text(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_COMMENT_BYTES
        && !text
            .chars()
            .any(|c| c.is_control() && c != '\t' && c != '\n' && c != '\r')
}

fn valid_detail(detail: &str) -> bool {
    !detail.is_empty()
        && detail.len() <= MAX_EVENT_DETAIL_BYTES
        && !detail.chars().any(|c| c.is_control())
}

fn valid_action(action: &str) -> bool {
    matches!(action, "create" | "add-change" | "comment" | "state")
}

impl ReviewStore {
    /// Open the store rooted at `root`, loading and validating any existing
    /// state file. Corrupt or unreadable state is an error, never a reset.
    pub fn open(root: &str) -> io::Result<Self> {
        let root = PathBuf::from(root);
        fs::create_dir_all(&root)?;
        let path = root.join(STATE_FILE);
        let state = match fs::read_to_string(&path) {
            Ok(contents) => state_from_json(&contents).map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid {STATE_FILE}: {error}"),
                )
            })?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => State::empty(),
            Err(error) => return Err(error),
        };
        Ok(ReviewStore {
            root,
            path,
            enabled: enabled_from_env(),
            state,
        })
    }

    /// Whether this store was opened with the opt-in enabled.
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Create a new pending review for `change` owned by `owner`.
    pub fn create(
        &mut self,
        change: u32,
        owner: &str,
        reviewers: Vec<String>,
        gate: bool,
    ) -> Result<ReviewRecord, String> {
        if !self.enabled {
            return Err(disabled_error());
        }
        if !valid_actor(owner) {
            return Err("review owner must be non-empty and free of control characters".to_string());
        }
        if reviewers.is_empty() || reviewers.len() > MAX_REVIEWERS {
            return Err(format!(
                "review must name between 1 and {MAX_REVIEWERS} reviewers"
            ));
        }
        let mut unique = Vec::with_capacity(reviewers.len());
        let mut seen = HashSet::new();
        for reviewer in &reviewers {
            if !valid_actor(reviewer) {
                return Err("reviewer must be non-empty and free of control characters".to_string());
            }
            if seen.insert(reviewer.clone()) {
                unique.push(reviewer.clone());
            }
        }
        if !unique.iter().any(|name| name != owner) {
            return Err("review needs at least one reviewer distinct from the owner".to_string());
        }
        if self.state.reviews.len() >= MAX_REVIEWS {
            return Err(format!("review limit of {MAX_REVIEWS} reached"));
        }
        let record = ReviewRecord {
            id: self.state.next_review_id,
            change,
            changes: vec![change],
            owner: owner.to_string(),
            reviewers: unique,
            state: ReviewState::Pending,
            comments: Vec::new(),
            gate,
        };

        let previous = self.state.clone();
        self.state.reviews.push(record.clone());
        self.state.next_review_id += 1;
        self.push_event("create", record.id, change, owner, "created review");
        if let Err(error) = self.save() {
            self.state = previous;
            return Err(format!("cannot persist review state: {error}"));
        }
        Ok(record)
    }

    /// Attach another change to an existing review.
    pub fn add_change(&mut self, id: u64, change: u32, actor: &str) -> Result<ReviewRecord, String> {
        if !self.enabled {
            return Err(disabled_error());
        }
        let index = self
            .state
            .reviews
            .iter()
            .position(|review| review.id == id)
            .ok_or_else(|| format!("review {id} not found"))?;
        if !self.can_participate(index, actor) {
            return Err(format!("actor '{actor}' cannot modify review {id}"));
        }
        if self.state.reviews[index].changes.contains(&change) {
            return Err(format!("change {change} is already in review {id}"));
        }
        if self.state.reviews[index].changes.len() >= MAX_CHANGES_PER_REVIEW {
            return Err(format!(
                "review {id} already has the maximum of {MAX_CHANGES_PER_REVIEW} changes"
            ));
        }

        let previous = self.state.clone();
        self.state.reviews[index].changes.push(change);
        self.push_event("add-change", id, change, actor, "added change");
        if let Err(error) = self.save() {
            self.state = previous;
            return Err(format!("cannot persist review state: {error}"));
        }
        Ok(self.state.reviews[index].clone())
    }

    /// Append a comment to an existing review and return the created comment.
    pub fn comment(&mut self, id: u64, actor: &str, text: &str) -> Result<ReviewComment, String> {
        if !self.enabled {
            return Err(disabled_error());
        }
        let index = self
            .state
            .reviews
            .iter()
            .position(|review| review.id == id)
            .ok_or_else(|| format!("review {id} not found"))?;
        if !self.can_participate(index, actor) {
            return Err(format!("actor '{actor}' cannot comment on review {id}"));
        }
        if !valid_text(text) {
            return Err(format!(
                "comment must be non-empty, at most {MAX_COMMENT_BYTES} bytes, and free of disallowed control characters"
            ));
        }
        if self.state.reviews[index].comments.len() >= MAX_COMMENTS_PER_REVIEW {
            return Err(format!(
                "review {id} already has the maximum of {MAX_COMMENTS_PER_REVIEW} comments"
            ));
        }
        let entry = ReviewComment {
            seq: self.state.next_comment_seq,
            author: actor.to_string(),
            text: text.to_string(),
        };

        let previous = self.state.clone();
        let primary_change = self.state.reviews[index].change;
        self.state.reviews[index].comments.push(entry.clone());
        self.state.next_comment_seq += 1;
        self.push_event(
            "comment",
            id,
            primary_change,
            actor,
            &format!("added comment {}", entry.seq),
        );
        if let Err(error) = self.save() {
            self.state = previous;
            return Err(format!("cannot persist review state: {error}"));
        }
        Ok(entry)
    }

    /// Set the lifecycle state of a review.
    pub fn set_state(
        &mut self,
        id: u64,
        actor: &str,
        state: ReviewState,
    ) -> Result<ReviewRecord, String> {
        if !self.enabled {
            return Err(disabled_error());
        }
        let index = self
            .state
            .reviews
            .iter()
            .position(|review| review.id == id)
            .ok_or_else(|| format!("review {id} not found"))?;
        if !self.can_participate(index, actor) {
            return Err(format!("actor '{actor}' cannot change review {id}"));
        }
        let review = &self.state.reviews[index];
        if state == ReviewState::Approved
            && review.gate
            && (actor == review.owner || !review.reviewers.iter().any(|name| name == actor))
        {
            return Err(format!(
                "approval of gated review {id} requires a listed reviewer other than the owner"
            ));
        }

        let previous = self.state.clone();
        let primary_change = self.state.reviews[index].change;
        self.state.reviews[index].state = state;
        self.push_event(
            "state",
            id,
            primary_change,
            actor,
            &format!("state={}", state.as_str()),
        );
        if let Err(error) = self.save() {
            self.state = previous;
            return Err(format!("cannot persist review state: {error}"));
        }
        Ok(self.state.reviews[index].clone())
    }

    /// Fetch one review by id, or `None` when disabled or unknown.
    pub fn get(&self, id: u64) -> Option<ReviewRecord> {
        if !self.enabled {
            return None;
        }
        self.state.reviews.iter().find(|review| review.id == id).cloned()
    }

    /// Fetch the earliest review covering `change`, or `None`.
    pub fn by_change(&self, change: u32) -> Option<ReviewRecord> {
        if !self.enabled {
            return None;
        }
        self.state
            .reviews
            .iter()
            .find(|review| review.changes.contains(&change))
            .cloned()
    }

    /// List reviews visible to `user`, ordered by review id.
    pub fn list(&self, user: &str) -> Vec<ReviewRecord> {
        if !self.enabled {
            return Vec::new();
        }
        let mut visible: Vec<ReviewRecord> = self
            .state
            .reviews
            .iter()
            .filter(|review| {
                review.owner == user || review.reviewers.iter().any(|name| name == user)
            })
            .cloned()
            .collect();
        visible.sort_by_key(|review| review.id);
        visible
    }

    /// Return a refusal reason when a gated review covering `change` is not
    /// approved, or `None` when submission may proceed (or the store is off).
    pub fn submit_gate_reason(&self, change: u32, submitting_user: &str) -> Option<String> {
        if !self.enabled {
            return None;
        }
        let blocking = self
            .state
            .reviews
            .iter()
            .filter(|review| review.gate && review.changes.contains(&change))
            .find(|review| review.state != ReviewState::Approved)?;
        Some(format!(
            "submission by '{submitting_user}' of change {change} is blocked by gated review {} in state {}",
            blocking.id,
            blocking.state.as_str()
        ))
    }

    /// Take all pending events in sequence order. Events are persisted until
    /// drained; if the state file cannot be updated during a drain, the queued
    /// events are kept so they can be emitted again (at-least-once delivery).
    pub fn drain_events(&mut self) -> Vec<ReviewEvent> {
        if !self.enabled || self.state.events.is_empty() {
            return Vec::new();
        }
        let taken = std::mem::take(&mut self.state.events);
        let out = taken.iter().map(|stored| stored.event.clone()).collect();
        if let Err(_error) = self.save() {
            self.state.events = taken;
        }
        out
    }

    fn can_participate(&self, index: usize, actor: &str) -> bool {
        let review = &self.state.reviews[index];
        review.owner == actor || review.reviewers.iter().any(|name| name == actor)
    }

    fn push_event(&mut self, action: &str, review_id: u64, change: u32, actor: &str, detail: &str) {
        let seq = self.state.next_event_seq;
        self.state.next_event_seq += 1;
        self.state.events.push(StoredEvent {
            seq,
            event: ReviewEvent {
                action: action.to_string(),
                review_id,
                change,
                actor: actor.to_string(),
                detail: detail.to_string(),
            },
        });
    }

    fn save(&self) -> io::Result<()> {
        let contents = state_to_json(&self.state);
        let tmp = self.root.join(TMP_FILE);
        let write_result = (|| -> io::Result<()> {
            let mut options = OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&tmp)?;
            file.write_all(contents.as_bytes())?;
            file.sync_all()?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
            }
            drop(file);
            fs::rename(&tmp, &self.path)
        })();
        if write_result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        write_result
    }
}

// ---------------------------------------------------------------------------
// Standard-library JSON reader and writer for the state file.
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn as_str(&self) -> Result<&str, String> {
        match self {
            Json::Str(value) => Ok(value),
            _ => Err("expected a string".to_string()),
        }
    }

    fn as_u64(&self) -> Result<u64, String> {
        match self {
            Json::Num(raw) => raw
                .parse::<u64>()
                .map_err(|_| format!("expected a non-negative integer, got {raw}")),
            _ => Err("expected an integer".to_string()),
        }
    }

    fn as_u32(&self) -> Result<u32, String> {
        match self {
            Json::Num(raw) => raw
                .parse::<u32>()
                .map_err(|_| format!("expected a u32, got {raw}")),
            _ => Err("expected an integer".to_string()),
        }
    }

    fn as_bool(&self) -> Result<bool, String> {
        match self {
            Json::Bool(value) => Ok(*value),
            _ => Err("expected a boolean".to_string()),
        }
    }

    fn as_arr(&self) -> Result<&[Json], String> {
        match self {
            Json::Arr(items) => Ok(items),
            _ => Err("expected an array".to_string()),
        }
    }
}

fn field<'a>(obj: &'a [(String, Json)], key: &str) -> Result<&'a Json, String> {
    obj.iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
        .ok_or_else(|| format!("missing field '{key}'"))
}

fn check_keys(obj: &[(String, Json)], allowed: &[&str]) -> Result<(), String> {
    for (name, _) in obj {
        if !allowed.contains(&name.as_str()) {
            return Err(format!("unexpected field '{name}'"));
        }
    }
    Ok(())
}

fn state_to_json(state: &State) -> String {
    let mut out = String::new();
    out.push_str("{\"version\":");
    out.push_str(&STATE_VERSION.to_string());
    out.push_str(",\"next_review_id\":");
    out.push_str(&state.next_review_id.to_string());
    out.push_str(",\"next_comment_seq\":");
    out.push_str(&state.next_comment_seq.to_string());
    out.push_str(",\"next_event_seq\":");
    out.push_str(&state.next_event_seq.to_string());
    out.push_str(",\"reviews\":[");
    for (i, review) in state.reviews.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"id\":");
        out.push_str(&review.id.to_string());
        out.push_str(",\"change\":");
        out.push_str(&review.change.to_string());
        out.push_str(",\"changes\":[");
        for (j, change) in review.changes.iter().enumerate() {
            if j > 0 {
                out.push(',');
            }
            out.push_str(&change.to_string());
        }
        out.push_str("],\"owner\":");
        push_json_string(&mut out, &review.owner);
        out.push_str(",\"reviewers\":[");
        for (j, name) in review.reviewers.iter().enumerate() {
            if j > 0 {
                out.push(',');
            }
            push_json_string(&mut out, name);
        }
        out.push_str("],\"state\":");
        push_json_string(&mut out, review.state.as_str());
        out.push_str(",\"comments\":[");
        for (j, comment) in review.comments.iter().enumerate() {
            if j > 0 {
                out.push(',');
            }
            out.push_str("{\"seq\":");
            out.push_str(&comment.seq.to_string());
            out.push_str(",\"author\":");
            push_json_string(&mut out, &comment.author);
            out.push_str(",\"text\":");
            push_json_string(&mut out, &comment.text);
            out.push('}');
        }
        out.push_str("],\"gate\":");
        out.push_str(if review.gate { "true" } else { "false" });
        out.push('}');
    }
    out.push_str("],\"events\":[");
    for (i, stored) in state.events.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let event = &stored.event;
        out.push_str("{\"seq\":");
        out.push_str(&stored.seq.to_string());
        out.push_str(",\"action\":");
        push_json_string(&mut out, &event.action);
        out.push_str(",\"review_id\":");
        out.push_str(&event.review_id.to_string());
        out.push_str(",\"change\":");
        out.push_str(&event.change.to_string());
        out.push_str(",\"actor\":");
        push_json_string(&mut out, &event.actor);
        out.push_str(",\"detail\":");
        push_json_string(&mut out, &event.detail);
        out.push('}');
    }
    out.push_str("]}");
    out
}

fn push_json_string(out: &mut String, value: &str) {
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

struct Parser<'a> {
    input: &'a str,
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Self {
        Parser {
            input,
            bytes: input.as_bytes(),
            pos: 0,
            depth: 0,
        }
    }

    fn skip_ws(&mut self) {
        while let Some(byte) = self.bytes.get(self.pos) {
            if matches!(byte, b' ' | b'\t' | b'\n' | b'\r') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn expect(&mut self, byte: u8) -> Result<(), String> {
        if self.peek() == Some(byte) {
            self.pos += 1;
            Ok(())
        } else {
            Err(format!("expected '{}' at byte {}", byte as char, self.pos))
        }
    }

    fn parse(&mut self) -> Result<Json, String> {
        self.skip_ws();
        let value = self.parse_value()?;
        self.skip_ws();
        if self.pos != self.bytes.len() {
            return Err(format!("trailing content at byte {}", self.pos));
        }
        Ok(value)
    }

    fn parse_value(&mut self) -> Result<Json, String> {
        self.depth += 1;
        if self.depth > MAX_JSON_DEPTH {
            return Err("JSON nesting is too deep".to_string());
        }
        let result = match self.peek() {
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b'"') => self.parse_string().map(Json::Str),
            Some(b't') => self.parse_literal("true", Json::Bool(true)),
            Some(b'f') => self.parse_literal("false", Json::Bool(false)),
            Some(b'n') => self.parse_literal("null", Json::Null),
            Some(b'-' | b'0'..=b'9') => self.parse_number(),
            _ => Err(format!("unexpected byte at {}", self.pos)),
        };
        self.depth -= 1;
        result
    }

    fn parse_literal(&mut self, literal: &str, value: Json) -> Result<Json, String> {
        if self.input[self.pos..].starts_with(literal) {
            self.pos += literal.len();
            Ok(value)
        } else {
            Err(format!("invalid literal at byte {}", self.pos))
        }
    }

    fn parse_number(&mut self) -> Result<Json, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(format!("invalid number at byte {start}")),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(format!("invalid fraction at byte {}", self.pos));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(format!("invalid exponent at byte {}", self.pos));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        Ok(Json::Num(self.input[start..self.pos].to_string()))
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        if self.pos + 4 > self.bytes.len() {
            return Err("truncated unicode escape".to_string());
        }
        let digits = &self.input[self.pos..self.pos + 4];
        self.pos += 4;
        u16::from_str_radix(digits, 16).map_err(|_| "invalid unicode escape".to_string())
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.expect(b'"')?;
        let mut out = Vec::new();
        loop {
            let start = self.pos;
            let mut escaped = false;
            while let Some(byte) = self.peek() {
                if byte == b'"' || byte == b'\\' {
                    escaped = true;
                    break;
                }
                if byte < 0x20 {
                    return Err(format!("unescaped control byte in string at {}", self.pos));
                }
                self.pos += 1;
            }
            out.extend_from_slice(&self.bytes[start..self.pos]);
            if !escaped {
                return Err("unterminated string".to_string());
            }
            let byte = self.peek().ok_or("unterminated string")?;
            if byte == b'"' {
                self.pos += 1;
                return String::from_utf8(out).map_err(|_| "invalid UTF-8 in string".to_string());
            }
            self.pos += 1;
            match self.peek() {
                Some(b'"') => {
                    self.pos += 1;
                    out.push(b'"');
                }
                Some(b'\\') => {
                    self.pos += 1;
                    out.push(b'\\');
                }
                Some(b'/') => {
                    self.pos += 1;
                    out.push(b'/');
                }
                Some(b'b') => {
                    self.pos += 1;
                    out.push(0x08);
                }
                Some(b'f') => {
                    self.pos += 1;
                    out.push(0x0c);
                }
                Some(b'n') => {
                    self.pos += 1;
                    out.push(b'\n');
                }
                Some(b'r') => {
                    self.pos += 1;
                    out.push(b'\r');
                }
                Some(b't') => {
                    self.pos += 1;
                    out.push(b'\t');
                }
                Some(b'u') => {
                    self.pos += 1;
                    let first = self.parse_hex4()?;
                    let codepoint = if (0xd800..=0xdbff).contains(&first) {
                        if self.input[self.pos..].starts_with("\\u") {
                            self.pos += 2;
                            let second = self.parse_hex4()?;
                            if !(0xdc00..=0xdfff).contains(&second) {
                                return Err("invalid low surrogate".to_string());
                            }
                            0x10000 + (((first as u32 - 0xd800) << 10) | (second as u32 - 0xdc00))
                        } else {
                            return Err("unpaired high surrogate".to_string());
                        }
                    } else if (0xdc00..=0xdfff).contains(&first) {
                        return Err("unpaired low surrogate".to_string());
                    } else {
                        first as u32
                    };
                    let ch = char::from_u32(codepoint)
                        .ok_or_else(|| "invalid unicode codepoint".to_string())?;
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
                _ => return Err(format!("invalid escape at byte {}", self.pos)),
            }
        }
    }

    fn parse_array(&mut self) -> Result<Json, String> {
        self.expect(b'[')?;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_ws();
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Json::Arr(items));
                }
                _ => return Err(format!("expected ',' or ']' at byte {}", self.pos)),
            }
        }
    }

    fn parse_object(&mut self) -> Result<Json, String> {
        self.expect(b'{')?;
        let mut fields = Vec::new();
        let mut keys = HashSet::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Json::Obj(fields));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            if !keys.insert(key.clone()) {
                return Err(format!("duplicate object key '{key}'"));
            }
            self.skip_ws();
            self.expect(b':')?;
            let value = self.parse_value()?;
            fields.push((key, value));
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Json::Obj(fields));
                }
                _ => return Err(format!("expected ',' or '}}' at byte {}", self.pos)),
            }
        }
    }
}

fn state_from_json(contents: &str) -> Result<State, String> {
    let root = Parser::new(contents).parse()?;
    let Json::Obj(fields) = &root else {
        return Err("root must be an object".to_string());
    };
    check_keys(
        fields,
        &[
            "version",
            "next_review_id",
            "next_comment_seq",
            "next_event_seq",
            "reviews",
            "events",
        ],
    )?;
    if field(fields, "version")?.as_u64()? != STATE_VERSION {
        return Err("unsupported state version".to_string());
    }
    let next_review_id = field(fields, "next_review_id")?.as_u64()?;
    let next_comment_seq = field(fields, "next_comment_seq")?.as_u64()?;
    let next_event_seq = field(fields, "next_event_seq")?.as_u64()?;
    if next_review_id < 1 || next_comment_seq < 1 || next_event_seq < 1 {
        return Err("sequence counters must be at least 1".to_string());
    }

    let reviews = field(fields, "reviews")?.as_arr()?;
    if reviews.len() > MAX_REVIEWS {
        return Err(format!("more than {MAX_REVIEWS} reviews in state"));
    }
    let mut parsed_reviews = Vec::with_capacity(reviews.len());
    let mut review_ids = HashSet::new();
    let mut last_id = 0u64;
    let mut max_comment_seq = 0u64;
    for item in reviews {
        let Json::Obj(rf) = item else {
            return Err("review must be an object".to_string());
        };
        check_keys(
            rf,
            &[
                "id",
                "change",
                "changes",
                "owner",
                "reviewers",
                "state",
                "comments",
                "gate",
            ],
        )?;
        let id = field(rf, "id")?.as_u64()?;
        if id < 1 || id <= last_id || id >= next_review_id || !review_ids.insert(id) {
            return Err("review ids must be unique, ordered and below next_review_id".to_string());
        }
        last_id = id;
        let change = field(rf, "change")?.as_u32()?;
        let changes = parse_u32_array(field(rf, "changes")?, MAX_CHANGES_PER_REVIEW)?;
        if changes.is_empty() || changes[0] != change {
            return Err("review's primary change must be its first change".to_string());
        }
        let owner = field(rf, "owner")?.as_str()?;
        if !valid_actor(owner) {
            return Err("invalid review owner".to_string());
        }
        let reviewers = parse_string_array(field(rf, "reviewers")?, MAX_REVIEWERS, valid_actor)?;
        if reviewers.is_empty()
            || !reviewers.iter().any(|name| name != owner)
            || reviewers.iter().collect::<HashSet<_>>().len() != reviewers.len()
        {
            return Err("invalid reviewer list".to_string());
        }
        let state = match field(rf, "state")?.as_str()? {
            "pending" => ReviewState::Pending,
            "approved" => ReviewState::Approved,
            "rejected" => ReviewState::Rejected,
            _ => return Err("unknown review state".to_string()),
        };
        let gate = field(rf, "gate")?.as_bool()?;
        let comments = field(rf, "comments")?.as_arr()?;
        if comments.len() > MAX_COMMENTS_PER_REVIEW {
            return Err(format!("more than {MAX_COMMENTS_PER_REVIEW} comments in a review"));
        }
        let mut parsed_comments = Vec::with_capacity(comments.len());
        for comment in comments {
            let Json::Obj(cf) = comment else {
                return Err("comment must be an object".to_string());
            };
            check_keys(cf, &["seq", "author", "text"])?;
            let seq = field(cf, "seq")?.as_u64()?;
            if seq <= max_comment_seq || seq >= next_comment_seq {
                return Err("comment seq must increase and stay below next_comment_seq".to_string());
            }
            max_comment_seq = seq;
            let author = field(cf, "author")?.as_str()?;
            if !valid_actor(author) {
                return Err("invalid comment author".to_string());
            }
            let text = field(cf, "text")?.as_str()?;
            if !valid_text(text) {
                return Err("invalid comment text".to_string());
            }
            parsed_comments.push(ReviewComment {
                seq,
                author: author.to_string(),
                text: text.to_string(),
            });
        }
        parsed_reviews.push(ReviewRecord {
            id,
            change,
            changes,
            owner: owner.to_string(),
            reviewers,
            state,
            comments: parsed_comments,
            gate,
        });
    }

    let events = field(fields, "events")?.as_arr()?;
    let mut parsed_events = Vec::with_capacity(events.len());
    let mut last_event_seq = 0u64;
    for item in events {
        let Json::Obj(ef) = item else {
            return Err("event must be an object".to_string());
        };
        check_keys(ef, &["seq", "action", "review_id", "change", "actor", "detail"])?;
        let seq = field(ef, "seq")?.as_u64()?;
        if seq <= last_event_seq || seq >= next_event_seq {
            return Err("event seq must increase and stay below next_event_seq".to_string());
        }
        last_event_seq = seq;
        let action = field(ef, "action")?.as_str()?;
        if !valid_action(action) {
            return Err("unknown event action".to_string());
        }
        let actor = field(ef, "actor")?.as_str()?;
        if !valid_actor(actor) {
            return Err("invalid event actor".to_string());
        }
        let detail = field(ef, "detail")?.as_str()?;
        if !valid_detail(detail) {
            return Err("invalid event detail".to_string());
        }
        parsed_events.push(StoredEvent {
            seq,
            event: ReviewEvent {
                action: action.to_string(),
                review_id: field(ef, "review_id")?.as_u64()?,
                change: field(ef, "change")?.as_u32()?,
                actor: actor.to_string(),
                detail: detail.to_string(),
            },
        });
    }

    Ok(State {
        next_review_id,
        next_comment_seq,
        next_event_seq,
        reviews: parsed_reviews,
        events: parsed_events,
    })
}

fn parse_u32_array(value: &Json, limit: usize) -> Result<Vec<u32>, String> {
    let items = value.as_arr()?;
    if items.is_empty() || items.len() > limit {
        return Err(format!("array must have between 1 and {limit} entries"));
    }
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let number = item.as_u32()?;
        if !seen.insert(number) {
            return Err("duplicate change in review".to_string());
        }
        out.push(number);
    }
    Ok(out)
}

fn parse_string_array(
    value: &Json,
    limit: usize,
    valid: fn(&str) -> bool,
) -> Result<Vec<String>, String> {
    let items = value.as_arr()?;
    if items.is_empty() || items.len() > limit {
        return Err(format!("array must have between 1 and {limit} entries"));
    }
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let text = item.as_str()?;
        if !valid(text) || !seen.insert(text.to_string()) {
            return Err("invalid or duplicate entry in string array".to_string());
        }
        out.push(text.to_string());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Environment variables are process-wide; share the crate-level lock with
    /// the index module and wiring tests so default-off assertions stay stable.
    struct EnvGuard {
        previous: Option<String>,
    }

    impl EnvGuard {
        fn set(value: Option<&str>) -> Self {
            let previous = std::env::var(REVIEW_SERVICE_ENV).ok();
            match value {
                Some(v) => std::env::set_var(REVIEW_SERVICE_ENV, v),
                None => std::env::remove_var(REVIEW_SERVICE_ENV),
            }
            EnvGuard { previous }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.previous {
                Some(v) => std::env::set_var(REVIEW_SERVICE_ENV, v),
                None => std::env::remove_var(REVIEW_SERVICE_ENV),
            }
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let root = match std::env::var_os("REV677_SCRATCH") {
            Some(value) => PathBuf::from(value),
            None => {
                let mut found = None;
                let mut cursor = std::env::current_dir().ok();
                while let Some(dir) = cursor {
                    let candidate = dir.join("rev677-work");
                    if candidate.is_dir() {
                        found = Some(candidate);
                        break;
                    }
                    cursor = dir.parent().map(|p| p.to_path_buf());
                }
                found.unwrap_or_else(|| std::env::current_dir().unwrap())
            }
        };
        let dir = root.join("hosted_review_tests").join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn open_store(name: &str, opt_in: bool) -> (EnvGuard, ReviewStore, PathBuf) {
        let guard = EnvGuard::set(if opt_in { Some("1") } else { None });
        let dir = scratch(name);
        let store = ReviewStore::open(dir.to_str().unwrap()).unwrap();
        (guard, store, dir)
    }

    #[test]
    fn disabled_by_default_and_for_other_values() {
        let _g = crate::HOSTED_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for value in [None, Some(""), Some("0"), Some("true"), Some("1 "), Some("2")] {
            let _env = EnvGuard::set(value);
            assert!(!enabled_from_env(), "value {value:?} must not enable");
        }
        let (_env, mut store, dir) = open_store("disabled_default", false);
        assert!(!store.is_enabled());
        assert!(store.create(10, "alice", vec!["bob".into()], false).is_err());
        assert!(store.list("alice").is_empty());
        assert!(store.get(1).is_none());
        assert!(store.by_change(10).is_none());
        assert!(store.submit_gate_reason(10, "alice").is_none());
        assert!(store.drain_events().is_empty());
        assert!(!dir.join(STATE_FILE).exists());
    }

    #[test]
    fn opt_in_env_enables_store() {
        let _g = crate::HOSTED_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _env = EnvGuard::set(Some("1"));
        assert!(enabled_from_env());
        let dir = scratch("opt_in");
        let store = ReviewStore::open(dir.to_str().unwrap()).unwrap();
        assert!(store.is_enabled());
        let _env2 = EnvGuard::set(Some("0"));
        assert!(!enabled_from_env());
        assert!(store.is_enabled(), "enabled state is fixed at open");
    }

    #[test]
    fn create_list_get_and_by_change() {
        let _g = crate::HOSTED_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (_env, mut store, _) = open_store("create_list_get", true);
        let r1 = store
            .create(10, "alice", vec!["bob".into(), "carol".into()], false)
            .unwrap();
        let r2 = store.create(11, "bob", vec!["alice".into()], false).unwrap();
        assert_eq!(r1.id, 1);
        assert_eq!(r2.id, 2);
        assert_eq!(r1.state, ReviewState::Pending);
        assert_eq!(r1.changes, vec![10]);
        assert_eq!(store.get(1), Some(r1.clone()));
        assert_eq!(store.get(99), None);
        assert_eq!(store.by_change(10), Some(r1.clone()));
        assert_eq!(store.by_change(11), Some(r2.clone()));
        assert_eq!(store.by_change(99), None);
        assert_eq!(store.list("alice"), vec![r1.clone(), r2.clone()]);
        assert_eq!(store.list("carol"), vec![r1.clone()]);
        assert!(store.list("dave").is_empty());
    }

    #[test]
    fn create_validation_rejects_bad_roles_and_sizes() {
        let _g = crate::HOSTED_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (_env, mut store, _) = open_store("create_validation", true);
        assert!(store.create(1, "", vec!["bob".into()], false).is_err());
        assert!(store.create(1, "  ", vec!["bob".into()], false).is_err());
        assert!(store.create(1, "alice", vec![], false).is_err());
        assert!(store.create(1, "alice", vec!["alice".into()], false).is_err());
        let too_many: Vec<String> = (0..=MAX_REVIEWERS).map(|i| format!("r{i}")).collect();
        assert!(store.create(1, "alice", too_many, false).is_err());
        assert!(store.create(1, "alice\n", vec!["bob".into()], false).is_err());
        assert_eq!(store.list("alice").len(), 0, "failed creates must not persist");
    }

    #[test]
    fn comment_bounds_and_authorization() {
        let _g = crate::HOSTED_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (_env, mut store, _) = open_store("comment_bounds", true);
        let review = store
            .create(5, "alice", vec!["bob".into()], false)
            .unwrap();
        assert!(store.comment(review.id, "dave", "hello").is_err());
        assert!(store.comment(review.id, "alice", "").is_err());
        assert!(store.comment(review.id, "alice", &"x".repeat(MAX_COMMENT_BYTES + 1)).is_err());
        assert!(store.comment(review.id, "alice", "a\0b").is_err());
        let first = store.comment(review.id, "alice", "first note").unwrap();
        assert_eq!(first.seq, 1);
        assert_eq!(first.author, "alice");
        let last = store
            .comment(review.id, "bob", &"y".repeat(MAX_COMMENT_BYTES))
            .unwrap();
        assert_eq!(last.seq, 2);
        for i in 3..=MAX_COMMENTS_PER_REVIEW as u64 {
            assert_eq!(store.comment(review.id, "bob", "note").unwrap().seq, i);
        }
        assert!(store.comment(review.id, "bob", "one too many").is_err());
        let stored = store.get(review.id).unwrap();
        assert_eq!(stored.comments.len(), MAX_COMMENTS_PER_REVIEW);
        assert_eq!(stored.comments.first().unwrap(), &first);
        assert_eq!(stored.comments.last().unwrap().seq, MAX_COMMENTS_PER_REVIEW as u64);
        let events = store.drain_events();
        let comment_details: Vec<&str> = events
            .iter()
            .filter(|e| e.action == "comment")
            .map(|e| e.detail.as_str())
            .collect();
        assert_eq!(comment_details.len(), MAX_COMMENTS_PER_REVIEW);
        assert!(
            comment_details.iter().all(|d| !d.contains("note") && !d.contains('y')),
            "comment bodies must not leak into events"
        );
    }

    #[test]
    fn approval_state_and_submit_gate_refusal() {
        let _g = crate::HOSTED_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (_env, mut store, _) = open_store("approval_gate", true);
        let review = store.create(20, "alice", vec!["bob".into()], true).unwrap();
        let reason = store.submit_gate_reason(20, "alice").unwrap();
        assert!(reason.contains("20"));
        assert!(reason.contains("pending"));
        assert!(store.submit_gate_reason(21, "alice").is_none());
        assert!(store.set_state(review.id, "dave", ReviewState::Approved).is_err());
        assert!(store.set_state(review.id, "alice", ReviewState::Approved).is_err());
        assert_eq!(store.get(review.id).unwrap().state, ReviewState::Pending);
        let approved = store
            .set_state(review.id, "bob", ReviewState::Approved)
            .unwrap();
        assert_eq!(approved.state, ReviewState::Approved);
        assert_eq!(approved.state.as_str(), "approved");
        assert!(store.submit_gate_reason(20, "alice").is_none());
        assert_eq!(store.get(review.id).unwrap().state, ReviewState::Approved);
        let events = store.drain_events();
        let state_events: Vec<&ReviewEvent> = events
            .iter()
            .filter(|e| e.action == "state")
            .collect();
        assert_eq!(state_events.len(), 1);
        assert_eq!(state_events[0].detail, "state=approved");
    }

    #[test]
    fn rejected_state_blocks_and_can_be_reopened() {
        let _g = crate::HOSTED_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (_env, mut store, _) = open_store("rejected_state", true);
        let review = store.create(30, "alice", vec!["bob".into()], true).unwrap();
        let rejected = store
            .set_state(review.id, "alice", ReviewState::Rejected)
            .unwrap();
        assert_eq!(rejected.state, ReviewState::Rejected);
        assert_eq!(rejected.state.as_str(), "rejected");
        assert!(store.submit_gate_reason(30, "bob").unwrap().contains("rejected"));
        assert!(store.set_state(review.id, "dave", ReviewState::Pending).is_err());
        assert_eq!(
            store.set_state(review.id, "bob", ReviewState::Pending).unwrap().state,
            ReviewState::Pending
        );
        assert!(store.submit_gate_reason(30, "bob").is_some());
        assert_eq!(
            store.set_state(review.id, "bob", ReviewState::Approved).unwrap().state,
            ReviewState::Approved
        );
        assert!(store.submit_gate_reason(30, "bob").is_none());
    }

    #[test]
    fn add_change_bounds_and_duplicates() {
        let _g = crate::HOSTED_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (_env, mut store, _) = open_store("add_change", true);
        let review = store.create(100, "alice", vec!["bob".into()], false).unwrap();
        assert!(store.add_change(review.id, 100, "bob").is_err());
        assert!(store.add_change(review.id, 101, "dave").is_err());
        assert!(store.add_change(999, 101, "bob").is_err());
        let updated = store.add_change(review.id, 101, "bob").unwrap();
        assert_eq!(updated.changes.len(), 2);
        assert_eq!(store.by_change(101), Some(updated.clone()));
        for change in 102..(100 + MAX_CHANGES_PER_REVIEW as u32) {
            store.add_change(review.id, change, "alice").unwrap();
        }
        assert_eq!(store.get(review.id).unwrap().changes.len(), MAX_CHANGES_PER_REVIEW);
        assert!(store.add_change(review.id, 9999, "alice").is_err());
        assert_eq!(store.get(review.id).unwrap().changes.len(), MAX_CHANGES_PER_REVIEW);
    }

    #[test]
    fn review_limit_is_enforced() {
        let _g = crate::HOSTED_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (_env, mut store, _) = open_store("review_limit", true);
        for i in 0..MAX_REVIEWS {
            store
                .create(i as u32, "alice", vec!["bob".into()], false)
                .unwrap();
        }
        assert!(store.create(9999, "alice", vec!["bob".into()], false).is_err());
        assert_eq!(store.list("alice").len(), MAX_REVIEWS);
    }

    #[test]
    fn persistence_round_trip_and_permissions() {
        let _g = crate::HOSTED_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (_env, mut store, dir) = open_store("round_trip", true);
        let review = store
            .create(40, "alice", vec!["bob".into()], true)
            .unwrap();
        store.add_change(review.id, 41, "bob").unwrap();
        store.comment(review.id, "alice", "line one\nline two").unwrap();
        store.set_state(review.id, "bob", ReviewState::Approved).unwrap();
        let pending_events = store.drain_events();
        assert!(!pending_events.is_empty());
        store.comment(review.id, "bob", "post approval").unwrap();
        drop(store);

        let mut reopened = ReviewStore::open(dir.to_str().unwrap()).unwrap();
        assert!(reopened.is_enabled());
        assert_eq!(reopened.get(1), Some(reopened.by_change(41).unwrap()));
        assert_eq!(reopened.get(1).unwrap().comments.len(), 2);
        assert_eq!(reopened.get(1).unwrap().comments[1].seq, 2);
        assert_eq!(reopened.get(1).unwrap().state, ReviewState::Approved);
        assert!(reopened.submit_gate_reason(40, "alice").is_none());
        let new_events = reopened.drain_events();
        assert_eq!(new_events.len(), 1);
        assert_eq!(new_events[0].detail, "added comment 2");
        assert!(reopened.drain_events().is_empty());
        let created = reopened.create(42, "alice", vec!["bob".into()], false).unwrap();
        assert_eq!(created.id, 2);
        assert_eq!(reopened.comment(created.id, "alice", "c").unwrap().seq, 3);
        assert!(!dir.join(TMP_FILE).exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.join(STATE_FILE)).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn corrupt_or_unreadable_state_fails_closed() {
        let _g = crate::HOSTED_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (_env, mut store, dir) = open_store("corrupt", true);
        store.create(1, "alice", vec!["bob".into()], false).unwrap();
        drop(store);
        let state_path = dir.join(STATE_FILE);
        let good = fs::read_to_string(&state_path).unwrap();

        for bad in [
            "{not json",
            "[]",
            "{}",
            &good.replace("\"version\":1", "\"version\":2"),
            &good.replace("\"next_review_id\":2", "\"next_review_id\":1"),
            &good.replace("\"reviews\":[{", "\"reviews\":[{},"),
        ] {
            fs::write(&state_path, &bad).unwrap();
            let error = ReviewStore::open(dir.to_str().unwrap()).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(error.to_string().contains(STATE_FILE));
        }
        fs::write(&state_path, &[0xff, 0xfe, 0x00]).unwrap();
        assert!(ReviewStore::open(dir.to_str().unwrap()).is_err());

        let _ = fs::remove_file(&state_path);
        fs::create_dir(&state_path).unwrap();
        assert!(ReviewStore::open(dir.to_str().unwrap()).is_err());
        fs::remove_dir(&state_path).unwrap();
        fs::write(&state_path, &good).unwrap();
        let restored = ReviewStore::open(dir.to_str().unwrap()).unwrap();
        assert_eq!(restored.get(1).unwrap().change, 1);
    }

    #[test]
    fn event_draining_is_deterministic_and_ordered() {
        let _g = crate::HOSTED_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (_env, mut store, dir) = open_store("events", true);
        assert!(store.drain_events().is_empty());
        let review = store.create(7, "alice", vec!["bob".into()], false).unwrap();
        store.comment(review.id, "bob", "secret token abc").unwrap();
        store.add_change(review.id, 8, "alice").unwrap();
        store.set_state(review.id, "alice", ReviewState::Rejected).unwrap();
        let events = store.drain_events();
        assert_eq!(
            events.iter().map(|e| e.action.as_str()).collect::<Vec<_>>(),
            vec!["create", "comment", "add-change", "state"]
        );
        assert_eq!(events[0].review_id, review.id);
        assert_eq!(events[0].change, 7);
        assert_eq!(events[2].change, 8);
        assert_eq!(events[0].actor, "alice");
        assert_eq!(events[1].actor, "bob");
        assert!(events.iter().all(|e| !e.detail.contains("secret token abc")));
        assert!(store.drain_events().is_empty());
        drop(store);
        let mut reopened = ReviewStore::open(dir.to_str().unwrap()).unwrap();
        assert!(reopened.drain_events().is_empty());
        let next = reopened.create(9, "alice", vec!["bob".into()], false).unwrap();
        assert_eq!(next.id, 2);
    }

    #[test]
    fn disabled_store_never_reports_false_success() {
        let _g = crate::HOSTED_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (_env, mut store, dir) = open_store("disabled_refusal", false);
        let err = store.create(1, "alice", vec!["bob".into()], true).unwrap_err();
        assert!(err.contains(REVIEW_SERVICE_ENV));
        assert!(err.contains("disabled"));
        assert!(store.add_change(1, 2, "alice").unwrap_err().contains("disabled"));
        assert!(store.comment(1, "alice", "hi").unwrap_err().contains("disabled"));
        assert!(store
            .set_state(1, "alice", ReviewState::Approved)
            .unwrap_err()
            .contains("disabled"));
        assert!(store.get(1).is_none());
        assert!(store.by_change(1).is_none());
        assert!(store.list("alice").is_empty());
        assert!(store.submit_gate_reason(1, "alice").is_none());
        assert!(store.drain_events().is_empty());
        assert!(!dir.join(STATE_FILE).exists());
    }

    #[test]
    fn persistence_failure_does_not_report_success() {
        let _g = crate::HOSTED_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (_env, mut store, dir) = open_store("write_failure", true);
        // A directory at the temporary path prevents the atomic write on any
        // platform, independent of user permissions.
        fs::create_dir(dir.join(TMP_FILE)).unwrap();
        assert!(store.create(1, "alice", vec!["bob".into()], false).is_err());
        assert!(store.list("alice").is_empty());
        assert!(store.get(1).is_none());
        assert!(!dir.join(STATE_FILE).exists());
        fs::remove_dir(dir.join(TMP_FILE)).unwrap();
        assert!(store.create(1, "alice", vec!["bob".into()], false).is_ok());
    }

    #[test]
    fn multiple_gated_reviews_block_until_all_approved() {
        let _g = crate::HOSTED_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (_env, mut store, _) = open_store("multiple_gates", true);
        let first = store.create(50, "alice", vec!["bob".into()], true).unwrap();
        let second = store.create(50, "carol", vec!["dave".into()], true).unwrap();
        let reason = store.submit_gate_reason(50, "bob").unwrap();
        assert!(reason.contains(&first.id.to_string()));
        store.set_state(first.id, "bob", ReviewState::Approved).unwrap();
        let reason = store.submit_gate_reason(50, "bob").unwrap();
        assert!(reason.contains(&second.id.to_string()));
        store.set_state(second.id, "dave", ReviewState::Approved).unwrap();
        assert!(store.submit_gate_reason(50, "bob").is_none());
    }

    #[test]
    fn json_reader_round_trips_escapes_and_rejects_duplicates() {
        let _g = crate::HOSTED_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _env = EnvGuard::set(Some("1"));
        let dir = scratch("json_escapes");
        let mut store = ReviewStore::open(dir.to_str().unwrap()).unwrap();
        let review = store
            .create(1, "alice", vec!["b\"ob".into(), "Ünicode".into()], false)
            .unwrap();
        store.comment(review.id, "b\"ob", "quote \" slash \\ tab\t newline\n").unwrap();
        drop(store);
        let reopened = ReviewStore::open(dir.to_str().unwrap()).unwrap();
        assert_eq!(reopened.get(review.id).unwrap().reviewers[0], "b\"ob");
        assert_eq!(
            reopened.get(review.id).unwrap().comments[0].text,
            "quote \" slash \\ tab\t newline\n"
        );
        let path = dir.join(STATE_FILE);
        let mutated = fs::read_to_string(&path)
            .unwrap()
            .replace("\"version\":1", "\"version\":1,\"version\":1");
        fs::write(&path, mutated).unwrap();
        assert_eq!(
            ReviewStore::open(dir.to_str().unwrap()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
