//! One protocol session: command framing, prompts, file transfer, and spec
//! exchange. A session is opened per command, matching the server's model.

use crate::net::{self, Conn, ServerAddr, TicketStore, TrustStore};
use crate::protocol::{decode, encode, Message};
use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub struct Config {
    pub addr: ServerAddr,
    pub user: String,
    pub client: String,
    pub cwd: String,
    pub host: String,
    pub insecure: bool,
    pub password: Option<String>,
    pub input_spec: Option<String>,
    pub verbose: bool,
}

pub struct Outcome {
    pub spec: Option<String>,
    pub error: bool,
}

#[derive(Default)]
struct Download {
    path: String,
    perms: String,
    data: Vec<u8>,
}

pub struct Session<'a> {
    cfg: &'a Config,
    conn: Conn,
    ticket: Option<String>,
    spec: Option<String>,
    downloads: HashMap<String, Download>,
    error: bool,
    received: u64,
}

impl<'a> Session<'a> {
    pub fn open(cfg: &'a Config) -> Result<Self, String> {
        let pinned = if cfg.addr.tls {
            TrustStore::load().get(&cfg.addr.key())
        } else {
            None
        };
        let policy = net::TrustPolicy::Verify {
            pinned,
            insecure: cfg.insecure,
        };
        let mut link = net::connect(&cfg.addr, policy)?;
        net::greet(&mut link.conn, &cfg.addr, &cfg.user, &cfg.client, &cfg.cwd)?;

        let tickets = TicketStore::load();
        let ticket = tickets.get(&cfg.addr.key(), &cfg.user);
        Ok(Self {
            cfg,
            conn: link.conn,
            ticket,
            spec: None,
            downloads: HashMap::new(),
            error: false,
            received: 0,
        })
    }

    /// Run one command and drive the server's follow-up messages.
    pub fn run(mut self, func: &str, args: &[String]) -> Result<Outcome, String> {
        let mut cmd = Message::new();
        for arg in args {
            cmd.put("", arg.as_str());
        }
        cmd.put("version", "2026.1/FCC/LINUX26X86_64/1")
            .put("prog", "fcc")
            .put("client", self.cfg.client.as_str())
            .put("cwd", self.cfg.cwd.as_str())
            .put("host", self.cfg.host.as_str())
            .put("os", "UNIX")
            .put("locale", "C")
            .put("user", self.cfg.user.as_str())
            .put("charset", "1")
            .put("utf8bom", "1")
            .put("clientCase", "0")
            .put("func", func);

        self.send(&cmd)?;
        self.drive()?;

        Ok(Outcome {
            spec: self.spec,
            error: self.error,
        })
    }

    fn drive(&mut self) -> Result<(), String> {
        loop {
            let msg = match decode(&mut self.conn) {
                Ok(Some(m)) => m,
                Ok(None) => return Err("server closed the connection".to_string()),
                Err(e) => return Err(format!("read from server: {e}")),
            };
            if self.cfg.verbose {
                eprintln!("<- {}", msg.func().unwrap_or("(none)"));
            }
            let func = msg.func().unwrap_or("").to_string();
            match func.as_str() {
                "release" => {
                    self.send_simple("release2")?;
                    return Ok(());
                }
                "release2" => return Ok(()),
                "flush1" => self.answer_flush(&msg)?,
                "flush2" | "client-Stats" => {}
                "client-Message" => self.show_message(&msg),
                "client-OutputText" => {
                    if let Some(data) = msg.get(b"data") {
                        let mut out = io::stdout().lock();
                        let _ = out.write_all(data);
                        let _ = out.flush();
                    }
                }
                "client-OutputData" => {
                    if let Some(data) = msg.get(b"data") {
                        self.spec = Some(String::from_utf8_lossy(data).into_owned());
                    }
                }
                "client-FstatInfo" => self.show_fstat(&msg),
                "client-Prompt" => self.answer_prompt(&msg)?,
                "client-SetPassword" => self.take_ticket(&msg),
                "client-Crypto" => self.answer_crypto(&msg)?,
                "client-InputData" => self.send_input_data(&msg)?,
                "client-OpenFile" => self.open_download(&msg),
                "client-WriteFile" => self.write_download(&msg),
                "client-CloseFile" => self.close_download(&msg)?,
                "client-DeleteFile" => self.delete_local(&msg),
                "client-ChmodFile" => self.chmod_local(&msg),
                "client-CheckFile" => self.answer_check_file(&msg)?,
                "client-SendFile" => self.send_file(&msg)?,
                "client-Ack" => self.answer_ack(&msg)?,
                "client-OpenDiff" => self.open_diff(&msg),
                "client-WriteDiff" => self.write_diff(&msg),
                "client-CloseDiff" => self.close_diff(&msg),
                "client-ReconcileAdd" | "client-ReconcileEdit" | "client-ReconcileFlush" => {
                    // Not yet implemented: tell the server there is nothing to report.
                    self.send_simple("release2")?;
                    self.error = true;
                    eprintln!("fcc: reconcile/status is not implemented yet");
                    return Ok(());
                }
                other if other.starts_with("dm-") => {
                    // Follow-ups we do not need to answer.
                    if self.cfg.verbose {
                        eprintln!("fcc: ignoring {other}");
                    }
                }
                other => {
                    if self.cfg.verbose {
                        eprintln!("fcc: unhandled server message '{other}'");
                    }
                }
            }
        }
    }

