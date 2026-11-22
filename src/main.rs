//! A minimal clean-room version-control server for the p4 wire protocol.
//!
//! Implements just enough of the wire protocol for the official `p4` client to
//! complete a handshake and run a few read-only commands (`info`, `depots`).
//! Each command arrives on its own connection.

mod protocol;

use protocol::{decode, encode, Message};
use std::collections::HashMap;
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const SERVER_VERSION: &str = "ForceCraft/LINUX26X86_64/0.1.0";
const SERVER_VERSION_DATE: &str = "2026/11/22";

/// A depot file's head revision (what `files`/`fstat` report).
#[derive(Clone)]
struct FileRecord {
    head_rev: u32,
    head_action: String,
    head_type: String,
    head_time: i64,
    head_change: u32,
    head_mod_time: i64,
    client_file: String,
}

/// A submitted changelist (what `changes`/`describe` report).
#[derive(Clone)]
struct ChangeRecord {
    number: u32,
    user: String,
    client: String,
    date: String,
    description: String,
}

/// A file opened in a client workspace (pending, not yet submitted).
#[derive(Clone)]
struct OpenedFile {
    depot_file: String,
    action: String,
    local_file: String,
}

/// Shared server state (in-memory; the on-disk store lands in Phase 6).
struct State {
    clients: HashMap<String, String>,
    files: HashMap<String, FileRecord>,
    changes: HashMap<u32, ChangeRecord>,
    opened: HashMap<String, OpenedFile>,
}

fn main() -> std::io::Result<()> {
    let port = std::env::var("FORCECRAFT_PORT").unwrap_or_else(|_| "1666".to_string());
    let root = std::env::var("FORCECRAFT_ROOT").unwrap_or_else(|_| "/tmp/forcecraft-root".to_string());

    let listener = TcpListener::bind(("0.0.0.0", port.parse::<u16>().unwrap_or(1666)))?;
    eprintln!("forcecraft: listening on port {} (root {})", port, root);

    // Shared in-memory state (the on-disk store lands in Phase 6).
    let state: Arc<Mutex<State>> = Arc::new(Mutex::new(State {
        clients: HashMap::new(),
        files: HashMap::new(),
        changes: HashMap::new(),
        opened: HashMap::new(),
    }));

    for conn in listener.incoming() {
        match conn {
            Ok(stream) => {
                let root = root.clone();
                let state = Arc::clone(&state);
                std::thread::spawn(move || {
                    if let Err(e) = handle_client(stream, &root, &state) {
                        eprintln!("forcecraft: connection error: {e}");
                    }
                });
            }
            Err(e) => eprintln!("forcecraft: accept error: {e}"),
        }
    }
    Ok(())
}

