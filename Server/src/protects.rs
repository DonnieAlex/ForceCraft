//! The protections table: reading its rows, checking a new one, and `protects`.

use std::collections::{HashMap, HashSet, VecDeque};

use super::pick::{refuse, Pick, Refusal};
use super::*;

const USAGE: (&str, &str) = (
    "805379411",
    "Usage: %'protects [-s spec] [ -a | -g group | -u user ] [ -h host | -H ] [-S  | -A] [ -m ] [ file ... ]'%",
);

const USAGE_M: (&str, &str) = (
    "805379549",
    "Usage: protects -M [ -g group | -u user ] [ -h host | -H ] [ file ... ]",
);

/// One row of the table.
#[derive(Clone, Copy)]
pub(super) struct Rule<'a> {
    pub mode: &'a str,
    pub who: &'a str,
    pub group: bool,
    pub host: &'a str,
    /// The files, without the dash that makes it an exclusion.
    pub path: &'a str,
    pub exclude: bool,
}

/// The permissions and rights left after walking the table in order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Access {
    pub list: bool,
    pub read: bool,
    pub open: bool,
    pub write: bool,
    pub branch: bool,
    pub admin: bool,
    pub super_mode: bool,
}

impl Access {
    pub(super) fn grant(&mut self, mode: &str) {
        match mode {
            "list" => self.list = true,
            "read" | "review" => {
                self.list = true;
                self.read = true;
                self.branch = true;
            }
            "open" => {
                self.list = true;
                self.read = true;
                self.open = true;
                self.branch = true;
            }
            "write" => {
                self.list = true;
                self.read = true;
                self.open = true;
                self.write = true;
                self.branch = true;
            }
            "admin" => {
                self.list = true;
                self.read = true;
                self.open = true;
                self.write = true;
                self.branch = true;
                self.admin = true;
            }
            "super" => {
                self.list = true;
                self.read = true;
                self.open = true;
                self.write = true;
                self.branch = true;
                self.admin = true;
                self.super_mode = true;
            }
            _ => {}
        }
    }

    fn deny(&mut self, mode: &str) {
        match mode {
            "=read" => self.read = false,
            "=open" => self.open = false,
            "=write" => self.write = false,
            "=branch" => self.branch = false,
            _ => {}
        }
    }

    /// Apply one protection row to `path` (a concrete path or a wildcard test
    /// path). `none` gives nothing and takes nothing away.
    pub(super) fn apply(&mut self, rule: &Rule, path: &str) {
        self.apply_matched(rule, depot_matches_strict(rule.path, path));
    }

    fn apply_matched(&mut self, rule: &Rule, matched: bool) {
        if !matched {
            return;
        }
        let (mode, legacy_dash) = match rule.mode.strip_prefix('-') {
            Some(rest) => (rest, true),
            None => (rule.mode, false),
        };
        if mode == "none" {
            return;
        }
        if rule.exclude || legacy_dash {
            if mode.starts_with('=') {
                self.deny(mode);
            } else {
                *self = Access::default();
            }
        } else if !mode.starts_with('=') {
            self.grant(mode);
        }
    }

    pub(super) fn level(&self) -> &'static str {
        if self.super_mode {
            "super"
        } else if self.admin {
            "admin"
        } else if self.write {
            "write"
        } else if self.open {
            "open"
        } else if self.read {
            "read"
        } else if self.list {
            "list"
        } else {
            "none"
        }
    }
}

/// The next word of `text`, which may stand in quotes, and what follows it.
fn word(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start();
    if let Some((inside, rest)) = text.strip_prefix('"').and_then(|quoted| quoted.split_once('"')) {
        return Some((inside, rest));
    }
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    (end > 0).then(|| text.split_at(end))
}

/// Reads one row and gives what is left of the line.
fn split(line: &str) -> Option<(Rule<'_>, &str)> {
    let (mode, rest) = word(line).filter(|(mode, _)| !mode.starts_with('#'))?;
    let (kind, rest) = word(rest)?;
    let (who, rest) = word(rest)?;
    let (host, rest) = word(rest)?;
    // An older table can hold the dash before the quote.
    let dashed = rest.trim_start().strip_prefix("-\"").map(|_| &rest.trim_start()[1..]);
    let (path, rest) = word(dashed.unwrap_or(rest))?;
    let bare = path.strip_prefix('-');
    let exclude = dashed.is_some() || bare.is_some();
    let group = kind.starts_with("group");
    Some((Rule { mode, who, group, host, path: bare.unwrap_or(path), exclude }, rest))
}

/// The rows of `table` with their line numbers.
pub(super) fn rules(table: &str) -> impl Iterator<Item = (usize, Rule<'_>)> {
    table.lines().zip(1..).filter_map(|(line, number)| Some((number, split(line)?.0)))
}

/// Store the table in the reference form: unnecessary quotes dropped, quotes
/// kept around a path with spaces, spaces in other fields written as `_`, and
/// comments and inline comments kept. Blank lines are dropped.
pub(super) fn canonical(table: &str) -> String {
    let mut lines = Vec::new();
    for line in table.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('#') {
            // The reference server drops a lone `#` comment row when saving,
            // while `##` and `###` rows are kept.
            if !line.starts_with("##") {
                continue;
            }
            lines.push(line.to_string());
            continue;
        }
        let Some((rule, rest)) = split(line) else {
            lines.push(line.to_string());
            continue;
        };
        let clean = |value: &str| -> String {
            value
                .chars()
                .map(|ch| if ch.is_whitespace() { '_' } else { ch })
                .collect()
        };
        let path = if rule.path.chars().any(char::is_whitespace) {
            format!("\"{}{}\"", if rule.exclude { "-" } else { "" }, rule.path)
        } else {
            format!("{}{}", if rule.exclude { "-" } else { "" }, rule.path)
        };
        let mut row = format!(
            "{} {} {} {} {}",
            rule.mode,
            if rule.group { "group" } else { "user" },
            clean(rule.who),
            clean(rule.host),
            path
        );
        let rest = rest.trim();
        if !rest.is_empty() {
            row.push('\t');
            row.push_str(rest);
        }
        lines.push(row);
    }
    lines.join("\n")
}

