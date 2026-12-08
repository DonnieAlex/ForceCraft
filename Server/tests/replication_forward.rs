//! Two-server loopback integration test for bounded replica forwarding.
//!
//! A commit server and a read replica are started as separate processes. The
//! replica pulls the commit snapshot, then forwards one metadata write and one
//! lock decision, refuses an out-of-subset command, and fails closed when the
//! commit server is gone. The test inspects state through protocol reads on
//! both servers rather than reaching into either process.

use forcecraft::protocol::{decode, encode, Message};
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SECRET: &str = "replica-forward-integration-secret";

struct Server {
    child: Child,
    addr: String,
    root: PathBuf,
}

impl Server {
    fn start(env: &[(&str, &str)], tag: &str) -> Self {
        let port = free_port();
        let root = temp_root(tag);
        let mut command = Command::new(env!("CARGO_BIN_EXE_forcecraft"));
        command
            .env("FORCECRAFT_BIND", "127.0.0.1")
            .env("FORCECRAFT_PORT", port.to_string())
            .env("FORCECRAFT_ROOT", &root)
            .env("FORCECRAFT_SUPERUSER", "alice")
            .env("FORCECRAFT_REPL_SECRET", SECRET)
            .env("FORCECRAFT_ALLOW_PLAIN_REPLICATION", "1")
            .env_remove("FORCECRAFT_REPLICA")
            .env_remove("FORCECRAFT_READ_ONLY")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for (name, value) in env {
            command.env(name, value);
        }
        let child = command.spawn().expect("start forcecraft server");
        let addr = format!("127.0.0.1:{port}");
        wait_ready(&addr);
        Self { child, addr, root }
    }

    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn connect(&self) -> TcpStream {
        let stream = TcpStream::connect(&self.addr).expect("connect to server");
        stream
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        stream
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    port
}

fn temp_root(tag: &str) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "forcecraft-464-{tag}-{}-{stamp}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("create test root");
    path
}

fn wait_ready(addr: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if TcpStream::connect(addr).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("server on {addr} did not start listening");
}

fn command_as_client(func: &str, args: &[&str], user: &str, client: &str) -> Message {
    let mut message = Message::new();
    for arg in args {
        message.put("", *arg);
    }
    message
        .put("func", func)
        .put("user", user)
        .put("client", client)
        .put("cwd", "/ws")
        .put("host", "loopback-test");
    message
}

fn command_as(func: &str, args: &[&str], user: &str) -> Message {
    command_as_client(func, args, user, "ws1")
}

fn command(func: &str, args: &[&str]) -> Message {
    command_as(func, args, "alice")
}

fn send(stream: &mut TcpStream, message: &Message) {
    stream.write_all(&encode(message)).expect("write frame");
    stream.flush().expect("flush frame");
}

fn read_frame(stream: &mut TcpStream) -> Message {
    decode(stream)
        .expect("read frame")
        .expect("server closed before the expected frame")
}

fn read_until_release(stream: &mut TcpStream) -> Vec<Message> {
    let mut frames = Vec::new();
    loop {
        let frame = read_frame(stream);
        let done = matches!(frame.func(), Some("release") | Some("release2"));
        frames.push(frame);
        if done {
            return frames;
        }
    }
}

fn render(message: &Message) -> String {
    let mut text = message.get_str("fmt0").unwrap_or("").to_string();
    for (key, value) in &message.fields {
        let Ok(key) = std::str::from_utf8(key) else {
            continue;
        };
        if key.starts_with("code") || key == "fmt0" || key == "func" {
            continue;
        }
        if let Ok(value) = std::str::from_utf8(value) {
            text = text.replace(&format!("%{key}%"), value);
        }
    }
    text
}

fn message_text(frames: &[Message]) -> String {
    frames
        .iter()
        .filter(|frame| frame.func() == Some("client-Message"))
        .map(render)
        .collect::<Vec<_>>()
        .join("\n")
}

fn request(server: &Server, message: &Message) -> Vec<Message> {
    let mut stream = server.connect();
    send(&mut stream, message);
    read_until_release(&mut stream)
}

fn seed_open_and_change(commit: &Server) {
    // Add an open record. The handler inserts it before asking the client for
    // content, so closing after that prompt leaves the open in server state.
    let mut stream = commit.connect();
    send(
        &mut stream,
        &command("user-add", &["//depot/a.txt"]),
    );
    loop {
        let frame = read_frame(&mut stream);
        if frame.func() == Some("client-CheckFile") {
            break;
        }
    }
    drop(stream);

    // Create one pending changelist through the normal input-data exchange.
    let mut stream = commit.connect();
    send(&mut stream, &command("user-change", &["-i"]));
    loop {
        let frame = read_frame(&mut stream);
        if frame.func() == Some("client-InputData") {
            break;
        }
    }
    let mut update = command("dm-UpdateChangeSpec", &[]);
    update.put("data", "Change:\tnew\n\nDescription:\n\tforwarding seed\n");
    send(&mut stream, &update);
    let frames = read_until_release(&mut stream);
    let text = message_text(&frames);
    assert!(
        text.contains("Change 1") && text.contains("created"),
        "seed changelist was not created: {text:?}"
    );
}

fn opened_text(server: &Server) -> String {
    let frames = request(server, &command("user-opened", &[]));
    message_text(&frames)
}