    fn send(&mut self, msg: &Message) -> Result<(), String> {
        if self.cfg.verbose {
            eprintln!("-> {}", msg.func().unwrap_or("(none)"));
        }
        self.conn
            .write_all(&encode(msg))
            .map_err(|e| format!("send to server: {e}"))?;
        self.conn.flush().ok();
        Ok(())
    }

    fn send_simple(&mut self, func: &str) -> Result<(), String> {
        let mut m = Message::new();
        m.put("func", func);
        self.send(&m)
    }

    /// Acknowledge a server flush. Submit uses the final fseq to release.
    fn answer_flush(&mut self, msg: &Message) -> Result<(), String> {
        let mut m = Message::new();
        m.put("himark", msg.get_str("himark").unwrap_or("0"))
            .put("fseq", msg.get_str("fseq").unwrap_or("0"))
            .put("func", "flush2");
        self.send(&m)
    }

    fn show_message(&mut self, msg: &Message) {
        let code = msg.get_str("code0").unwrap_or("");
        let fmt = msg.get_str("fmt0").unwrap_or("");
        if fmt.is_empty() {
            return;
        }
        if code.starts_with('8') {
            self.error = true;
        }
        println!("{}", render(fmt, msg));
    }

    fn show_fstat(&self, msg: &Message) {
        for (key, value) in &msg.fields {
            if key.is_empty() || key == b"func" {
                continue;
            }
            let key = String::from_utf8_lossy(key);
            let value = String::from_utf8_lossy(value);
            if value.is_empty() {
                println!("... {key} ");
            } else {
                println!("... {key} {value}");
            }
        }
    }

    fn answer_prompt(&mut self, msg: &Message) -> Result<(), String> {
        let confirm = msg.get_str("confirm").unwrap_or("dm-Login").to_string();
        let prompt = msg.get_str("fmt0").unwrap_or("Password: ").to_string();
        let password = match &self.cfg.password {
            Some(p) => p.clone(),
            None => rpassword::prompt_password(prompt).map_err(|e| format!("read password: {e}"))?,
        };
        let mut reply = Message::new();
        reply
            .put("data", password.as_str())
            .put("user", self.cfg.user.as_str())
            .put("client", self.cfg.client.as_str())
            .put("cwd", self.cfg.cwd.as_str())
            .put("os", "UNIX")
            .put("func", confirm.as_str());
        self.send(&reply)
    }

    fn take_ticket(&mut self, msg: &Message) {
        let data = msg.get_str("data").unwrap_or("").to_string();
        let action = msg.get_str("data2").unwrap_or("");
        if action == "logout" {
            let mut store = TicketStore::load();
            store.remove(&self.cfg.addr.key(), &self.cfg.user);
            self.ticket = None;
            return;
        }
        if !data.is_empty() {
            self.ticket = Some(data.clone());
            let mut store = TicketStore::load();
            store.set(&self.cfg.addr.key(), &self.cfg.user, &data);
        }
    }

    fn answer_crypto(&mut self, msg: &Message) -> Result<(), String> {
        let challenge = msg.get_str("token").unwrap_or("").to_string();
        let response = match &self.ticket {
            Some(ticket) => ticket_response(ticket, &challenge),
            None => {
                self.error = true;
                eprintln!(
                    "fcc: no ticket for {}; run `fcc login` (security level requires one)",
                    self.cfg.user
                );
                String::new()
            }
        };
        let mut reply = Message::new();
        reply
            .put("token", response.as_str())
            .put("daddr", self.cfg.addr.key().as_str())
            .put("user", self.cfg.user.as_str())
            .put("func", "crypto");
        self.send(&reply)
    }