/// Whether `rule` is about `user` where this connection comes from.
pub(super) fn applies(st: &State, rule: &Rule, user: &str) -> bool {
    who_matches(st, rule, user) && CLIENT_HOST.with(|host| host_matches(rule.host, &host.borrow()))
}

/// Whether the rule's user or group field means `user`. Both may have wildcards.
pub(super) fn who_matches(st: &State, rule: &Rule, user: &str) -> bool {
    if !rule.group {
        return depot_matches_strict_exact(rule.who, user);
    }
    named_groups(st, rule.who).any(|name| {
        within(st, name).iter().any(|name| {
            st.groups.get(*name).is_some_and(|group| group.users.iter().any(|member| member == user))
        })
    })
}

fn named_groups<'a>(st: &'a State, pattern: &'a str) -> impl Iterator<Item = &'a str> {
    let exact = st.groups.get_key_value(pattern).map(|(name, _)| name.as_str());
    let wild = exact.is_none() && (pattern.contains('*') || pattern.contains("..."));
    let named = st.groups.keys().map(String::as_str).filter(move |name| wild && depot_matches_strict_exact(pattern, name));
    exact.into_iter().chain(named)
}

/// `group` and all groups in it. Groups can hold each other.
fn within<'a>(st: &'a State, group: &'a str) -> Vec<&'a str> {
    let mut found = vec![group];
    let mut at = 0;
    while let Some(name) = found.get(at) {
        for inner in st.groups.get(*name).into_iter().flat_map(|group| &group.subgroups) {
            if !found.contains(&inner.as_str()) {
                found.push(inner);
            }
        }
        at += 1;
    }
    found
}

/// Whether some path fits both patterns.
fn meet(left: &str, right: &str) -> bool {
    #[derive(PartialEq)]
    enum Part {
        Any,
        Star,
        One(char),
    }
    let parts = |mut text: &str| {
        let mut parts = Vec::new();
        while let Some(next) = text.chars().next() {
            let (part, length) = match next {
                '.' if text.starts_with("...") => (Part::Any, 3),
                '*' => (Part::Star, 1),
                _ => (Part::One(next), next.len_utf8()),
            };
            parts.push(part);
            text = &text[length..];
        }
        parts
    };
    let fold = |text: &str| if case_insensitive() { fold_case_name(text) } else { text.to_string() };
    let (left, right) = (parts(&fold(left)), parts(&fold(right)));
    // `below[r]`: whether the rest of `left` meets the rest of `right` from `r`.
    let mut below: Vec<bool> = Vec::new();
    for l in (0..=left.len()).rev() {
        let mut row = vec![false; right.len() + 1];
        for r in (0..=right.len()).rev() {
            let (a, b) = (left.get(l), right.get(r));
            let takes = |wild: Option<&Part>, other: Option<&Part>| match wild {
                Some(Part::Any) => other.is_some(),
                Some(Part::Star) => other.is_some_and(|other| *other != Part::One('/')),
                _ => false,
            };
            let wild = |part: Option<&Part>| matches!(part, Some(Part::Any | Part::Star));
            row[r] = (a.is_none() && b.is_none())
                || (wild(a) && below[r])
                || (wild(b) && row[r + 1])
                || (takes(a, b) && row[r + 1])
                || (takes(b, a) && below[r])
                || (a.is_some() && a == b && below[r + 1]);
        }
        below = row;
    }
    below[0]
}

/// The place of a mode among the others in the answer to `-m`.
fn rank(mode: &str) -> usize {
    let order = ["list", "=read", "=branch", "read", "=open", "open", "=write", "write", "review", "admin", "super"];
    order.iter().position(|known| *known == mode).map_or(0, |at| at + 1)
}

/// Whether a file argument names a pattern rather than one path.
fn is_pattern(pattern: &str) -> bool {
    pattern.contains('*') || pattern.contains("...")
}

fn display_mode(mode: &str) -> &str {
    match mode {
        "review" => "read",
        "owner" => "none",
        _ => mode,
    }
}

/// One token of a protection path pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum GlobToken {
    Char(char),
    Star,
    Any,
}

fn glob_tokens(pattern: &str) -> Vec<GlobToken> {
    let folded = if case_insensitive() { fold_case_name(pattern) } else { pattern.to_string() };
    let chars: Vec<char> = folded.chars().collect();
    let mut tokens = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        let ch = chars[at];
        if ch == '.' && chars.get(at + 1) == Some(&'.') && chars.get(at + 2) == Some(&'.') {
            tokens.push(GlobToken::Any);
            at += 3;
        } else if ch == '*' {
            tokens.push(GlobToken::Star);
            at += 1;
        } else if ch == '%'
            && chars.get(at + 1) == Some(&'%')
            && chars.get(at + 2).is_some_and(|next| next.is_ascii_digit())
        {
            tokens.push(GlobToken::Star);
            at += 3;
        } else {
            tokens.push(GlobToken::Char(ch));
            at += 1;
        }
    }
    tokens
}

