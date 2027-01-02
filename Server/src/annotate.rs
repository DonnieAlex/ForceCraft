//! `annotate`: which revision or changelist each line of a file came with.

use super::pick::{refuse, Pick, Refusal};
use super::*;
use std::borrow::Cow;
use std::collections::HashSet;

const USAGE: (&str, &str) = (
    "805379361",
    "Usage: %'annotate [ -a ] [ -c | -i | -I ] [ -q ] [ -t ] [ -u ] [ -T ] [ -db | -dl | -dw ] files ...'%",
);

#[derive(Default)]
struct Asked {
    /// Lines that are gone as well.
    all: bool,
    /// Number the lines by changelist.
    changes: bool,
    /// Follow a file to where it was branched or moved from.
    follow: bool,
    /// Follow every integration into the file, line by line.
    follow_all: bool,
    quiet: bool,
    binary: bool,
    users: bool,
    /// `b`, `l` or `w`: what does not count when lines are compared.
    ignore: Option<char>,
    /// Align the line number field to this tab stop when set.
    tab: Option<i64>,
    files: Vec<String>,
}

fn tab_stop(value: &str) -> i64 {
    match value.parse::<i64>() {
        Ok(number) if number != 0 && number.abs() <= 80 => number,
        _ => 8,
    }
}

fn asked(args: &[String]) -> Result<Asked, (Refusal, bool)> {
    let mut asked = Asked::default();
    let mut rest = args.iter();
    while let Some(arg) = rest.as_slice().first() {
        if !arg.starts_with('-') || arg == "-" {
            break;
        }
        rest.next();
        if arg.starts_with("--") {
            if let Some(value) = arg.strip_prefix("--tab=") {
                if asked.tab.is_none() {
                    asked.tab = Some(tab_stop(value));
                }
            } else if arg == "--tab" {
                if asked.tab.is_none() {
                    asked.tab = Some(8);
                }
            } else {
                let name = &arg[1..];
                let named = vec![("option", name.to_string())];
                return Err((("822150148", "Invalid option: -%option%.", named), true));
            }
            continue;
        }
        let options = &arg[1..];
        for (at, option) in options.char_indices() {
            let named = |name: char| vec![("option", name.to_string())];
            match option {
                'a' => asked.all = true,
                'c' => asked.changes = true,
                'i' => asked.follow = true,
                'I' => asked.follow_all = true,
                'q' => asked.quiet = true,
                't' => asked.binary = true,
                'u' => asked.users = true,
                'T' => {
                    if asked.tab.is_none() {
                        asked.tab = Some(8);
                    }
                }
                'd' => {
                    let own = &options[at + 1..];
                    let value = if own.is_empty() { rest.next().map(String::as_str) } else { Some(own) };
                    let Some(value) = value else {
                        return Err((("822150149", "Option: -%option% needs argument.", named(option)), true));
                    };
                    asked.ignore = value.chars().find(|flag| matches!(flag, 'b' | 'l' | 'w'));
                    break;
                }
                _ => return Err((("822150148", "Invalid option: -%option%.", named(option)), true)),
            }
        }
    }
    if asked.follow && asked.follow_all {
        // A conflicting pair is refused with the usage line alone.
        return Err(((USAGE.0, USAGE.1, Vec::new()), false));
    }
    asked.files = rest.cloned().collect();
    if asked.files.is_empty() {
        return Err((("805372935", "Missing/wrong number of arguments.", Vec::new()), true));
    }
    if asked.files.iter().any(String::is_empty) {
        return Err((("805378144", "An empty string is not allowed as a file name.", Vec::new()), false));
    }
    Ok(asked)
}

/// One revision whose text is read.
struct Step {
    depot: String,
    rev: u32,
    change: u32,
}

#[derive(Clone)]
struct ChainEntry {
    depot: String,
    lower: u32,
    upper: u32,
}

struct Line {
    text: String,
    first: u32,
    last: u32,
    gone: bool,
    first_rev: u32,
    last_rev: u32,
    chain: Vec<ChainEntry>,
}

#[derive(Clone)]
struct SourceLine {
    text: String,
    change: u32,
    chain: Vec<ChainEntry>,
}

/// Equal line pairs, choosing the earliest old lines when either answer fits.
fn line_matches<T: Eq + std::hash::Hash>(old: &[T], new: &[T]) -> Vec<(usize, usize)> {
    let mut pairs: Vec<(usize, usize)> = linediff::matches(new, old)
        .into_iter()
        .map(|(new_at, old_at)| (old_at, new_at))
        .collect();
    pairs.sort_unstable();
    pairs
}

fn key(line: &str, ignore: Option<char>) -> Cow<'_, str> {
    match ignore {
        Some('w') => line.split_whitespace().collect::<String>().into(),
        // Leading blanks count as one, those at the end as none.
        Some('b') => {
            let lead = if line.starts_with([' ', '\t']) { " " } else { "" };
            format!("{lead}{}", line.split_whitespace().collect::<Vec<_>>().join(" ")).into()
        }
        Some(_) => line.trim_end_matches(['\r', '\n']).into(),
        None => line.into(),
    }
}