    fn send_input_data(&mut self, msg: &Message) -> Result<(), String> {
        let Some(spec) = self.cfg.input_spec.clone() else {
            self.error = true;
            eprintln!("fcc: this command needs a spec on standard input (use -i)");
            let mut reply = Message::new();
            reply.put("func", "dm-AbortCommand");
            return self.send(&reply);
        };
        let confirm = msg.get_str("confirm").unwrap_or("client-InputData").to_string();
        let mut reply = Message::new();
        reply
            .put("data", spec.as_str())
            .put("func2", msg.get_str("func2").unwrap_or(""))
            .put("user", self.cfg.user.as_str())
            .put("client", self.cfg.client.as_str())
            .put("cwd", self.cfg.cwd.as_str())
            .put("os", "UNIX")
            .put("func", confirm.as_str());
        self.send(&reply)
    }

    fn open_download(&mut self, msg: &Message) {
        let handle = msg.get_str("handle").unwrap_or("dl").to_string();
        let path = msg.get_str("path").unwrap_or("").to_string();
        let perms = msg.get_str("perms").unwrap_or("ro").to_string();
        self.downloads.insert(
            handle,
            Download {
                path,
                perms,
                data: Vec::new(),
            },
        );
    }

    fn write_download(&mut self, msg: &Message) {
        let handle = msg.get_str("handle").unwrap_or("dl");
        if let (Some(dl), Some(data)) = (self.downloads.get_mut(handle), msg.get(b"data")) {
            dl.data.extend_from_slice(data);
        }
    }