fn glob_closure(tokens: &[GlobToken], starts: impl IntoIterator<Item = usize>) -> Vec<usize> {
    let mut seen = vec![false; tokens.len() + 1];
    let mut queue = VecDeque::new();
    for pos in starts {
        if pos <= tokens.len() && !seen[pos] {
            seen[pos] = true;
            queue.push_back(pos);
        }
    }
    while let Some(pos) = queue.pop_front() {
        if matches!(tokens.get(pos), Some(GlobToken::Star | GlobToken::Any)) && pos + 1 <= tokens.len() && !seen[pos + 1] {
            seen[pos + 1] = true;
            queue.push_back(pos + 1);
        }
    }
    (0..=tokens.len()).filter(|pos| seen[*pos]).collect()
}

fn glob_step(tokens: &[GlobToken], states: &[usize], ch: char) -> Vec<usize> {
    let mut next = Vec::new();
    for &pos in states {
        match tokens.get(pos) {
            Some(GlobToken::Char(expected)) if *expected == ch => next.push(pos + 1),
            Some(GlobToken::Star) if ch != '/' => next.push(pos),
            Some(GlobToken::Any) => next.push(pos),
            _ => {}
        }
    }
    glob_closure(tokens, next)
}

fn level_rank(level: &str) -> usize {
    match level {
        "list" => 1,
        "read" | "review" => 2,
        "open" => 3,
        "write" => 4,
        "admin" => 5,
        "super" => 6,
        _ => 0,
    }
}

fn component_index(
    components: &mut Vec<Vec<GlobToken>>,
    indices: &mut HashMap<Vec<GlobToken>, usize>,
    pattern: &str,
) -> usize {
    let tokens = glob_tokens(pattern);
    if let Some(index) = indices.get(&tokens) {
        return *index;
    }
    let index = components.len();
    indices.insert(tokens.clone(), index);
    components.push(tokens);
    index
}

/// The highest effective level over paths that match every required pattern.
/// All matching rules are walked in table order for each path; the regular
/// path patterns are explored as a finite product automaton so exclusions and
/// right denials are evaluated per concrete path instead of on the patterns.
fn best_access_level(
    rules: &[(usize, Rule)],
    host: &str,
    required: &[&str],
) -> Option<&'static str> {
    let mut components: Vec<Vec<GlobToken>> = Vec::new();
    let mut indices: HashMap<Vec<GlobToken>, usize> = HashMap::new();
    let required_components: Vec<usize> = required
        .iter()
        .map(|pattern| component_index(&mut components, &mut indices, pattern))
        .collect();
    let mut rule_entries: Vec<(&Rule, usize)> = Vec::new();
    for (_, rule) in rules {
        if !host_matches(rule.host, host) {
            continue;
        }
        if !required.iter().all(|pattern| meet(rule.path, pattern)) {
            continue;
        }
        let component = component_index(&mut components, &mut indices, rule.path);
        rule_entries.push((rule, component));
    }
    let mut required_mask = vec![false; components.len()];
    for index in &required_components {
        required_mask[*index] = true;
    }
    let mut literal = HashSet::new();
    for component in &components {
        for token in component {
            if let GlobToken::Char(ch) = token {
                literal.insert(*ch);
            }
        }
    }
    let mut alphabet: Vec<char> = literal.iter().copied().collect();
    alphabet.sort_unstable();
    if !literal.contains(&'/') {
        alphabet.push('/');
    }
    let mut other = '\u{0}';
    while literal.contains(&other) || other == '/' {
        other = char::from_u32(other as u32 + 1).unwrap_or('\u{10FFFF}');
    }
    alphabet.push(other);
    alphabet.dedup();

    let start: Vec<Vec<usize>> = components.iter().map(|tokens| glob_closure(tokens, [0])).collect();
    let mut visited: HashSet<Vec<Vec<usize>>> = HashSet::new();
    let mut queue = VecDeque::new();
    visited.insert(start.clone());
    queue.push_back(start);
    let mut best: Option<&'static str> = None;
    let mut best_rank = 0usize;
    while let Some(state) = queue.pop_front() {
        if required_components
            .iter()
            .all(|index| state[*index].contains(&components[*index].len()))
        {
            let mut access = Access::default();
            for (rule, component) in &rule_entries {
                let matched = state[*component].contains(&components[*component].len());
                access.apply_matched(rule, matched);
            }
            let level = access.level();
            let rank = level_rank(level);
            if best.is_none() || rank > best_rank {
                best = Some(level);
                best_rank = rank;
            }
        }
        for &ch in &alphabet {
            let mut next = Vec::with_capacity(components.len());
            let mut alive = true;
            for (index, tokens) in components.iter().enumerate() {
                let stepped = glob_step(tokens, &state[index], ch);
                if required_mask[index] && stepped.is_empty() {
                    alive = false;
                    break;
                }
                next.push(stepped);
            }
            if !alive {
                continue;
            }
            if visited.insert(next.clone()) {
                queue.push_back(next);
            }
        }
    }
    best
}

/// Whether the rules give any effective access on a path matching both
/// patterns.
fn accessible_between(rules: &[(usize, Rule)], host: &str, left: &str, right: &str) -> bool {
    best_access_level(rules, host, &[left, right]).is_some_and(|level| level_rank(level) > 0)
}

/// The effective access of `rules` to a wildcard pattern: the highest level
/// reached on any concrete path the pattern covers.
fn effective_wildcard(rules: &[(usize, Rule)], pattern: &str, host: &str) -> String {
    best_access_level(rules, host, &[pattern])
        .map(display_mode)
        .unwrap_or("none")
        .to_string()
}

/// The access after walking `rules` in order for one path.
fn access_for_rows(rules: &[(usize, Rule)], path: &str, host: &str) -> Access {
    let mut access = Access::default();
    for (_, rule) in rules {
        if !host_matches(rule.host, host) {
            continue;
        }
        access.apply(rule, path);
    }
    access
}