/// Puts the next text into `lines`. New lines go after the ones they replace and
/// before those that went earlier.
fn advance_inner(lines: Vec<Line>, text: &str, number: u32, rev: u32, ignore: Option<char>) -> Vec<Line> {
    let new: Vec<&str> = text.split_inclusive('\n').collect();
    let pairs = {
        let old: Vec<_> = lines.iter().filter(|line| !line.gone).map(|line| key(&line.text, ignore)).collect();
        let new: Vec<_> = new.iter().map(|line| key(line, ignore)).collect();
        line_matches(&old, &new)
    };
    let mut pairs = pairs.into_iter().peekable();
    let fresh = |text: &&str| Line {
        text: text.to_string(),
        first: number,
        last: number,
        gone: false,
        first_rev: rev,
        last_rev: rev,
        chain: Vec::new(),
    };
    let mut out: Vec<Line> = Vec::with_capacity(lines.len() + new.len());
    // Where the next new line goes, how many new and how many living old ones
    // are done.
    let (mut at, mut done, mut living) = (0, 0, 0);
    for mut line in lines {
        if line.gone {
            out.push(line);
            continue;
        }
        match pairs.next_if(|(old, _)| *old == living) {
            Some((_, same)) => {
                out.splice(at..at, new[done..same].iter().map(fresh));
                done = same + 1;
                line.last = number;
                line.last_rev = rev;
            }
            None => line.gone = true,
        }
        living += 1;
        out.push(line);
        at = out.len();
    }
    out.splice(at..at, new[done..].iter().map(fresh));
    out
}

#[cfg(test)]
fn advance(lines: Vec<Line>, text: &str, number: u32, ignore: Option<char>) -> Vec<Line> {
    advance_inner(lines, text, number, number, ignore)
}

/// Recursively maps integrated lines back to where their text came from.
struct Annotator<'a> {
    state: &'a Arc<RwLock<State>>,
    root: &'a str,
    user: &'a str,
    ignore: Option<char>,
    cache: HashMap<(String, u32), Option<Vec<SourceLine>>>,
    active: HashSet<(String, u32)>,
}

impl Annotator<'_> {
    fn credits_for(&self, depot: &str, rev: u32) -> Vec<(String, u32)> {
        let st = self.state.read_ok();
        let mut out = Vec::new();
        let mut has_moved = false;
        if let Some(list) = st.credits.get(depot) {
            for credit in list {
                if credit.into || credit.end != rev {
                    continue;
                }
                if matches!(credit.how.as_str(), "ignored" | "delete" | "undid") {
                    continue;
                }
                if !has_read_access(&st, self.user, &credit.file) {
                    continue;
                }
                if credit.how == "moved" {
                    has_moved = true;
                }
                out.push((credit.file.clone(), credit.file_end));
            }
        }
        if !has_moved {
            if let Some(credit) = integrate::move_from_credit(&st, depot, rev) {
                if !credit.into && credit.how == "moved" && has_read_access(&st, self.user, &credit.file) {
                    out.push((credit.file, credit.file_end));
                }
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
        out.dedup();
        out
    }

    fn apply_integrations(&mut self, depot: &str, rev: u32, lines: &mut [Line]) {
        let sources = self.credits_for(depot, rev);
        if sources.is_empty() {
            return;
        }
        let ignore = self.ignore;
        let living: Vec<usize> = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| !line.gone)
            .map(|(at, _)| at)
            .collect();
        if living.is_empty() {
            return;
        }
        let target_keys: Vec<String> = living.iter().map(|&at| key(&lines[at].text, ignore).into_owned()).collect();
        for (source, end) in sources {
            let Some(found) = self.source_lines(&source, end) else { continue };
            let source_keys: Vec<String> = found.iter().map(|line| key(&line.text, ignore).into_owned()).collect();
            for (target, source_at) in line_matches(&target_keys, &source_keys) {
                let line = &mut lines[living[target]];
                line.first = found[source_at].change;
                line.chain = found[source_at].chain.clone();
            }
        }
    }

    fn source_lines(&mut self, depot: &str, limit: u32) -> Option<Vec<SourceLine>> {
        let key = (depot.to_string(), limit);
        if let Some(found) = self.cache.get(&key) {
            return found.clone();
        }
        if self.active.contains(&key) || self.active.len() >= 32 {
            return None;
        }
        self.active.insert(key.clone());
        let found = self.build_source(depot, limit);
        self.active.remove(&key);
        self.cache.insert(key, found.clone());
        found
    }

    fn build_source(&mut self, depot: &str, limit: u32) -> Option<Vec<SourceLine>> {
        hydrate_histories(self.state, self.root, &[depot.to_string()]);
        let revisions: Vec<(u32, u32)> = {
            let st = self.state.read_ok();
            let file = st.files.get(depot)?;
            let mut rows: Vec<(u32, u32)> = file
                .revisions
                .iter()
                .filter(|known| known.rev <= limit && !deletes_file(&known.action))
                .map(|known| (known.rev, known.change))
                .collect();
            if rows.is_empty()
                && file.head_rev > 0
                && file.head_rev <= limit
                && !deletes_file(&file.head_action)
            {
                rows.push((file.head_rev, file.head_change));
            }
            rows.sort_unstable();
            rows.dedup();
            rows
        };
        if revisions.is_empty() {
            return Some(Vec::new());
        }
        let mut lines = Vec::new();
        for (rev, change) in revisions {
            let step = Step { depot: depot.to_string(), rev, change };
            let body = text(self.state, self.root, &step).ok()?;
            lines = advance_inner(lines, &body, change, rev, self.ignore);
            self.apply_integrations(depot, rev, &mut lines);
        }
        let mut out = Vec::new();
        for line in lines.into_iter().filter(|line| !line.gone) {
            let mut chain = Vec::with_capacity(line.chain.len() + 1);
            chain.push(ChainEntry { depot: depot.to_string(), lower: line.first_rev, upper: line.last_rev });
            chain.extend(line.chain);
            out.push(SourceLine { text: line.text, change: line.first, chain });
        }
        Some(out)
    }
}