fn handle_client(mut stream: TcpStream, root: &str, state: &Arc<Mutex<State>>) -> std::io::Result<()> {
    let started = Instant::now();
    let peer = stream.peer_addr().ok();
    let local = stream.local_addr().ok();
    let mut fseq: u32 = 0;

    // Client identity, gathered from the protocol handshake and command frames.
    let mut host = String::new();
    let mut user = String::new();
    let mut client = String::new();
    let mut cwd = String::new();

    loop {
        let msg = match decode(&mut stream)? {
            Some(m) => m,
            None => break, // clean close
        };

        // Remember client facts whenever they are offered.
        for (key, slot) in [
            ("host", &mut host),
            ("user", &mut user),
            ("client", &mut client),
            ("cwd", &mut cwd),
        ] {
            if let Some(v) = msg.get_str(key) {
                *slot = v.to_string();
            }
        }

        match msg.func().unwrap_or("") {
            "protocol" => {
                send_protocol_reply(&mut stream, &msg)?;
            }

            // The client asks who it is (first contact for an unknown user).
            // Reply with a capabilities/format notice, then the terminator.
            "user-discover" => {
                let mut fi = Message::new();
                fi.put("unicode", "disabled").put("func", "client-FstatInfo");
                send(&mut stream, &fi)?;
                send_release(&mut stream)?;
            }

            "user-info" => send_info(&mut stream, root, &peer, &local, &started, &host, &user, &client, &cwd)?,

            "user-depots" => send_depots(&mut stream)?,

            "user-files" => {
                let pattern = first_arg(&msg);
                send_files(&mut stream, state, &client, &pattern)?;
            }

            "user-fstat" => {
                let pattern = first_arg(&msg);
                send_fstat(&mut stream, state, &client, &pattern)?;
            }

            "user-changes" => send_changes(&mut stream, state)?,

            "user-change" => send_change_spec(&mut stream, &client, &user)?,

            "user-add" => {
                let arg = first_arg(&msg);
                let depot = format!("//depot/{}", basename(&arg));
                let local = format!("{}/{}", cwd, arg);
                {
                    let mut st = state.lock().unwrap();
                    st.opened.insert(
                        local.clone(),
                        OpenedFile {
                            depot_file: depot.clone(),
                            action: "add".to_string(),
                            local_file: local.clone(),
                        },
                    );
                }
                send_message_line(
                    &mut stream,
                    "318773544",
                    "%depotFile%%workRev% - opened for %action%",
                    &[("depotFile", &depot), ("workRev", "#1"), ("action", "add")],
                )?;
                fseq += 1;
                let token = new_token();
                let workrec = make_work_rec(&client, &user, &local, &depot);
                let mut ck = Message::new();
                ck.put("func2", token.as_str())
                    .put("workRec", workrec)
                    .put("confirm", "dm-OpenFile")
                    .put("sendFileSize", "")
                    .put("ignore", "")
                    .put("fileSize", "10485760")
                    .put("path", local.as_str())
                    .put("func", "client-CheckFile");
                send(&mut stream, &ck)?;
                let mut fl = Message::new();
                fl.put("himark", "0")
                    .put("fseq", fseq.to_string())
                    .put("func", "flush1");
                send(&mut stream, &fl)?;
            }

            "dm-OpenFile" => {
                // Client acknowledged the file open; nothing more to send.
                send_release(&mut stream)?;
            }

            "user-client" => {
                let args = msg.args();
                if args.iter().any(|a| *a == b"-i".as_slice()) {
                    // Request the spec data; the client replies via dm-UpdateClientSpec.
                    fseq += 1;
                    let token = new_token();
                    let mut id = Message::new();
                    id.put("client", client.as_str())
                        .put("cwd", cwd.as_str())
                        .put("os", "UNIX")
                        .put("user", user.as_str())
                        .put("noretry", "")
                        .put("confirm", "dm-UpdateClientSpec")
                        .put("func2", token.as_str())
                        .put("func", "client-InputData");
                    send(&mut stream, &id)?;
                    let mut fl = Message::new();
                    fl.put("himark", "0")
                        .put("fseq", fseq.to_string())
                        .put("func", "flush1");
                    send(&mut stream, &fl)?;
                } else {
                    // `-o` (or plain `client`): emit the spec.
                    let existing = {
                        let store = state.lock().unwrap();
                        store.clients.get(&client).cloned()
                    };
                    send_client_spec(&mut stream, &host, &user, &client, &cwd, existing.as_deref())?;
                }
            }

            "dm-UpdateClientSpec" => {
                if let Some(data) = msg.get(b"data") {
                    let spec = String::from_utf8_lossy(data).into_owned();
                    state.lock().unwrap().clients.insert(client.clone(), spec);
                }
                send_message_line(
                    &mut stream,
                    "301996258",
                    "%domainType% %domainName% saved.",
                    &[("domainType", "Client"), ("domainName", &client)],
                )?;
                send_release(&mut stream)?;
            }

            // Client's flush acknowledgement; nothing to send back.
            "flush2" => {}

            // Client is done with this connection.
            "release2" => break,

            other => {
                send_message_line(
                    &mut stream,
                    "822220069",
                    "Command '%command%' is not implemented by this server.",
                    &[("command", other)],
                )?;
                send_release(&mut stream)?;
            }
        }
    }

    Ok(())
}