/// The highest granted mode, ignoring exclusions, for exact or wildcard paths.
/// For an own `-m` query a grant only counts when its path intersection with
/// the queried pattern has some effective access.
fn raw_highest(
    rules: &[(usize, Rule)],
    pattern: &str,
    host: &str,
    accessible_only: bool,
) -> String {
    let (mut best, mut any) = ("none", false);
    for (_, rule) in rules {
        if !host_matches(rule.host, host) {
            continue;
        }
        if rule.exclude || !meet(rule.path, pattern) {
            continue;
        }
        if accessible_only && !accessible_between(rules, host, pattern, rule.path) {
            continue;
        }
        any = true;
        if rank(rule.mode) > rank(best) {
            best = rule.mode;
        }
    }
    if any { best } else { "none" }.to_string()
}

/// The summary for `-M`, or the gate used by own `-m`.
fn effective(rules: &[(usize, Rule)], pattern: &str, host: &str) -> String {
    if is_pattern(pattern) {
        effective_wildcard(rules, pattern, host)
    } else {
        display_mode(access_for_rows(rules, pattern, host).level()).to_string()
    }
}

#[derive(Default)]
struct Asked {
    all: bool,
    highest: bool,
    strict_highest: bool,
    here: bool,
    stream_only: bool,
    all_kinds: bool,
    spec: Option<String>,
    group: Option<String>,
    user: Option<String>,
    host: Option<String>,
    files: Vec<String>,
}

/// Reads the options. What is wrong comes back as a message and whether the
/// usage belongs to it.
fn asked(args: &[String]) -> Result<Asked, (Refusal, bool)> {
    let mut asked = Asked::default();
    let mut rest = args.iter();
    while let Some(options) = rest.as_slice().first().and_then(|arg| arg.strip_prefix('-')).filter(|text| !text.is_empty()) {
        rest.next();
        for (at, option) in options.char_indices() {
            let named = vec![("option", option.to_string())];
            match option {
                'a' => asked.all = true,
                'm' => asked.highest = true,
                'M' => asked.strict_highest = true,
                'H' => asked.here = true,
                'S' => asked.stream_only = true,
                'A' => asked.all_kinds = true,
                'g' | 'u' | 'h' | 's' => {
                    let own = &options[at + 1..];
                    let value = if own.is_empty() { rest.next().cloned() } else { Some(own.to_string()) };
                    let Some(value) = value else {
                        return Err((("822150149", "Option: -%option% needs argument.", named), true));
                    };
                    *match option {
                        'g' => &mut asked.group,
                        'u' => &mut asked.user,
                        'h' => &mut asked.host,
                        _ => &mut asked.spec,
                    } = Some(value);
                    break;
                }
                _ => return Err((("822150148", "Invalid option: -%option%.", named), true)),
            }
        }
    }
    asked.files = rest.cloned().collect();
    if asked.strict_highest && asked.all {
        return Err(((USAGE_M.0, USAGE_M.1, Vec::new()), false));
    }
    let subjects = [asked.all, asked.group.is_some(), asked.user.is_some()];
    if subjects.into_iter().filter(|given| *given).count() > 1 || (asked.here && asked.host.is_some()) {
        return Err(((USAGE.0, USAGE.1, Vec::new()), false));
    }
    if asked.strict_highest && (asked.stream_only || asked.all_kinds || asked.spec.is_some()) {
        return Err(((USAGE_M.0, USAGE_M.1, Vec::new()), false));
    }
    if (asked.stream_only && asked.all_kinds) || (asked.all_kinds && asked.highest) {
        return Err(((USAGE.0, USAGE.1, Vec::new()), false));
    }
    if asked.files.iter().any(String::is_empty) {
        return Err((("805378144", "An empty string is not allowed as a file name.", Vec::new()), false));
    }
    Ok(asked)
}

/// What is wrong with a `-s` specification, if anything.
fn spec_refusal(spec: &str) -> Option<Refusal> {
    let relative = |text: &str| {
        Some((
            "822155274",
            "Relative paths (., ..) not allowed in '%id%'.",
            vec![("id", text.to_string())],
        ))
    };
    if !(spec.starts_with("//") || spec.starts_with('/') || spec.starts_with("./")) {
        return relative(spec);
    }
    if spec.contains('@') {
        return Some((
            "822155271",
            "Revision chars (@, #) not allowed in '%id%'.",
            vec![("id", spec.to_string())],
        ));
    }
    let Some((path, rev)) = spec.rsplit_once('#') else {
        return Some((
            "822155281",
            "Invalid revision number '%rev%'.",
            vec![("rev", spec.to_string())],
        ));
    };
    if path.is_empty()
        || path.contains('#')
        || rev.is_empty()
        || !rev.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Some((
            "822155281",
            "Invalid revision number '%rev%'.",
            vec![("rev", spec.to_string())],
        ));
    }
    let rest = if let Some(rest) = path.strip_prefix("//") {
        rest
    } else if let Some(rest) = path.strip_prefix('/') {
        rest
    } else if let Some(rest) = path.strip_prefix("./") {
        rest
    } else {
        path
    };
    if !rest.is_empty() {
        for part in rest.split('/') {
            if part.is_empty() {
                return Some((
                    "822155273",
                    "Null directory (//) not allowed in '%id%'.",
                    vec![("id", spec.to_string())],
                ));
            }
            if part == "." || part == ".." {
                return relative(spec);
            }
            if part.contains('*') || part.contains("...") {
                return Some((
                    "822155275",
                    "Wildcards (*, %%%%x, ...) not allowed in '%id%'.",
                    vec![("id", spec.to_string())],
                ));
            }
        }
    }
    None
}