/// The file and revision that `step` was branched or moved from.
fn source(st: &State, user: &str, step: &Step) -> Option<(String, u32)> {
    let credits = st.credits.get(&step.depot).into_iter().flatten();
    let from = credits
        .filter(|credit| {
            !credit.into
                && credit.end == step.rev
                && matches!(credit.how.as_str(), "branch" | "moved")
                && has_read_access(st, user, &credit.file)
        })
        .next();
    if let Some(from) = from {
        return Some((from.file.clone(), from.file_end));
    }
    let from = integrate::move_from_credit(st, &step.depot, step.rev)
        .filter(|credit| !credit.into && credit.how == "moved")?;
    has_read_access(st, user, &from.file).then(|| (from.file, from.file_end))
}

/// Puts the history of the file that these revisions came from before them.
fn follow(state: &Arc<RwLock<State>>, root: &str, user: &str, mut steps: Vec<Step>) -> Vec<Step> {
    let mut newer = Vec::new();
    loop {
        let st = state.read_ok();
        let found = steps.iter().enumerate().rev().find_map(|(at, step)| Some((at, source(&st, user, step)?)));
        let Some((at, (depot, end))) = found else { break };
        drop(st);
        newer.splice(0..0, steps.drain(at..));
        hydrate_histories(state, root, std::slice::from_ref(&depot));
        let st = state.read_ok();
        let Some(file) = st.files.get(&depot) else { break };
        // Only what is older, so that this always comes to an end.
        let before = newer[0].change;
        let revs = integrate::revisions(file).into_iter();
        let revs = revs.filter(|(rev, action, change)| *rev <= end && *change < before && !deletes_file(action));
        steps = revs.map(|(rev, _, change)| Step { depot: depot.clone(), rev, change }).collect();
    }
    steps.append(&mut newer);
    steps
}

fn revision_kind<'a>(file: &'a FileRecord, revision: &'a Revision) -> &'a str {
    if revision.file_type.is_empty() {
        file.head_type.as_str()
    } else {
        revision.file_type.as_str()
    }
}

fn kind_at(file: &FileRecord, rev: u32) -> String {
    let found = file.revisions.iter().find(|known| known.rev == rev);
    found.map_or_else(
        || file.head_type.clone(),
        |revision| {
            if revision.file_type.is_empty() {
                file.head_type.clone()
            } else {
                revision.file_type.clone()
            }
        },
    )
}