fn send(stream: &mut TcpStream, msg: &Message) -> std::io::Result<()> {
    stream.write_all(&encode(msg))
}

fn send_release(stream: &mut TcpStream) -> std::io::Result<()> {
    let mut m = Message::new();
    m.put("func", "release");
    send(stream, &m)
}

/// Emit one `client-Message` record (a single server→client info line).
fn send_message_line(
    stream: &mut TcpStream,
    code: &str,
    fmt: &str,
    subs: &[(&str, &str)],
) -> std::io::Result<()> {
    let mut m = Message::new();
    m.put("code0", code).put("fmt0", fmt);
    for (k, v) in subs {
        m.put(*k, *v);
    }
    m.put("func", "client-Message");
    send(stream, &m)
}

fn send_protocol_reply(stream: &mut TcpStream, req: &Message) -> std::io::Result<()> {
    let mut m = Message::new();
    m.put("xfiles", "7")
        .put("server", "3")
        .put("server2", "61")
        .put("serverID", "")
        .put("revver", "10")
        .put("tzoffset", "0")
        .put("extensionsEnabled", "1")
        .put("clientStatsFunc", "client-Stats");
    // Echo the client's socket-buffer preferences so it can size its buffers.
    for key in ["sndbuf", "rcvbuf", "autoTune"] {
        if let Some(v) = req.get_str(key) {
            m.put(key, v);
        }
    }
    m.put("func", "protocol");
    send(stream, &m)
}

#[allow(clippy::too_many_arguments)]
fn send_info(
    stream: &mut TcpStream,
    root: &str,
    peer: &Option<std::net::SocketAddr>,
    local: &Option<std::net::SocketAddr>,
    started: &Instant,
    host: &str,
    user: &str,
    client: &str,
    cwd: &str,
) -> std::io::Result<()> {
    let peer_str = peer.map(|p| p.to_string()).unwrap_or_default();
    let client_ip = peer
        .map(|p| p.ip().to_string())
        .unwrap_or_else(|| "127.0.0.1".to_string());
    let server_str = local.map(|l| l.to_string()).unwrap_or_else(|| "127.0.0.1:1666".to_string());

    let (date, _) = utc_now();
    let uptime = format_uptime(started.elapsed().as_secs());

    send_message_line(stream, "285219949", "User name: %user%", &[("user", user)])?;
    send_message_line(stream, "285219951", "Client name: %client%", &[("client", client)])?;
    send_message_line(stream, "285219953", "Client host: %host%", &[("host", host)])?;
    send_message_line(stream, "268442761", "Client unknown.", &[])?;
    send_message_line(stream, "285219954", "Current directory: %dirName%", &[("dirName", cwd)])?;
    send_message_line(stream, "285220424", "Peer address: %peerAddr%", &[("peerAddr", &peer_str)])?;
    send_message_line(stream, "285219955", "Client address: %clientAddr%", &[("clientAddr", &client_ip)])?;
    send_message_line(stream, "285219956", "Server address: %serverAddr%", &[("serverAddr", &server_str)])?;
    send_message_line(stream, "285219957", "Server root: %serverRoot%", &[("serverRoot", root)])?;
    send_message_line(
        stream,
        "301997174",
        "Server date: %serverDate% %serverTimeZone%",
        &[("serverDate", &date), ("serverTimeZone", "+0000 GMT")],
    )?;
    send_message_line(stream, "285220207", "Server uptime: %uptime%", &[("uptime", &uptime)])?;
    send_message_line(
        stream,
        "301997175",
        "Server version: %id% (%idDate%)",
        &[("id", SERVER_VERSION), ("idDate", SERVER_VERSION_DATE)],
    )?;
    send_message_line(stream, "285219960", "Server license: %license%", &[("license", "none")])?;
    send_message_line(stream, "285220266", "Case Handling: %caseHandling%", &[("caseHandling", "sensitive")])?;
    send_release(stream)
}