    fn close_download(&mut self, msg: &Message) -> Result<(), String> {
        let handle = msg.get_str("handle").unwrap_or("dl").to_string();
        if let Some(dl) = self.downloads.remove(&handle) {
            if let Some(path) = safe_local(&dl.path) {
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        fs::create_dir_all(parent)
                            .map_err(|e| format!("create {}: {e}", parent.display()))?;
                    }
                }
                // The destination may still be read-only from a previous sync.
                if path.exists() {
                    set_perms(&path, "rw");
                }
                fs::write(&path, &dl.data)
                    .map_err(|e| format!("write {}: {e}", path.display()))?;
                set_perms(&path, &dl.perms);
                self.received += dl.data.len() as u64;
            } else {
                self.error = true;
                eprintln!("fcc: refusing unsafe server path '{}'", dl.path);
            }
        }
        Ok(())
    }

    fn delete_local(&mut self, msg: &Message) {
        if let Some(path) = msg.get_str("path").and_then(safe_local) {
            let _ = fs::remove_file(path);
        }
    }

    fn chmod_local(&mut self, msg: &Message) {
        if let (Some(path), Some(perms)) = (msg.get_str("path"), msg.get_str("perms")) {
            if let Some(path) = safe_local(path) {
                set_perms(&path, perms);
            }
        }
    }

    fn answer_check_file(&mut self, msg: &Message) -> Result<(), String> {
        let confirm = msg.get_str("confirm").unwrap_or("dm-OpenFile").to_string();
        let path = msg.get_str("path").unwrap_or("").to_string();
        let mut reply = Message::new();

        if confirm == "server-ReleaseFile" {
            let digest = msg.get_str("digest").unwrap_or("").to_string();
            let local = fs::read(&path).ok();
            let status = match local {
                Some(data) if md5_hex(&data) == digest => "same",
                Some(_) => "modified",
                None => "missing",
            };
            reply
                .put("path", path.as_str())
                .put("type", msg.get_str("type").unwrap_or("000"))
                .put("handle", msg.get_str("handle").unwrap_or("revert"))
                .put("digest", digest.as_str())
                .put("status", status)
                .put("func2", msg.get_str("func2").unwrap_or(""))
                .put("confirm", confirm.as_str())
                .put("func", confirm.as_str());
        } else {
            let meta = fs::metadata(&path);
            let status = if meta.is_ok() { "exists" } else { "missing" };
            let size = meta.map(|m| m.len()).unwrap_or(0);
            reply
                .put("path", path.as_str())
                .put("type", msg.get_str("type").unwrap_or("text"))
                .put("fileSize", size.to_string())
                .put("status", status)
                .put("func2", msg.get_str("func2").unwrap_or(""))
                .put("workRec", msg.get_str("workRec").unwrap_or(""))
                .put("sendFileSize", "")
                .put("ignore", "")
                .put("confirm", confirm.as_str())
                .put("func", confirm.as_str());
        }
        self.send(&reply)
    }

    fn send_file(&mut self, msg: &Message) -> Result<(), String> {
        let path = msg.get_str("path").unwrap_or("").to_string();
        let handle = msg.get_str("handle").unwrap_or("submit").to_string();
        let open = msg.get_str("open").unwrap_or("dm-LbrOpen").to_string();
        let write = msg.get_str("write").unwrap_or("lbr-WriteFile").to_string();
        let confirm = msg.get_str("confirm").unwrap_or("dm-SubmitFile").to_string();
        let data = match fs::read(&path) {
            Ok(data) => data,
            Err(e) => {
                self.error = true;
                eprintln!("fcc: cannot read {path}: {e}");
                let mut abort = Message::new();
                abort.put("func", "dm-AbortCommand");
                self.send(&abort)?;
                return Ok(());
            }
        };

        let mut opened = Message::new();
        opened
            .put("path", path.as_str())
            .put("handle", handle.as_str())
            .put("func2", msg.get_str("func2").unwrap_or(""))
            .put("type", msg.get_str("type").unwrap_or("000"))
            .put("perms", msg.get_str("perms").unwrap_or("ro"))
            .put("depotRec", msg.get_str("depotRec").unwrap_or(""))
            .put("workRec", msg.get_str("workRec").unwrap_or(""))
            .put("open", open.as_str())
            .put("write", write.as_str())
            .put("confirm", confirm.as_str())
            .put("decline", msg.get_str("decline").unwrap_or("lbr-ForsakeFile"))
            .put("func", open.as_str());
        self.send(&opened)?;

        let mut body = Message::new();
        body.put("data", data.as_slice())
            .put("handle", handle.as_str())
            .put("func", write.as_str());
        self.send(&body)?;

        let mut done = Message::new();
        done.put("data", b"".as_slice())
            .put("path", path.as_str())
            .put("fileSize", data.len().to_string())
            .put("digest", md5_hex(&data))
            .put("type", msg.get_str("type").unwrap_or("000"))
            .put("perms", msg.get_str("perms").unwrap_or("ro"))
            .put("handle", handle.as_str())
            .put("func2", msg.get_str("func2").unwrap_or(""))
            .put("depotRec", msg.get_str("depotRec").unwrap_or(""))
            .put("workRec", msg.get_str("workRec").unwrap_or(""))
            .put("open", open.as_str())
            .put("write", write.as_str())
            .put("confirm", confirm.as_str())
            .put("decline", msg.get_str("decline").unwrap_or("lbr-ForsakeFile"))
            .put("func", confirm.as_str());
        self.send(&done)
    }

    fn answer_ack(&mut self, msg: &Message) -> Result<(), String> {
        let confirm = msg.get_str("confirm").unwrap_or("").to_string();
        let func = match confirm.as_str() {
            "dm-CommitSubmit" => "dm-CommitSubmit",
            "dm-TookFile" => "dm-TookFile",
            "dm-ReleaseFile" => "dm-ReleaseFile",
            "dm-OpenFile" => "dm-OpenFile",
            other if other.starts_with("dm-") => other,
            _ => return Ok(()),
        };

        let mut reply = Message::new();
        for (key, value) in &msg.fields {
            if key == b"func" {
                continue;
            }
            reply.put(key.clone(), value.clone());
        }
        if func == "dm-CommitSubmit" {
            reply.put("os", "UNIX");
        }
        if func == "dm-TookFile" {
            reply.put("syncTime", crate::now_secs().to_string());
        }
        reply.put("func", func);
        self.send(&reply)
    }

    // Local `p4 diff`: the server ships its revision, and the client diffs it
    // against the workspace file. Stored under the "diff" handle.
    fn open_diff(&mut self, msg: &Message) {
        let handle = msg.get_str("handle").unwrap_or("diff").to_string();
        let path = msg.get_str("path").unwrap_or("").to_string();
        self.downloads.insert(
            handle,
            Download {
                path,
                perms: "ro".to_string(),
                data: Vec::new(),
            },
        );
    }

    fn write_diff(&mut self, msg: &Message) {
        let handle = msg.get_str("handle").unwrap_or("diff");
        if let (Some(dl), Some(data)) = (self.downloads.get_mut(handle), msg.get(b"data")) {
            dl.data.extend_from_slice(data);
        }
    }

    fn close_diff(&mut self, msg: &Message) {
        let handle = msg.get_str("handle").unwrap_or("diff").to_string();
        if let Some(dl) = self.downloads.remove(&handle) {
            let local = fs::read(&dl.path).unwrap_or_default();
            let server_text = String::from_utf8_lossy(&dl.data);
            let local_text = String::from_utf8_lossy(&local);
            print!("{}", minimal_diff(&local_text, &server_text));
        }
    }
}

/// Deterministic response to the fixed ticket challenge. The server records
/// this exact value at login and requires it on later connections.
pub fn ticket_response(ticket: &str, challenge: &str) -> String {
    md5_hex(format!("{ticket}:{challenge}").as_bytes())
}