/// The text of one revision, or why there is none.
fn text(state: &Arc<RwLock<State>>, root: &str, step: &Step) -> Result<String, String> {
    let (revision, kind) = {
        let st = state.read_ok();
        let file = st.files.get(&step.depot);
        let stored = |file: &FileRecord| file.revisions.iter().find(|known| known.rev == step.rev).cloned();
        let found = file.map(|file| {
            let revision = stored(file).unwrap_or_else(|| file.head_revision());
            let kind = revision_kind(file, &revision).to_string();
            (revision, kind)
        });
        found.ok_or("its history is gone")?
    };
    if revision.content_size > max_text_materialize() {
        return Err("it is too large".into());
    }
    let mut bytes = Vec::new();
    let read = grep::open(root, &revision, &kind).and_then(|mut body| body.read_to_end(&mut bytes));
    read.map_err(|error| {
        eprintln!("forcecraft: cannot read {}#{}: {error}", step.depot, step.rev);
        "its content cannot be read".to_string()
    })?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The lines of one file as they are sent.
fn file(
    state: &Arc<RwLock<State>>,
    root: &str,
    user: &str,
    depot: &str,
    asked: &Asked,
    steps: Vec<Step>,
) -> Result<(Vec<Line>, HashMap<u32, (String, String, i64)>), String> {
    let steps = if asked.follow { follow(state, root, user, steps) } else { steps };
    let by_change = asked.changes || asked.follow || asked.follow_all;
    let mut lines = Vec::new();
    let mut authors: HashMap<u32, (String, String, i64)> = HashMap::new();
    let mut annotator = Annotator {
        state,
        root,
        user,
        ignore: asked.ignore,
        cache: HashMap::new(),
        active: HashSet::new(),
    };
    for step in &steps {
        let number = if by_change { step.change } else { step.rev };
        if asked.users {
            let st = state.read_ok();
            let author = st.changes.get(&step.change).map(|c| (c.user.clone(), c.client.clone(), c.time));
            authors.insert(number, author.unwrap_or_default());
        }
        let body = text(state, root, step)?;
        lines = advance_inner(lines, &body, number, step.rev, asked.ignore);
        if asked.follow_all {
            annotator.apply_integrations(depot, step.rev, &mut lines);
        }
    }
    if asked.users && asked.follow_all {
        let st = state.read_ok();
        for line in &lines {
            authors.entry(line.first).or_insert_with(|| {
                st.changes
                    .get(&line.first)
                    .map(|c| (c.user.clone(), c.client.clone(), c.time))
                    .unwrap_or_default()
            });
        }
    }
    lines.retain(|line| asked.all || !line.gone);
    Ok((lines, authors))
}

fn label_padding(label: &str, tab: i64) -> usize {
    let modulus = tab.abs();
    if modulus == 0 {
        return 0;
    }
    (tab - 2 - label.len() as i64).rem_euclid(modulus) as usize
}

fn user_padding(user: &str, date: &str, tab: i64) -> usize {
    let modulus = tab.abs();
    if modulus == 0 {
        return 1;
    }
    let width = (user.len() + 1 + date.len()) as i64;
    (modulus - width.rem_euclid(modulus)) as usize
}

fn plain(
    asked: &Asked,
    lines: &[Line],
    authors: &HashMap<u32, (String, String, i64)>,
    zero_width: usize,
) -> String {
    let mut out = String::new();
    for line in lines {
        let number = |value: u32| match asked.tab {
            Some(_) if zero_width > 0 => format!("{value:0zero_width$}"),
            _ => value.to_string(),
        };
        let label = if asked.all {
            format!("{}-{}", number(line.first), number(line.last))
        } else {
            number(line.first)
        };
        if let Some(tab) = asked.tab {
            for _ in 0..label_padding(&label, tab) {
                out.push(' ');
            }
        }
        out.push_str(&label);
        out.push(':');
        let author = authors.get(&line.first).filter(|author| !author.0.is_empty());
        if let (true, Some((user, _, time)), Some(tab)) = (asked.users, author, asked.tab) {
            let date = fmt_date(*time);
            for _ in 0..user_padding(user, &date, tab) {
                out.push(' ');
            }
            out.push_str(&format!("{user} {date} "));
        } else {
            out.push(' ');
            if let (true, Some((user, _, time))) = (asked.users, author) {
                out.push_str(&format!("{user} {} ", fmt_date(*time)));
            }
        }
        out.push_str(&line.text);
    }
    out
}

/// One record a line for clients that ask for fields.
fn records(
    stream: &mut impl Write,
    depot: &str,
    follow_all: bool,
    lines: &[Line],
    authors: &HashMap<u32, (String, String, i64)>,
    charset: Charset,
) -> std::io::Result<()> {
    for line in lines {
        let mut m = Message::new();
        m.put("upper", line.last.to_string()).put("lower", line.first.to_string());
        if let Some((user, client, time)) = authors.get(&line.first) {
            m.put("user", user.as_str()).put("time", fmt_date_time(*time)).put("client", client.as_str());
        }
        let data = match charset.is_utf8() {
            true => line.text.clone().into_bytes(),
            false => match charset.encode_utf8(line.text.as_bytes()) {
                Ok(data) => data,
                Err(error) => {
                    let reason = error.to_string();
                    return send_message_line(stream, "822220069", "%message%", &[("message", &reason)]);
                }
            },
        };
        m.put("data", data);
        if follow_all {
            m.put("depotFile0", depot)
                .put("upper0", line.last_rev.to_string())
                .put("lower0", line.first_rev.to_string());
            for (at, entry) in line.chain.iter().enumerate() {
                let suffix = at + 1;
                m.put(format!("depotFile{suffix}"), entry.depot.as_str())
                    .put(format!("upper{suffix}"), entry.upper.to_string())
                    .put(format!("lower{suffix}"), entry.lower.to_string());
            }
        }
        m.put("func", "client-FstatInfo");
        send(stream, &m)?;
    }
    Ok(())
}

/// Answers `annotate`.
pub(super) fn answer(
    stream: &mut impl Write,
    state: &Arc<RwLock<State>>,
    root: &str,
    (client, user, cwd): (&str, &str, &str),
    charset: Charset,
    msg: &Message,
) -> std::io::Result<()> {
    let args: Vec<String> = msg.args().iter().map(|arg| String::from_utf8_lossy(arg).into_owned()).collect();
    let asked = match asked(&args) {
        Ok(asked) => asked,
        Err(((code, text, values), usage)) => {
            let mut m = Message::new();
            if !code.is_empty() {
                m.put("code0", code).put("fmt0", text);
            }
            if usage {
                m.put("code1", USAGE.0).put("fmt1", USAGE.1);
            }
            for (name, value) in values {
                m.put(name, value);
            }
            m.put("func", "client-Message");
            send(stream, &m)?;
            return send_release(stream);
        }
    };
    ensure_snapshot_files(state, root);
    let by_change = asked.changes || asked.follow || asked.follow_all;
    for typed in &asked.files {
        let parsed = Pick::parse(&state.read_ok(), client, cwd, typed);
        let pick = match parsed {
            Ok(pick) => pick,
            Err(refusal) => {
                refuse(stream, &refusal)?;
                continue;
            }
        };
        pick.load(state, root, true);
        let mut chosen = Vec::new();
        let refusal = {
            let st = state.read_ok();
            let (mut known, mut found) = (false, false);
            for (depot, file) in pick.files(&st) {
                if !has_read_access(&st, user, depot) {
                    continue;
                }
                known = true;
                let mut revs = pick.revisions(&st, depot, file, true);
                let Some((rev, action, change)) = revs.first().copied() else { continue };
                found = true;
                if deletes_file(action) && !asked.all {
                    continue;
                }
                let values = [
                    ("depotFile", depot.clone()),
                    ("depotRev", format!("#{rev}")),
                    ("action", action.to_string()),
                    ("change", format!("change {change}")),
                    ("type", kind_at(file, rev)),
                    ("+time", file.revisions.iter().find(|known| known.rev == rev).map_or(0, |known| known.time).to_string()),
                ];
                revs.retain(|(_, action, _)| !deletes_file(action));
                let step = |(rev, _, change)| Step { depot: depot.clone(), rev, change };
                chosen.push((depot.clone(), values, revs.into_iter().rev().map(step).collect::<Vec<_>>()));
            }
            (!found).then(|| pick.nothing_every(&st, client, known, true))
        };
        if let Some(refusal) = refusal {
            refuse(stream, &refusal)?;
        }
        for (depot, values, steps) in chosen {
            let raw = ["binary", "apple", "resource"].iter().any(|raw| values[4].1.starts_with(raw));
            if !asked.quiet || tagged::on() {
                let values = values.each_ref().map(|(name, value)| (*name, value.as_str()));
                let text = "%depotFile%%depotRev% - %action% %change% (%type%)";
                send_message_line(stream, "352327915", text, &values)?;
            }
            if raw && !asked.binary {
                send_message_line(stream, "268442731", "(... files differ ...)", &[])?;
                continue;
            }
            let found = file(state, root, user, &depot, &asked, steps);
            if let (true, Ok((lines, authors))) = (tagged::on(), &found) {
                records(stream, &depot, asked.follow_all, lines, authors, charset)?;
                continue;
            }
            let displayed = if by_change {
                values[3].1.strip_prefix("change ").unwrap_or("")
            } else {
                values[1].1.strip_prefix('#').unwrap_or("")
            };
            let zero_width = displayed.len();
            let text = found.map(|(lines, authors)| plain(&asked, &lines, &authors, zero_width));
            let encoded = text.and_then(|text| match charset.is_utf8() {
                true => Ok((text, Vec::new())),
                false => charset.encode_utf8(text.as_bytes()).map(|bytes| (text, bytes)).map_err(|e| e.to_string()),
            });
            match encoded {
                Ok((text, _)) if text.is_empty() => {}
                Ok((text, _)) if charset.is_utf8() => send_output_text(stream, &text)?,
                Ok((_, bytes)) => send_output_text_bytes(stream, &bytes)?,
                Err(reason) => {
                    let named = [("path", values[0].1.as_str()), ("reason", reason.as_str())];
                    send_message_line(stream, "822220069", "%path% cannot be annotated: %reason%.", &named)?;
                }
            }
        }
    }
    send_release(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(texts: &[&str], ignore: Option<char>) -> String {
        let numbered = texts.iter().zip(1..);
        let lines = numbered.fold(Vec::new(), |lines, (text, number)| advance(lines, text, number, ignore));
        let lines = lines.iter().map(|line| format!("{}-{} {:?}", line.first, line.last, line.text));
        lines.collect::<Vec<_>>().join(", ").replace('"', "").replace("\\n", "")
    }

    #[test]
    fn lines_keep_the_number_they_came_with() {
        let texts = ["1\n2\n3\n4\n", "1\n4\n", "1\nn\n4\n", "1\nm\n4\n", "1\n4\n", "1\nr\ns\n4\n", "0\n1\nr\n4\n9\n"];
        let want = "7-7 0, 1-7 1, 6-7 r, 6-6 s, 3-3 n, 4-4 m, 1-1 2, 1-1 3, 1-7 4, 7-7 9";
        assert_eq!(shown(&texts, None), want);
        // The end of the last line is part of it.
        assert_eq!(shown(&["x", "x\ny"], None), "1-1 x, 2-2 x, 2-2 y");
        let blanks = ["a  b\nc d\nx\n", "a b\ncd\nx \n"];
        assert_eq!(shown(&blanks, Some('w')), "1-2 a  b, 1-2 c d, 1-2 x");
        assert_eq!(shown(&blanks, Some('b')), "1-2 a  b, 1-1 c d, 2-2 cd, 1-2 x");
    }

    #[test]
    fn lines_are_followed_through_moves_the_user_may_read() {
        let mut st = default_state();
        for (depot, revs) in [
            ("//depot/old", vec![(1, 1, "add", "a\nb\n"), (2, 2, "edit", "a\nB\n"), (3, 3, "move/delete", "")]),
            ("//depot/new", vec![(1, 3, "move/add", "a\nB\n"), (2, 4, "edit", "a\nB\nc\n")]),
        ] {
            let revision = |(rev, change, action, text): (u32, u32, &str, &str)| Revision {
                rev,
                change,
                action: action.into(),
                content: text.into(),
                ..Default::default()
            };
            let revisions: Vec<Revision> = revs.into_iter().map(revision).collect();
            let last = revisions.last().unwrap().clone();
            let record = FileRecord {
                head_rev: last.rev,
                head_action: last.action,
                head_change: last.change,
                head_type: "text".into(),
                revisions,
                ..Default::default()
            };
            st.files.insert(depot.into(), record);
        }
        integrate::record_move(&mut st, "//depot/old", "//depot/new", 1, 3);
        let state = Arc::new(RwLock::new(st));
        let said = |args: &str| {
            let mut msg = Message::new();
            args.split_whitespace().for_each(|arg| drop(msg.put("", arg)));
            let mut out = Vec::new();
            answer(&mut out, &state, "/nonexistent", ("ws", "ann", "/ws"), Charset::Utf8, &msg).unwrap();
            let mut rest = &out[..];
            let mut said = String::new();
            while let Some(message) = decode(&mut rest).unwrap() {
                let text = message.get_str("data").or(message.get_str("code0")).unwrap_or_default();
                said.push_str(&text.replace('\n', ","));
            }
            said
        };
        for (args, want) in [
            ("-q //depot/new", "1: a,1: B,2: c,"),
            ("-qc //depot/new", "3: a,3: B,4: c,"),
            ("-q -i //depot/new", "1: a,2: B,4: c,"),
            ("-qi //depot/new#2,2", "4: a,4: B,4: c,"),
            ("-qia //depot/new#1", "1-3: a,1-1: b,2-3: B,"),
            ("-q //depot/old", ""),
            ("-q //depot/old#1", "1: a,1: b,"),
            ("-qa //depot/old", "1-2: a,1-1: b,2-2: B,"),
            ("//depot/new#1", "3523279151: a,1: B,"),
            ("//depot/none", "822220069"),
            ("-x //depot/new", "822150148"),
            ("", "805372935"),
        ] {
            assert_eq!(said(args), want, "{args}");
        }
    }

    #[test]
    fn branches_and_move_chains_attribute_lines_and_legacy_moves_too() {
        for legacy in [false, true] {
            let mut st = default_state();
            for (depot, revs) in [
                (
                    "//depot/old",
                    vec![
                        (1, 1, "add", "one\ntwo\n"),
                        (2, 2, "edit", "one\nTWO\n"),
                        (3, 3, "move/delete", ""),
                    ],
                ),
                (
                    "//depot/new",
                    vec![
                        (1, 3, "move/add", "one\nTWO\n"),
                        (2, 4, "edit", "one\nTWO\nthree\n"),
                    ],
                ),
                ("//depot/br", vec![(1, 5, "branch", "one\nTWO\nthree\n")]),
            ] {
                let revisions: Vec<Revision> = revs
                    .into_iter()
                    .map(|(rev, change, action, text)| {
                        let content = text.as_bytes().to_vec();
                        let digest = md5_hex(&content);
                        Revision {
                            rev,
                            change,
                            action: action.into(),
                            content: content.clone(),
                            content_size: content.len() as u64,
                            content_digest: digest,
                            ..Default::default()
                        }
                    })
                    .collect();
                let last = revisions.last().unwrap().clone();
                st.files.insert(
                    depot.into(),
                    FileRecord {
                        head_rev: last.rev,
                        head_action: last.action,
                        head_change: last.change,
                        head_type: "text".into(),
                        content: last.content,
                        content_digest: last.content_digest,
                        revisions,
                        ..Default::default()
                    },
                );
            }
            if !legacy {
                integrate::record_move(&mut st, "//depot/old", "//depot/new", 1, 3);
            }
            integrate::record(
                &mut st,
                "//depot/br",
                1,
                integrate::Credit {
                    how: "branch".into(),
                    file: "//depot/new".into(),
                    file_start: 2,
                    file_end: 2,
                    ..Default::default()
                },
            );
            let state = Arc::new(RwLock::new(st));
            let said = |args: &str| {
                let mut msg = Message::new();
                args.split_whitespace().for_each(|arg| {
                    msg.put("", arg);
                });
                let mut out = Vec::new();
                answer(&mut out, &state, "/nonexistent", ("ws", "ann", "/ws"), Charset::Utf8, &msg).unwrap();
                let mut rest = &out[..];
                let mut said = String::new();
                while let Some(message) = decode(&mut rest).unwrap() {
                    let text = message.get_str("data").or(message.get_str("code0")).unwrap_or_default();
                    said.push_str(&text.replace('\n', ","));
                }
                said
            };
            for (args, want) in [
                ("-qi //depot/new", "1: one,2: TWO,4: three,"),
                ("-qi //depot/new#1", "1: one,2: TWO,"),
                ("-qi //depot/br", "1: one,2: TWO,4: three,"),
            ] {
                assert_eq!(said(args), want, "legacy={legacy} {args}");
            }
        }
    }

    #[test]
    fn an_unreadable_first_credit_does_not_hide_a_readable_later_one() {
        let mut st = default_state();
        st.protects =
            "read user ann * //...\nlist user ann * //...\nread user ann * -//depot/secret\n".into();
        for (depot, revs) in [
            ("//depot/secret", vec![(1, 1, "add", "from secret\n")]),
            ("//depot/readable", vec![(1, 2, "branch", "from readable\n")]),
            ("//depot/br", vec![(1, 3, "branch", "from readable\n")]),
        ] {
            let revisions: Vec<Revision> = revs
                .into_iter()
                .map(|(rev, change, action, text)| {
                    let content = text.as_bytes().to_vec();
                    let digest = md5_hex(&content);
                    Revision {
                        rev,
                        change,
                        action: action.into(),
                        content: content.clone(),
                        content_size: content.len() as u64,
                        content_digest: digest,
                        ..Default::default()
                    }
                })
                .collect();
            let last = revisions.last().unwrap().clone();
            st.files.insert(
                depot.into(),
                FileRecord {
                    head_rev: last.rev,
                    head_action: last.action,
                    head_change: last.change,
                    head_type: "text".into(),
                    content: last.content,
                    content_digest: last.content_digest,
                    revisions,
                    ..Default::default()
                },
            );
        }
        st.credits.entry("//depot/br".into()).or_default().extend([
            integrate::Credit {
                how: "branch".into(),
                into: false,
                start: 1,
                end: 1,
                file: "//depot/secret".into(),
                file_start: 1,
                file_end: 1,
            },
            integrate::Credit {
                how: "branch".into(),
                into: false,
                start: 1,
                end: 1,
                file: "//depot/readable".into(),
                file_start: 1,
                file_end: 1,
            },
        ]);
        let state = Arc::new(RwLock::new(st));
        let mut msg = Message::new();
        msg.put("", "-qi").put("", "//depot/br");
        let mut out = Vec::new();
        answer(&mut out, &state, "/nonexistent", ("ws", "ann", "/ws"), Charset::Utf8, &msg).unwrap();
        let mut rest = &out[..];
        let mut said = String::new();
        while let Some(message) = decode(&mut rest).unwrap() {
            let text = message.get_str("data").or(message.get_str("code0")).unwrap_or_default();
            said.push_str(&text.replace('\n', ","));
        }
        assert_eq!(said, "2: from readable,");
    }

    fn test_file(kind: &str, revs: &[(u32, u32, &str, &str, &str)]) -> FileRecord {
        let revisions: Vec<Revision> = revs
            .iter()
            .map(|(rev, change, action, file_type, text)| {
                let content = text.as_bytes().to_vec();
                let digest = md5_hex(&content);
                Revision {
                    rev: *rev,
                    change: *change,
                    action: (*action).to_string(),
                    time: 1_700_000_000 + *rev as i64,
                    content: content.clone(),
                    content_id: String::new(),
                    content_size: content.len() as u64,
                    content_digest: digest,
                    file_type: (*file_type).to_string(),
                }
            })
            .collect();
        let last = revisions.last().unwrap().clone();
        FileRecord {
            head_rev: last.rev,
            head_action: last.action,
            head_change: last.change,
            head_time: last.time,
            head_type: kind.to_string(),
            content: last.content,
            content_size: last.content_size,
            content_digest: last.content_digest,
            revisions,
            ..Default::default()
        }
    }

    fn run_frames(state: &Arc<RwLock<State>>, args: &[&str]) -> Vec<Message> {
        let mut msg = Message::new();
        for arg in args {
            msg.put("", *arg);
        }
        let mut out = Vec::new();
        answer(&mut out, state, "/nonexistent", ("ws", "ann", "/ws"), Charset::Utf8, &msg).unwrap();
        let mut rest = &out[..];
        let mut frames = Vec::new();
        while let Some(message) = decode(&mut rest).unwrap() {
            frames.push(message);
        }
        frames
    }

    fn plain_data(frames: &[Message]) -> String {
        frames.iter().filter_map(|frame| frame.get_str("data")).collect()
    }

    fn header_type(frames: &[Message]) -> Option<String> {
        let frame = frames.iter().find(|frame| frame.get_str("code0") == Some("352327915"))?;
        frame.get_str("type").map(str::to_string)
    }

    #[test]
    fn repeated_equal_lines_take_the_earlier_old_lines() {
        assert_eq!(
            shown(&["x\ny\nx\ny\n", "y\nx\ny\nx\n"], None),
            "2-2 y, 1-2 x, 1-2 y, 1-2 x, 1-1 y"
        );
        assert_eq!(
            shown(&["a\na\na\n", "a\n", "a\na\n"], None),
            "1-3 a, 3-3 a, 1-1 a, 1-1 a"
        );
    }

    #[test]
    fn follow_all_attributes_branch_and_merge_lines_and_emits_chains() {
        let mut st = default_state();
        st.files.insert(
            "//depot/base.txt".into(),
            test_file(
                "text",
                &[
                    (1, 1, "add", "text", "a\nb\nc\n"),
                    (2, 3, "edit", "text", "a\nB\nc\n"),
                ],
            ),
        );
        st.files.insert(
            "//depot/br.txt".into(),
            test_file(
                "text",
                &[
                    (1, 2, "branch", "text", "a\nb\nc\n"),
                    (2, 4, "integrate", "text", "a\nB\nc\n"),
                ],
            ),
        );
        integrate::record(
            &mut st,
            "//depot/br.txt",
            1,
            integrate::Credit {
                how: "branch".into(),
                file: "//depot/base.txt".into(),
                file_start: 1,
                file_end: 1,
                ..Default::default()
            },
        );
        integrate::record(
            &mut st,
            "//depot/br.txt",
            2,
            integrate::Credit {
                how: "copy".into(),
                file: "//depot/base.txt".into(),
                file_start: 2,
                file_end: 2,
                ..Default::default()
            },
        );
        let state = Arc::new(RwLock::new(st));
        assert_eq!(
            plain_data(&run_frames(&state, &["-q", "-I", "//depot/br.txt"])),
            "1: a\n3: B\n1: c\n"
        );
        assert_eq!(
            plain_data(&run_frames(&state, &["-q", "-I", "-a", "//depot/br.txt"])),
            "1-4: a\n1-2: b\n3-4: B\n1-4: c\n"
        );
        assert_eq!(
            plain_data(&run_frames(&state, &["-q", "-i", "//depot/br.txt"])),
            "1: a\n4: B\n1: c\n"
        );
        // Aligned change numbers get the width of the selected change number.
        assert_eq!(
            plain_data(&run_frames(&state, &["-q", "-I", "-T", "//depot/br.txt"])),
            "     1: a\n     3: B\n     1: c\n"
        );
        tagged::start();
        let mut ask = Message::new();
        ask.put("tag", "").put("func", "user-annotate");
        tagged::heard(&ask);
        let frames = run_frames(&state, &["-I", "//depot/br.txt"]);
        let line = frames
            .iter()
            .find(|frame| frame.get_str("data") == Some("a\n"))
            .expect("line record");
        assert_eq!(line.get_str("upper"), Some("4"));
        assert_eq!(line.get_str("lower"), Some("1"));
        assert_eq!(line.get_str("depotFile0"), Some("//depot/br.txt"));
        assert_eq!(line.get_str("upper0"), Some("2"));
        assert_eq!(line.get_str("lower0"), Some("1"));
        assert_eq!(line.get_str("depotFile1"), Some("//depot/base.txt"));
        assert_eq!(line.get_str("upper1"), Some("2"));
        assert_eq!(line.get_str("lower1"), Some("1"));
        tagged::start();
        // -I cannot be combined with -i; the usage line is the refusal.
        let frames = run_frames(&state, &["-Ii", "//depot/br.txt"]);
        let usage = frames
            .iter()
            .find(|frame| frame.get_str("code0") == Some(USAGE.0))
            .expect("usage refusal");
        assert_eq!(usage.get_str("fmt0"), Some(USAGE.1));
    }

    #[test]
    fn revision_type_follows_each_selected_revision() {
        let mut st = default_state();
        st.files.insert(
            "//depot/t.txt".into(),
            test_file(
                "binary",
                &[
                    (1, 1, "add", "text", "one\ntwo\n"),
                    (2, 2, "edit", "binary", "one\0two\nthree\n"),
                ],
            ),
        );
        let state = Arc::new(RwLock::new(st));
        let frames = run_frames(&state, &["//depot/t.txt#1"]);
        assert_eq!(header_type(&frames).as_deref(), Some("text"));
        assert_eq!(plain_data(&frames), "1: one\n1: two\n");
        let frames = run_frames(&state, &["//depot/t.txt#2"]);
        assert_eq!(header_type(&frames).as_deref(), Some("binary"));
        assert!(frames.iter().any(|frame| {
            frame.get_str("code0") == Some("268442731")
                && frame.get_str("fmt0") == Some("(... files differ ...)")
        }));
        let frames = run_frames(&state, &["-t", "-q", "//depot/t.txt#2"]);
        assert_eq!(plain_data(&frames), "2: one\0two\n2: three\n");
    }

    #[test]
    fn multiple_files_emit_each_header_and_lines() {
        let mut st = default_state();
        st.files.insert(
            "//depot/a.txt".into(),
            test_file("text", &[(1, 1, "add", "text", "a\n")]),
        );
        st.files.insert(
            "//depot/b.txt".into(),
            test_file("text", &[(1, 2, "add", "text", "b\n")]),
        );
        let state = Arc::new(RwLock::new(st));
        assert_eq!(
            plain_data(&run_frames(&state, &["-q", "//depot/a.txt", "//depot/nope.txt", "//depot/b.txt"])),
            "1: a\n1: b\n"
        );
        let frames = run_frames(&state, &["//depot/a.txt", "//depot/b.txt"]);
        let headers: Vec<_> = frames
            .iter()
            .filter(|frame| frame.get_str("code0") == Some("352327915"))
            .filter_map(|frame| frame.get_str("depotFile"))
            .collect();
        assert_eq!(headers, ["//depot/a.txt", "//depot/b.txt"]);
    }

    #[test]
    fn tab_alignment_pads_labels_and_users_and_parses_options() {
        let line = |first: u32, text: &str| Line {
            text: text.to_string(),
            first,
            last: first,
            gone: false,
            first_rev: first,
            last_rev: first,
            chain: Vec::new(),
        };
        let asked = Asked { tab: Some(8), ..Default::default() };
        assert_eq!(plain(&asked, &[line(9, "x\n")], &HashMap::new(), 2), "    09: x\n");
        let asked = Asked { tab: Some(2), ..Default::default() };
        assert_eq!(plain(&asked, &[line(3, "x\n")], &HashMap::new(), 1), " 3: x\n");
        let time = 1_788_000_000;
        let date = fmt_date(time);
        let authors = HashMap::from([(1, ("bob".to_string(), "ws".to_string(), time))]);
        let asked = Asked { tab: Some(8), users: true, ..Default::default() };
        assert_eq!(
            plain(&asked, &[line(1, "x\n")], &authors, 1),
            format!("     1:  bob {date} x\n")
        );
        let parse = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
            super::asked(&args)
        };
        assert_eq!(parse(&["-T", "f"]).unwrap().tab, Some(8));
        assert_eq!(parse(&["--tab=2", "f"]).unwrap().tab, Some(2));
        assert_eq!(parse(&["-T", "--tab=2", "f"]).unwrap().tab, Some(8));
        assert_eq!(parse(&["--tab=2", "-T", "f"]).unwrap().tab, Some(2));
        assert_eq!(parse(&["--tab=81", "f"]).unwrap().tab, Some(8));
        assert_eq!(parse(&["--tab", "f"]).unwrap().tab, Some(8));
        assert!(parse(&["-Ii", "f"]).is_err());
    }
}