/// Answers `protects`. Only a super user sees rules about others.
pub(super) fn answer(
    stream: &mut impl Write,
    state: &Arc<RwLock<State>>,
    (client, user, cwd): (&str, &str, &str),
    msg: &Message,
) -> std::io::Result<()> {
    let args: Vec<String> = msg.args().iter().map(|arg| String::from_utf8_lossy(arg).into_owned()).collect();
    let asked = match asked(&args) {
        Ok(asked) => asked,
        Err((refusal, usage)) => {
            say(stream, &refusal, usage.then_some(USAGE).as_slice(), &[])?;
            return send_release(stream);
        }
    };
    let table = state.read_ok().protects.clone();
    if table.trim().is_empty() {
        send_message_line(stream, "807606728", "Protections table is empty.", &[])?;
        return send_release(stream);
    }
    let others = asked.all || asked.group.is_some() || asked.user.is_some();
    if (others || asked.spec.is_some()) && !require_super(stream, state, user)? {
        return Ok(());
    }
    if let Some(spec) = &asked.spec {
        if let Some(refusal) = spec_refusal(spec) {
            say(stream, &refusal, &[], &[])?;
        } else {
            let path = spec.rsplit_once('#').map_or(spec.as_str(), |(path, _)| path);
            let has_spec_depot = state
                .read_ok()
                .depots
                .values()
                .any(|depot| depot.kind == "spec");
            if !path.starts_with("//") || !has_spec_depot {
                send_message_line(
                    stream,
                    "822155366",
                    "Unintelligible revision specification '%arg%'.",
                    &[("arg", path)],
                )?;
            } else {
                // Historical specification snapshots are not stored; a valid
                // spec depot argument resolves to a missing revision here.
                send_message_line(
                    stream,
                    "554768782",
                    "[%argc% - no|No] file(s) at that revision.",
                    &[("argc", spec)],
                )?;
            }
        }
        return send_release(stream);
    }
    let host = asked.host.clone().or_else(|| asked.here.then(|| CLIENT_HOST.with(|host| host.borrow().clone())));
    let effective_host = host
        .clone()
        .unwrap_or_else(|| CLIENT_HOST.with(|host| host.borrow().clone()));
    let every = asked.all;
    let mut rows: Vec<(usize, Rule)> = Vec::new();
    {
        let st = state.read_ok();
        rows.extend(rules(&table).filter(|(_, rule)| {
            let who = match &asked.group {
                _ if every => true,
                Some(group) => rule.group && named_groups(&st, rule.who).any(|name| within(&st, name).contains(&group.as_str())),
                None => who_matches(&st, rule, asked.user.as_deref().unwrap_or(user)),
            };
            who && host.as_ref().is_none_or(|host| host_matches(rule.host, host))
        }));
    }
    if asked.stream_only {
        rows.clear();
    }
    let others_target = asked.all
        || asked.group.is_some()
        || asked.user.as_deref().is_some_and(|target| target != user);
    let caller_super = {
        let st = state.read_ok();
        is_super_user(&st, user)
    };
    let filter_own_rows = !others_target && !caller_super && !asked.files.is_empty();
    let whole = String::new();
    for typed in asked.files.iter().chain(asked.files.is_empty().then_some(&whole)) {
        let refusal = {
            let st = state.read_ok();
            match Pick::parse(&st, client, cwd, typed) {
                Err(refusal) => Err(refusal),
                Ok(pick) if pick.marked => {
                    Err(("805378145", "A revision specification (# or @) cannot be used here.", Vec::new()))
                }
                Ok(pick) => match pick.nothing(&st, client, false) {
                    refusal if refusal.0 == "838998116" && !typed.is_empty() => Err(refusal),
                    _ => Ok(pick.pattern),
                },
            }
        };
        let pattern = match refusal {
            Ok(pattern) => pattern,
            Err(refusal) => {
                refuse(stream, &refusal)?;
                continue;
            }
        };
        let near = |(_, rule): &(usize, Rule)| meet(rule.path, &pattern);
        if asked.highest || asked.strict_highest {
            let perm = if asked.strict_highest {
                effective(&rows, &pattern, &effective_host)
            } else if others_target {
                raw_highest(&rows, &pattern, &effective_host, false)
            } else {
                raw_highest(&rows, &pattern, &effective_host, true)
            };
            send_message_line(stream, "285219268", "%perm%", &[("perm", &perm)])?;
            continue;
        }
        let keep = |row: &(usize, Rule)| {
            if !near(row) {
                return false;
            }
            if filter_own_rows {
                accessible_between(&rows, &effective_host, &pattern, row.1.path)
            } else {
                true
            }
        };
        for (number, rule) in rows.iter().filter(|row| keep(row)) {
            let values = [
                ("perm", rule.mode),
                ("isgroup", if rule.group { "group" } else { "user" }),
                ("user", rule.who),
                ("ipaddr", rule.host),
                ("mapFlag", if rule.exclude { "-" } else { "" }),
                ("depotFile", rule.path),
                ("+line", &number.to_string()),
                ("+isgroup", if rule.group { "1" } else { "" }),
                ("+unmap", if rule.exclude { "1" } else { "" }),
                ("+path", rule.path),
            ];
            let text = "%perm% %isgroup% %user% %ipaddr% %mapFlag%%depotFile%";
            send_message_line(stream, "369105336", text, &values)?;
        }
    }
    send_release(stream)
}

/// Sends `refusal` with more lines that belong to it.
pub(super) fn say(
    stream: &mut impl Write,
    (code, text, values): &Refusal,
    more: &[(&str, &str)],
    other: &[(&str, &str)],
) -> std::io::Result<()> {
    let mut m = Message::new();
    m.put("code0", *code).put("fmt0", *text);
    for (at, (code, text)) in (1..).zip(more) {
        m.put(format!("code{at}"), *code).put(format!("fmt{at}"), *text);
    }
    let own = values.iter().map(|(name, value)| (*name, value.as_str()));
    for (name, value) in own.chain(other.iter().copied()) {
        m.put(name, value);
    }
    m.put("func", "client-Message");
    send(stream, &m)
}