pub fn md5_hex(data: &[u8]) -> String {
    md5::compute(data)
        .0
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect()
}

fn safe_local(path: &str) -> Option<PathBuf> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return None;
    }
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return None;
    }
    Some(path.to_path_buf())
}

fn set_perms(path: &Path, perms: &str) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if perms == "rw" { 0o644 } else { 0o444 };
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    {
        let _ = (path, perms);
    }
}

/// Render a server format string: `%key%` substitutions and `[one|many]`
/// plural groups. A group chooses `many` when its first count is exactly 1
/// only if the alternative is the singular; otherwise the first branch wins.
pub fn render(fmt: &str, msg: &Message) -> String {
    let mut out = String::new();
    let mut rest = fmt;
    while let Some(start) = rest.find('[') {
        out.push_str(&substitute(&rest[..start], msg));
        let after = &rest[start + 1..];
        let Some(end) = after.find(']') else {
            out.push_str(&substitute(&rest[start..], msg));
            return out;
        };
        let body = &after[..end];
        let (one, many) = body.split_once('|').unwrap_or((body, body));
        let count = count_value(one, msg);
        let chosen = if count == Some(1) { many } else { one };
        out.push_str(&substitute(chosen, msg));
        rest = &after[end + 1..];
    }
    out.push_str(&substitute(rest, msg));
    out
}

fn count_value(template: &str, msg: &Message) -> Option<u64> {
    let mut rest = template;
    while let Some(start) = rest.find('%') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            break;
        };
        let key = &after[..end];
        if let Some(v) = msg.get_str(key) {
            if let Ok(n) = v.parse::<u64>() {
                return Some(n);
            }
        }
        rest = &after[end + 1..];
    }
    None
}

fn substitute(template: &str, msg: &Message) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            out.push('%');
            out.push_str(after);
            return out;
        };
        let key = &after[..end];
        let key = key
            .strip_prefix('\'')
            .and_then(|k| k.strip_suffix('\''))
            .unwrap_or(key);
        match msg.get(key.as_bytes()) {
            Some(value) => out.push_str(&String::from_utf8_lossy(value)),
            None => {
                // A missing substitution is left visible, which makes protocol
                // mismatches easy to spot instead of silently empty.
                out.push('%');
                out.push_str(key);
                out.push('%');
            }
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// A small line diff good enough for `fcc diff`; not a full Myers diff.
fn minimal_diff(local: &str, server: &str) -> String {    if local == server {
        return String::new();
    }
    let a: Vec<&str> = local.lines().collect();
    let b: Vec<&str> = server.lines().collect();
    let mut out = String::new();
    let mut i = 0usize;
    let mut j = 0usize;
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            i += 1;
            j += 1;
            continue;
        }
        out.push_str(&format!("-{}\n", a[i]));
        out.push_str(&format!("+{}\n", b[j]));
        i += 1;
        j += 1;
    }
    while i < a.len() {
        out.push_str(&format!("-{}\n", a[i]));
        i += 1;
    }
    while j < b.len() {
        out.push_str(&format!("+{}\n", b[j]));
        j += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(pairs: &[(&str, &str)]) -> Message {
        let mut m = Message::new();
        for (k, v) in pairs {
            m.put(*k, *v);
        }
        m
    }

    #[test]
    fn renders_substitutions_and_plural_groups() {
        let m = msg(&[
            ("path", "//depot/a.txt"),
            ("fileSize", "12"),
            ("blockCount", ""),
            ("domainType", "Client"),
            ("root", "root"),
            ("domainMount", "/tmp/ws"),
        ]);
        assert_eq!(
            render("%path% - no such file(s).", &m),
            "//depot/a.txt - no such file(s)."
        );
        assert_eq!(
            render("%path% %fileSize% bytes [%blockCount% blocks]", &m),
            "//depot/a.txt 12 bytes  blocks"
        );
        assert_eq!(
            render("%domainType% %'root'% %domainMount%", &m),
            "Client root /tmp/ws"
        );
        assert_eq!(render("[%fileSize% - file(s)|File(s)]", &m), "12 - file(s)");
    }

    #[test]
    fn ticket_response_is_deterministic() {
        let a = ticket_response("TICKET", "challenge");
        let b = ticket_response("TICKET", "challenge");
        assert_eq!(a, b);
        assert_ne!(a, ticket_response("TICKET", "other"));
        assert_eq!(a.len(), 32);
    }

    #[test]
    fn md5_matches_known_digest() {
        assert_eq!(md5_hex(b"hello\n"), "B1946AC92492D2347C6235B4D2611184");
    }
}