fn send_client_spec(
    stream: &mut TcpStream,
    host: &str,
    user: &str,
    client: &str,
    cwd: &str,
    existing: Option<&str>,
) -> std::io::Result<()> {
    let data = match existing {
        Some(spec) => spec.to_string(),
        None => default_client_spec(host, user, client, cwd),
    };

    let mut m = Message::new();
    m.put("data", data).put("func", "client-OutputData");
    send(stream, &m)?;
    send_release(stream)
}

fn default_client_spec(host: &str, user: &str, client: &str, cwd: &str) -> String {
    let owner = if user.is_empty() { "unknown" } else { user };
    let name = if client.is_empty() { "unknown" } else { client };
    let root = if cwd.is_empty() { "/tmp" } else { cwd };

    format!(
        "# A ForceCraft Client Specification.\n\
         #\n\
         #  Client:      The client name.\n\
         #  Owner:       The user who owns the client.\n\
         #  Root:        The base directory of the client workspace.\n\
         #  View:        Lines to map depot files into the client workspace.\n\
         #\n\
         Client:\t{name}\n\
         \n\
         Owner:\t{owner}\n\
         \n\
         Host:\t{host}\n\
         \n\
         Description:\n\
         \tCreated by {owner}.\n\
         \n\
         Root:\t{root}\n\
         \n\
         Options:\tnoallwrite noclobber nocompress unlocked nomodtime normdir\n\
         \n\
         SubmitOptions:\tsubmitunchanged\n\
         \n\
         LineEnd:\tlocal\n\
         \n\
         View:\n\
         \t//depot/... //{name}/...\n",
        name = name,
        owner = owner,
        host = host,
        root = root,
    )
}

/// A minimal binary "working record" (the client echoes it back verbatim).
fn make_work_rec(client: &str, user: &str, local: &str, depot: &str) -> Vec<u8> {
    let client_file = format!("//{}/{}", client, basename(local));
    let mut v = Vec::new();
    v.extend_from_slice(client_file.as_bytes());
    v.push(0);
    v.extend_from_slice(depot.as_bytes());
    v.push(0);
    v.extend_from_slice(client.as_bytes());
    v.push(0);
    v.extend_from_slice(user.as_bytes());
    v.push(0);
    v.extend_from_slice(&[0u8; 32]);
    v
}

/// The last path component of `p`.
fn basename(p: &str) -> &str {
    match p.rfind('/') {
        Some(i) => &p[i + 1..],
        None => p,
    }
}

/// A 64-hex-char correlation token for `dm-*` round-trips.
fn new_token() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut x = nanos;
    let mut s = String::with_capacity(64);
    for _ in 0..4 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        s.push_str(&format!("{x:016x}"));
    }
    s
}

fn send_depots(stream: &mut TcpStream) -> std::io::Result<()> {
    let (_, date) = utc_now();
    send_message_line(
        stream,
        "369105109",
        "%type% %depotName% %updateDate% %location% %map% '%description%'",
        &[
            ("type", "Depot"),
            ("depotName", "depot"),
            ("updateDate", &date),
            ("location", "local"),
            ("map", "depot/..."),
            ("description", "Default depot"),
        ],
    )?;
    send_release(stream)
}

/// The first positional argument of a command, as text.
fn first_arg(msg: &Message) -> String {
    msg.args()
        .first()
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .unwrap_or_default()
}

/// Whether a filespec maps to the (single, default) depot.
fn valid_depot_pattern(p: &str) -> bool {
    p == "//..." || p == "//depot" || p.starts_with("//depot/")
}