fn changes_text(server: &Server) -> String {
    let frames = request(server, &command("user-changes", &["-s", "pending"]));
    message_text(&frames)
}

fn property_text(server: &Server, name: &str) -> String {
    let frames = request(server, &command("user-property", &["-l", "-n", name]));
    message_text(&frames)
}

fn main_test() {
    let commit = Server::start(
        &[("FORCECRAFT_FORWARD_USERS", "alice,bob")],
        "commit",
    );
    let replica = Server::start(
        &[
            ("FORCECRAFT_REPLICA", "1"),
            ("FORCECRAFT_MASTER", &commit.addr),
            ("FORCECRAFT_COMMIT_SERVER", &commit.addr),
        ],
        "replica",
    );

    seed_open_and_change(&commit);

    // Populate the replica through the existing signed snapshot path.
    let frames = request(&replica, &command("user-pull", &[]));
    let text = message_text(&frames);
    assert!(
        text.contains("Pulled change"),
        "replica did not pull the commit snapshot: {text:?}"
    );
    let opened = opened_text(&replica);
    assert!(
        opened.contains("//depot/a.txt") && !opened.contains("*locked*"),
        "expected an unlocked replicated open: {opened:?}"
    );

    // 1. Forwarded lock decision.
    let frames = request(&replica, &command("user-lock", &["a.txt"]));
    let text = message_text(&frames);
    assert!(
        text.contains("//depot/a.txt - locking"),
        "replica did not relay the commit lock reply: {text:?}"
    );
    let commit_opened = opened_text(&commit);
    assert!(
        commit_opened.contains("*locked*"),
        "the commit server did not record the forwarded lock: {commit_opened:?}"
    );
    let replica_opened = opened_text(&replica);
    assert!(
        !replica_opened.contains("*locked*"),
        "the replica must not decide the lock locally: {replica_opened:?}"
    );

    // 2. Forwarded metadata write.
    let frames = request(
        &replica,
        &command(
            "user-property",
            &["-a", "-n", "replica.test", "-v", "7"],
        ),
    );
    let text = message_text(&frames);
    assert!(
        text.contains("Property replica.test added."),
        "replica did not relay the property write reply: {text:?}"
    );
    let commit_property = property_text(&commit, "replica.test");
    assert!(
        commit_property.contains("replica.test = 7"),
        "the commit server did not record the forwarded property: {commit_property:?}"
    );
    let replica_property = property_text(&replica, "replica.test");
    assert!(
        !replica_property.contains("replica.test"),
        "the replica must not apply the forwarded write locally: {replica_property:?}"
    );

    // A user on the forwarding allowlist is still subject to the commit
    // server's own admin/protection checks. Bob is not an administrator.
    let frames = request(
        &replica,
        &command_as_client(
            "user-property",
            &["-a", "-n", "bob.test", "-v", "1"],
            "bob",
            "bob-ws",
        ),
    );
    let text = message_text(&frames);
    assert!(
        text.contains("You don't have permission for this operation."),
        "the commit server did not enforce its admin check on a forwarded write: {text:?}"
    );
    let commit_property = property_text(&commit, "bob.test");
    assert!(
        !commit_property.contains("bob.test"),
        "a denied forwarded write created a commit property row: {commit_property:?}"
    );

    // 3. Forwarded changelist delete, then verify the replica snapshot is
    // unchanged while the commit server owns the result.
    let frames = request(&replica, &command("user-change", &["-d", "1"]));
    let text = message_text(&frames);
    assert!(
        text.contains("Change 1 deleted."),
        "replica did not relay the change delete reply: {text:?}"
    );
    let commit_changes = changes_text(&commit);
    assert!(
        !commit_changes.contains("Change 1"),
        "the commit server still lists the deleted change: {commit_changes:?}"
    );
    let replica_changes = changes_text(&replica);
    assert!(
        replica_changes.contains("Change 1"),
        "the replica snapshot must remain unchanged: {replica_changes:?}"
    );

    // 4. Out-of-subset command: explicit routing error, no local open change.
    let frames = request(&replica, &command("user-edit", &["a.txt"]));
    let text = message_text(&frames);
    assert!(
        text.contains("not in the forwarded write/lock subset"),
        "out-of-subset command did not report a routing error: {text:?}"
    );
    let replica_opened = opened_text(&replica);
    assert!(
        !replica_opened.contains(" edit "),
        "the refused command mutated the replica open: {replica_opened:?}"
    );

    // 5. Unreachable commit server: precise failure and no local state change.
    let mut commit = commit;
    commit.stop();
    let frames = request(
        &replica,
        &command(
            "user-property",
            &["-a", "-n", "replica.unreachable", "-v", "1"],
        ),
    );
    let text = message_text(&frames);
    assert!(
        text.contains("is unreachable"),
        "unreachable commit did not produce a precise error: {text:?}"
    );
    let replica_property = property_text(&replica, "replica.unreachable");
    assert!(
        !replica_property.contains("replica.unreachable"),
        "a failed forward must not create a local property row: {replica_property:?}"
    );
    assert!(
        changes_text(&replica).contains("Change 1"),
        "a failed forward must not change the replica snapshot"
    );
}

#[test]
fn replication_forwarding_relays_a_write_and_lock_and_fails_closed() {
    main_test();
}