const MODES: [&str; 13] = [
    "none", "list", "read", "=read", "review", "open", "=open", "write", "=write", "=branch", "owner", "admin", "super",
];

/// What is wrong with a line of a new table.
fn fault(line: &str) -> Option<Refusal> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let count = ("822153260", "Wrong number of words for field '%field%'.", vec![("field", "Protections".to_string())]);
    let Some((rule, rest)) = split(line).filter(|_| !line.contains("-\"")) else { return Some(count) };
    let rest = rest.trim();
    if !(rest.is_empty() || rest.starts_with("##")) {
        return Some(count);
    }
    if !MODES.contains(&rule.mode) {
        let values = vec![("type", "permission".to_string()), ("arg", rule.mode.to_string())];
        return Some(("838932482", "Invalid %type% '%arg%'.", values));
    }
    let kind = word(line).and_then(|(_, rest)| word(rest)).map_or("", |(kind, _)| kind);
    if !matches!(kind, "user" | "group") {
        let text = "Indicator must be 'user' or 'group', not '%value%'.";
        return Some(("822155347", text, vec![("value", kind.to_string())]));
    }
    None
}

/// Checks the form of a new table. False: it was refused, and this said why. A
/// row nobody can read would otherwise protect nothing without a word.
pub(super) fn check(stream: &mut impl Write, spec: &str) -> std::io::Result<bool> {
    let domain = ("822353219", "Error in %domain% specification.");
    let lines = spec.lines().zip(1..).skip_while(|(line, _)| !line.starts_with("Protections:")).skip(1);
    for (line, number) in lines.take_while(|(line, _)| line.is_empty() || line.starts_with(char::is_whitespace)) {
        if let Some(refusal) = fault(line) {
            let more = [("822153267", "Error detected at line %line%."), domain];
            say(stream, &refusal, &more, &[("line", &number.to_string()), ("domain", "protect")])?;
            return Ok(false);
        }
    }
    let table = spec_field(spec, "Protections").unwrap_or_default();
    let keeps = rules(&table).any(|(_, rule)| {
        rule.mode == "super" && !rule.exclude && depot_matches_strict(rule.path, "//...")
    });
    let fallback = std::env::var("FORCECRAFT_SUPERUSER").is_ok_and(|name| !name.is_empty());
    if !(keeps || fallback || table.trim().is_empty()) {
        let text = "Can't delete last valid 'super' entry from protections table.";
        say(stream, &("807606741", text, Vec::new()), &[domain], &[("domain", "protect")])?;
        return Ok(false);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_read_with_quotes_and_comments() {
        let table = "read user v * //...\n## note\nlist user \"v\"  *\t\"-//depot/a b/...\" ## why\n\nlist group g 10.* -\"//d/x y\"";
        let read = |(number, rule): (usize, Rule)| format!("{number} {} {} {} {} {}", rule.who, rule.group, rule.host, rule.exclude, rule.path);
        let rows: Vec<String> = rules(table).map(read).collect();
        assert_eq!(rows, ["1 v false * false //...", "3 v false * true //depot/a b/...", "5 g true 10.* true //d/x y"]);
    }

    #[test]
    fn patterns_meet_when_a_path_fits_both() {
        for (left, right, expected) in [
            ("//...", "//d/a", true),
            ("//d/x/...", "//d/...", true),
            ("//d/*/k", "//d/r/*", true),
            ("//d/*/k", "//d/r/s/*", false),
            ("//d/a*", "//d/*b", true),
            ("//d/.../x", "//d/x", false),
            ("//d/x/...", "//d/y/...", false),
            ("//d/é...", "//d/*é", true),
        ] {
            assert_eq!(meet(left, right), expected, "{left} {right}");
            assert_eq!(meet(right, left), expected, "{right} {left}");
        }
    }

    #[test]
    fn a_table_that_cannot_be_read_is_refused() {
        for (line, code) in [
            ("bogus user v * //...", "838932482"),
            ("LIST user v * -//d/...", "838932482"),
            ("list usr v * //...", "822155347"),
            ("list user v *", "822153260"),
            ("list user v * //d/a b", "822153260"),
            ("list user v * -\"//d/a b\"", "822153260"),
        ] {
            assert_eq!(fault(line).map(|refusal| refusal.0), Some(code), "{line}");
        }
        for line in ["", "## note", "=read group g 10.*,::1 -//d/...", "list user v * \"-//d/a b\" ## why"] {
            assert!(fault(line).is_none(), "{line}");
        }
        let ok = |table: &str| check(&mut Vec::new(), &format!("Protections:\n\t{table}\n")).unwrap();
        assert!(ok("super user u * //...") && ok("super group g 10.* //...") && ok(""));
        assert!(!ok("write user u * //...") && !ok("super user u * -//...") && !ok("super user u * //d/..."));
    }

    #[test]
    fn a_person_sees_the_rules_about_them() {
        let table = "write user * * //...\nread group big * //depot/r/...\nlist user v * -//depot/x/...\nread user v 10.0.0.1 //depot/x/y/...\nsuper user u * //...\n";
        let mut st = default_state();
        st.protects = table.into();
        let group = |name: &str, users: &[&str], subgroups: &[&str]| GroupRecord {
            name: name.into(),
            users: users.iter().map(|user| user.to_string()).collect(),
            subgroups: subgroups.iter().map(|group| group.to_string()).collect(),
            ..Default::default()
        };
        // Each group is in the other.
        st.groups.insert("big".into(), group("big", &[], &["g"]));
        st.groups.insert("g".into(), group("g", &["v"], &["big"]));
        let state = Arc::new(RwLock::new(st));
        let go = |user: &str, args: &str| -> String {
            let mut msg = Message::new();
            msg.put("func", "user-protects");
            args.split_whitespace().for_each(|arg| drop(msg.put("", arg)));
            let mut out = Vec::new();
            answer(&mut out, &state, ("c", user, "/w"), &msg).unwrap();
            let (mut input, mut said) = (out.as_slice(), Vec::new());
            while let Some(message) = decode(&mut input).unwrap() {
                let get = |name: &str| message.get_str(name).unwrap_or_default().to_string();
                match get("code0").as_str() {
                    "369105336" => said.push(format!("{}{}{}", get("perm"), get("mapFlag"), get("depotFile"))),
                    "285219268" => said.push(get("perm")),
                    "" => {}
                    code => said.push(code.to_string()),
                }
            }
            said.join(" ")
        };
        let mine = "write//... read//depot/r/... list-//depot/x/... read//depot/x/y/...";
        for (user, args, expected) in [
            ("v", "", mine),
            ("u", "-u v", mine),
            ("u", "-uv", mine),
            ("v", "-u u", "805705769"),
            ("v", "-a", "805705769"),
            ("v", "-g g", "805705769"),
            ("v", "-h 10.9.9.9", "write//... read//depot/r/... list-//depot/x/..."),
            ("u", "-a", "write//... read//depot/r/... list-//depot/x/... read//depot/x/y/... super//..."),
            ("u", "-g g", "read//depot/r/..."),
            ("u", "-g none", ""),
            ("u", "", "write//... super//..."),
            ("v", "//depot/r/* //depot/x/a", "write//... read//depot/r/..."),
            ("v", "-m", "write"),
            ("v", "-M", "write"),
            ("v", "-m //depot/x/a //depot/x/y/z //depot/x/...", "none none none"),
            ("v", "-M //depot/x/a //depot/x/y/z //depot/x/...", "none none none"),
            ("u", "-m -u v //depot/x/a", "write"),
            ("u", "-m -u v //depot/x/y/z", "write"),
            ("u", "-M -u v //depot/x/a", "none"),
            ("u", "-M -u v //depot/x/y/z", "none"),
            ("u", "-am", "super"),
            ("u", "-m -g g", "read"),
            ("u", "-m -g none", "none"),
            ("u", "-S", ""),
            ("u", "-A", "write//... super//..."),
            ("u", "-S -m", "none"),
            ("u", "-A -m", "805379411"),
            ("u", "-S -A", "805379411"),
            ("u", "-M -a", "805379549"),
            ("u", "-M -S", "805379549"),
            ("u", "-s foo", "822155274"),
            ("u", "-s //spec/1", "822155281"),
            ("u", "-s //spec/...@1", "822155271"),
            ("u", "-s //spec/1#1", "822155366"),
            ("u", "-s ./foo", "822155281"),
            ("u", "-s ./foo#1", "822155366"),
            ("u", "-s ./foo@1", "822155271"),
            ("u", "-s ../foo#1", "822155274"),
            ("u", "-s /./foo#1", "822155274"),
            ("u", "-s .//foo#1", "822155273"),
            ("u", "-s //spec/...#0", "822155275"),
            ("u", "-s //spec/...#1", "822155275"),
            ("u", "-s //spec/*#1", "822155275"),
            ("u", "-s //spec/a...b#1", "822155275"),
            ("u", "-a -u v", "805379411"),
            ("u", "-u", "822150149"),
            ("u", "-x", "822150148"),
            ("u", "//depot/a#1", "805378145"),
        ] {
            assert_eq!(go(user, args), expected, "{user} {args}");
        }
    }

    #[test]
    fn quoted_table_values_are_canonicalised() {
        let input = "super user super * //...\n# single\n#no-space\n## note\n### triple\nwrite user \"v\" * \"//depot/a b.txt\" ## why\nlist group \"g h\" \"10.0.0.1, 127.*\" \"-//depot/c d\"\n\nread user v * \"//depot/plain.txt\"";
        assert_eq!(
            canonical(input),
            "super user super * //...\n## note\n### triple\nwrite user v * \"//depot/a b.txt\"\t## why\nlist group g_h 10.0.0.1,_127.* \"-//depot/c d\"\nread user v * //depot/plain.txt"
        );
        let parsed: Vec<String> = rules(&canonical(input))
            .map(|(_, rule)| format!("{} {} {} {} {} {}", rule.mode, rule.group, rule.who, rule.host, rule.exclude, rule.path))
            .collect();
        assert_eq!(
            parsed,
            [
                "super false super * false //...",
                "write false v * false //depot/a b.txt",
                "list true g_h 10.0.0.1,_127.* true //depot/c d",
                "read false v * false //depot/plain.txt",
            ]
        );
    }

    #[test]
    fn rights_follow_order_and_leave_other_capabilities() {
        let apply = |lines: &[&str]| {
            let mut access = Access::default();
            for line in lines {
                let (rule, _) = split(line).unwrap();
                access.apply(&rule, "//depot/a");
            }
            access
        };
        let read_denied = apply(&[
            "write user v * //...",
            "=read user v * -//depot/a",
        ]);
        assert_eq!(read_denied.level(), "write");
        assert!(read_denied.open && read_denied.write && !read_denied.read);
        let restored = apply(&[
            "=read user v * -//depot/a",
            "write user v * //...",
        ]);
        assert!(restored.read && restored.open && restored.write);
        let open_denied = apply(&[
            "write user v * //...",
            "=open user v * -//depot/a",
        ]);
        assert_eq!(open_denied.level(), "write");
        assert!(open_denied.read && !open_denied.open && open_denied.write);
        let write_denied = apply(&[
            "write user v * //...",
            "=write user v * -//depot/a",
        ]);
        assert_eq!(write_denied.level(), "open");
        assert!(write_denied.read && write_denied.open && !write_denied.write);
        let branch_denied = apply(&[
            "write user v * //...",
            "=branch user v * -//depot/a",
        ]);
        assert_eq!(branch_denied.level(), "write");
        assert!(branch_denied.read && branch_denied.open && branch_denied.write && !branch_denied.branch);
    }

    #[test]
    fn spec_source_resolves_against_a_spec_depot() {
        let mut st = default_state();
        st.protects = "super user u * //...\n".to_string();
        st.depots.insert(
            "spec".to_string(),
            DepotRecord {
                name: "spec".to_string(),
                kind: "spec".to_string(),
                ..Default::default()
            },
        );
        let state = Arc::new(RwLock::new(st));
        let ask = |spec: &str| -> Vec<String> {
            let mut msg = Message::new();
            msg.put("func", "user-protects").put("", "-s").put("", spec);
            let mut out = Vec::new();
            answer(&mut out, &state, ("c", "u", "/w"), &msg).unwrap();
            let (mut input, mut codes) = (out.as_slice(), Vec::new());
            while let Some(message) = decode(&mut input).unwrap() {
                let code = message.get_str("code0").unwrap_or_default();
                if !code.is_empty() {
                    codes.push(code.to_string());
                }
            }
            codes
        };
        for (spec, want) in [
            ("//spec/1#1", "554768782"),
            ("//spec/...#1", "822155275"),
            ("//spec/*#1", "822155275"),
            ("//spec/a...b#1", "822155275"),
            ("./foo#1", "822155366"),
            ("./foo", "822155281"),
            ("./foo@1", "822155271"),
        ] {
            assert_eq!(ask(spec), [want], "{spec}");
        }
    }

    fn protects_answer(table: &str, user: &str, args: &str) -> String {
        let mut st = default_state();
        st.protects = table.to_string();
        let state = Arc::new(RwLock::new(st));
        let mut msg = Message::new();
        msg.put("func", "user-protects");
        args.split_whitespace().for_each(|arg| {
            let _ = msg.put("", arg);
        });
        let mut out = Vec::new();
        answer(&mut out, &state, ("c", user, "/w"), &msg).unwrap();
        let (mut input, mut said) = (out.as_slice(), Vec::new());
        while let Some(message) = decode(&mut input).unwrap() {
            let get = |name: &str| message.get_str(name).unwrap_or_default().to_string();
            match get("code0").as_str() {
                "369105336" => said.push(format!("{}{}{}", get("perm"), get("mapFlag"), get("depotFile"))),
                "285219268" => said.push(get("perm")),
                "" => {}
                code => said.push(code.to_string()),
            }
        }
        said.join(" ")
    }

    #[test]
    fn wildcard_effective_and_own_m_results_follow_paths() {
        let table = "super user super * //...\n\
read user plain * //depot/a/...\n\
write user plain * //depot/b/...\n\
=write user plain * -//depot/b/file.txt\n\
review user plain * //depot/c/...\n\
admin user plain * //depot/d/...\n";
        for (who, args, want) in [
            ("plain", "-M //depot/a/...", "read"),
            ("plain", "-m //depot/a/...", "read"),
            ("plain", "-M //depot/b/...", "write"),
            ("plain", "-m //depot/b/...", "write"),
            ("plain", "-M //depot/b/file.txt", "open"),
            ("plain", "-m //depot/b/file.txt", "write"),
            ("plain", "-M //depot/c/...", "read"),
            ("plain", "-m //depot/c/...", "review"),
            ("plain", "-M //depot/...", "admin"),
            ("plain", "-m //depot/...", "admin"),
            ("plain", "-M //depot/missing/...", "none"),
            ("plain", "-m //depot/missing/...", "none"),
            ("super", "-M -u plain //depot/b/file.txt", "open"),
            ("super", "-m -u plain //depot/b/file.txt", "write"),
            ("super", "-M -u plain //depot/missing/...", "none"),
            ("super", "-m -u plain //depot/missing/...", "none"),
            ("super", "-M -u plain //depot/...", "admin"),
            ("super", "-m -u plain //depot/...", "admin"),
        ] {
            assert_eq!(protects_answer(table, who, args), want, "{who} {args}");
        }
    }

    #[test]
    fn own_file_queries_omit_rows_without_effective_access() {
        let table = "super user super * //...\n\
write user plain * //depot/only/...\n\
write user plain * -//depot/only/...\n\
read user plain * //depot/other/...\n\
owner user plain * //depot/owner/...\n";
        for (who, args, want) in [
            ("plain", "//depot/only/...", ""),
            ("plain", "//depot/owner/...", ""),
            ("plain", "//depot/other/...", "read//depot/other/..."),
            ("plain", "//depot/...", "read//depot/other/..."),
            ("plain", "-m //depot/only/...", "none"),
            ("plain", "-M //depot/only/...", "none"),
            ("plain", "-m //depot/...", "read"),
            ("plain", "-M //depot/...", "read"),
            ("plain", "", "write//depot/only/... write-//depot/only/... read//depot/other/... owner//depot/owner/..."),
            ("super", "-u plain //depot/only/...", "write//depot/only/... write-//depot/only/..."),
            ("super", "-m -u plain //depot/only/...", "write"),
            ("super", "-M -u plain //depot/only/...", "none"),
            (
                "super",
                "-a //depot/...",
                "super//... write//depot/only/... write-//depot/only/... read//depot/other/... owner//depot/owner/...",
            ),
        ] {
            assert_eq!(protects_answer(table, who, args), want, "{who} {args}");
        }
    }
}