fn send_files(
    stream: &mut TcpStream,
    state: &Arc<Mutex<State>>,
    client: &str,
    pattern: &str,
) -> std::io::Result<()> {
    if !valid_depot_pattern(pattern) {
        send_message_line(
            stream,
            "838998116",
            "%path% - must refer to client '%client%' or a depot.",
            &[("path", pattern), ("client", client)],
        )?;
        return send_release(stream);
    }
    let files = { state.lock().unwrap().files.clone() };
    for (depot_path, rec) in &files {
        let rev = format!("#{}", rec.head_rev);
        let change = format!("change {}", rec.head_change);
        send_message_line(
            stream,
            "352327915",
            "%depotFile%%depotRev% - %action% %change% (%type%)",
            &[
                ("depotFile", depot_path.as_str()),
                ("depotRev", rev.as_str()),
                ("action", rec.head_action.as_str()),
                ("change", change.as_str()),
                ("type", rec.head_type.as_str()),
            ],
        )?;
    }
    send_release(stream)
}

fn send_fstat(
    stream: &mut TcpStream,
    state: &Arc<Mutex<State>>,
    client: &str,
    pattern: &str,
) -> std::io::Result<()> {
    if !valid_depot_pattern(pattern) {
        send_message_line(
            stream,
            "838998116",
            "%path% - must refer to client '%client%' or a depot.",
            &[("path", pattern), ("client", client)],
        )?;
        return send_release(stream);
    }
    let files = { state.lock().unwrap().files.clone() };
    for (depot_path, rec) in &files {
        let mut m = Message::new();
        m.put("depotFile", depot_path.as_str())
            .put("clientFile", rec.client_file.as_str())
            .put("isMapped", "")
            .put("headAction", rec.head_action.as_str())
            .put("headType", rec.head_type.as_str())
            .put("headTime", rec.head_time.to_string())
            .put("headRev", rec.head_rev.to_string())
            .put("headChange", rec.head_change.to_string())
            .put("headModTime", rec.head_mod_time.to_string())
            .put("func", "client-FstatInfo");
        send(stream, &m)?;
    }
    send_release(stream)
}

fn send_changes(stream: &mut TcpStream, state: &Arc<Mutex<State>>) -> std::io::Result<()> {
    let mut list: Vec<ChangeRecord> = { state.lock().unwrap().changes.values().cloned().collect() };
    list.sort_by_key(|c| c.number);
    for c in list {
        let change = format!("Change {}", c.number);
        let desc = format!(" '{}'", c.description);
        send_message_line(
            stream,
            "352327886",
            "%change% on %date% by %user%@%client%%description%",
            &[
                ("change", &change),
                ("date", &c.date),
                ("user", &c.user),
                ("client", &c.client),
                ("description", &desc),
            ],
        )?;
    }
    send_release(stream)
}

fn send_change_spec(stream: &mut TcpStream, client: &str, user: &str) -> std::io::Result<()> {
    let data = format!(
        "# A ForceCraft Change Specification.\n\
         #\n\
         #  Change:      The change number. 'new' on a new changelist.\n\
         #  Client:      The client on which the changelist was created.\n\
         #  User:        The user who created the changelist.\n\
         #  Status:      Either 'pending' or 'submitted'.\n\
         #  Description: Comments about the changelist. Required.\n\
         #\n\
         Change:\tnew\n\
         \n\
         Client:\t{client}\n\
         \n\
         User:\t{user}\n\
         \n\
         Status:\tnew\n\
         \n\
         Description:\n\
         \t<enter description here>\n",
        client = client,
        user = user,
    );

    let mut m = Message::new();
    m.put("data", data).put("func", "client-OutputData");
    send(stream, &m)?;
    send_release(stream)
}

/// Current UTC wall-clock time as `(full, date-only)`.
fn utc_now() -> (String, String) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let (y, mo, d) = civil_from_days(days);
    (
        format!("{y:04}/{mo:02}/{d:02} {h:02}:{mi:02}:{s:02}"),
        format!("{y:04}/{mo:02}/{d:02}"),
    )
}

/// Days since 1970-01-01 to a proleptic Gregorian (year, month, day).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097); // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn format_uptime(secs: u64) -> String {
    format!("{:02}:{:02}:{:02}", secs / 3600, (secs % 3600) / 60, secs % 60)
}
