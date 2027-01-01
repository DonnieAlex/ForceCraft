//! Command-line option forwarding and structured-output contracts.
//!
//! Each case runs the real `fcc` binary against a loopback peer that speaks the
//! same frames a server does. The peer records the greeting and command frames,
//! so the test checks what leaves the client rather than only its rendering.

use forcecraft_client::protocol::{decode, encode, Message};
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::mpsc::{self, Receiver};
use std::thread;

const BIN: &str = env!("CARGO_BIN_EXE_fcc");

struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "fcc-cli-parity-{}-{label}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn send(stream: &mut TcpStream, message: &Message) {
    let _ = stream.write_all(&encode(message));
    let _ = stream.flush();
}

fn reply(stream: &mut TcpStream, fields: &[(&str, &str)]) {
    let mut message = Message::new();
    for (name, value) in fields {
        message.put(*name, *value);
    }
    message.put("func", "client-Message");
    send(stream, &message);
}

fn fields_reply(stream: &mut TcpStream, fields: &[(&str, &str)]) {
    let mut message = Message::new();
    for (name, value) in fields {
        message.put(*name, *value);
    }
    message.put("func", "client-FstatInfo");
    send(stream, &message);
}

fn release(stream: &mut TcpStream) {
    let mut message = Message::new();
    message.put("func", "release");
    send(stream, &message);
}

struct Peer {
    port: u16,
    hello: Receiver<Message>,
    command: Receiver<Message>,
}

fn spawn_peer(reply_with: impl FnOnce(&mut TcpStream) + Send + 'static) -> Peer {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (hello_tx, hello_rx) = mpsc::channel();
    let (command_tx, command_rx) = mpsc::channel();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let hello = decode(&mut stream).unwrap().unwrap();
        let _ = hello_tx.send(hello);
        let mut greeting = Message::new();
        greeting.put("func", "protocol");
        send(&mut stream, &greeting);
        let command = decode(&mut stream).unwrap().unwrap();
        let _ = command_tx.send(command);
        let mut stream = stream;
        reply_with(&mut stream);
        let _ = decode(&mut stream);
    });
    Peer {
        port,
        hello: hello_rx,
        command: command_rx,
    }
}

fn run_cli(scratch: &Scratch, port: u16, args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .current_dir(&scratch.0)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &scratch.0)
        .env("TMPDIR", &scratch.0)
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .env("P4PORT", format!("127.0.0.1:{port}"))
        .env("P4USER", "tester")
        .env("P4CLIENT", "test-client")
        .env("P4TICKETS", scratch.0.join("tickets"))
        .env("P4ENVIRO", scratch.0.join("enviro"))
        .env("P4CONFIG", ".no-config")
        .output()
        .expect("run fcc")
}

fn command_args(message: &Message) -> Vec<String> {
    message
        .args()
        .iter()
        .map(|arg| String::from_utf8_lossy(arg).into_owned())
        .collect()
}

fn marshal_string(out: &mut Vec<u8>, value: &[u8]) {
    out.push(b's');
    out.extend_from_slice(&(value.len() as i32).to_le_bytes());
    out.extend_from_slice(value);
}

#[test]
fn structured_output_requests_fields_and_matches_reference_shapes() {
    let scratch = Scratch::new("structured");
    let fields = [
        ("depotFile", "//depot/a.txt"),
        ("rev", "1"),
        ("func", "client-FstatInfo"),
        ("specFormatted", ""),
        ("specdef", "ignored"),
        ("otherOpen", "1"),
    ];

    // -ztag: tag only, three-dot fields, other* gets the second level and a
    // blank line closes the record.
    let peer = spawn_peer(move |stream| {
        fields_reply(stream, &fields);
        release(stream);
    });
    let output = run_cli(&scratch, peer.port, &["-ztag", "files", "//depot/..."]);
    let hello = peer.hello.recv().unwrap();
    let command = peer.command.recv().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(hello.get(b"tag").is_some());
    assert!(hello.get(b"specstring").is_none());
    assert_eq!(command.func(), Some("user-files"));
    assert_eq!(command_args(&command), ["//depot/..."]);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "... depotFile //depot/a.txt\n... rev 1\n... ... otherOpen 1\n\n"
    );
    assert!(output.stderr.is_empty());

    // -Mj with -ztag: both protocol variables, sorted JSON strings, markers
    // left out.
    let peer = spawn_peer(move |stream| {
        fields_reply(stream, &fields);
        release(stream);
    });
    let output = run_cli(
        &scratch,
        peer.port,
        &["-Mj", "-ztag", "files", "//depot/..."],
    );
    let hello = peer.hello.recv().unwrap();
    let _ = peer.command.recv().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(hello.get(b"tag").is_some());
    assert!(hello.get(b"specstring").is_some());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "{\"depotFile\":\"//depot/a.txt\",\"otherOpen\":\"1\",\"rev\":\"1\"}\n"
    );
    assert!(output.stderr.is_empty());

    // -Mj without -ztag asks for specstring only and renders plain messages as
    // data/level objects.
    let peer = spawn_peer(|stream| {
        reply(
            stream,
            &[
                ("code0", "352327915"),
                ("fmt0", "%depotFile%%rev%"),
                ("depotFile", "//depot/a.txt"),
                ("rev", "#1"),
            ],
        );
        release(stream);
    });
    let output = run_cli(&scratch, peer.port, &["-Mj", "files", "//depot/..."]);
    let hello = peer.hello.recv().unwrap();
    let _ = peer.command.recv().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(hello.get(b"tag").is_none());
    assert!(hello.get(b"specstring").is_some());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "{\"data\":\"//depot/a.txt#1\",\"level\":0}\n"
    );

    // -G asks for both and writes marshal dictionaries with the stat marker.
    let peer = spawn_peer(move |stream| {
        fields_reply(stream, &fields);
        release(stream);
    });
    let output = run_cli(&scratch, peer.port, &["-G", "files", "//depot/..."]);
    let hello = peer.hello.recv().unwrap();
    let _ = peer.command.recv().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(hello.get(b"tag").is_some());
    assert!(hello.get(b"specstring").is_some());
    let mut expected = vec![b'{'];
    for (name, value) in [
        ("code", "stat"),
        ("depotFile", "//depot/a.txt"),
        ("rev", "1"),
        ("otherOpen", "1"),
    ] {
        marshal_string(&mut expected, name.as_bytes());
        marshal_string(&mut expected, value.as_bytes());
    }
    expected.push(b'0');
    assert_eq!(output.stdout, expected);
    assert!(output.stderr.is_empty());
}

#[test]
fn structured_errors_and_warnings_keep_exit_and_stream_rules() {
    let scratch = Scratch::new("structured-errors");
    // A warning stays on stderr as a sentence under -ztag and exits zero.
    let peer = spawn_peer(|stream| {
        reply(
            stream,
            &[
                ("code0", "554768759"),
                ("fmt0", "%path% - no such file(s)."),
                ("path", "//depot/missing"),
            ],
        );
        release(stream);
    });
    let output = run_cli(&scratch, peer.port, &["-ztag", "print", "//depot/missing"]);
    let _ = peer.hello.recv().unwrap();
    let _ = peer.command.recv().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "//depot/missing - no such file(s).\n"
    );

    // An error exits one and becomes a message object on stdout under -Mj.
    let peer = spawn_peer(|stream| {
        reply(
            stream,
            &[
                ("code0", "822220069"),
                ("fmt0", "%path% - no such file(s)."),
                ("path", "//depot/missing"),
            ],
        );
        release(stream);
    });
    let output = run_cli(&scratch, peer.port, &["-Mj", "print", "//depot/missing"]);
    let _ = peer.hello.recv().unwrap();
    let _ = peer.command.recv().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "{\"code0\":822220069,\"data\":\"//depot/missing - no such file(s).\\n\",\"fmt0\":\"%path% - no such file(s).\",\"generic\":2,\"severity\":3,\"severityformat\":\"error\"}\n"
    );
}

#[test]
fn listed_options_are_forwarded_unchanged() {
    let scratch = Scratch::new("forward");
    let cases: &[(&[&str], &str, &[&str])] = &[
        (
            &["sync", "-m", "2", "//depot/..."],
            "user-sync",
            &["-m", "2", "//depot/..."],
        ),
        (
            &["sync", "-m2", "//depot/..."],
            "user-sync",
            &["-m2", "//depot/..."],
        ),
        (
            &["annotate", "-I", "-T", "--tab=4", "-u", "-q", "//depot/a.txt"],
            "user-annotate",
            &["-I", "-T", "--tab=4", "-u", "-q", "//depot/a.txt"],
        ),
        (
            &[
                "changes", "-i", "--stream", "--nostream", "-E", "-L", "-e", "0", "-r", "-t", "-u",
                "alice", "-lm1", "//depot/a.txt",
            ],
            "user-changes",
            &[
                "-i", "--stream", "--nostream", "-E", "-L", "-e", "0", "-r", "-t", "-u", "alice",
                "-lm1", "//depot/a.txt",
            ],
        ),
    ];
    for (args, func, expected) in cases {
        let peer = spawn_peer(|stream| release(stream));
        let output = run_cli(&scratch, peer.port, args);
        let hello = peer.hello.recv().unwrap();
        let command = peer.command.recv().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        assert!(hello.get(b"tag").is_none(), "{args:?}");
        assert!(hello.get(b"specstring").is_none(), "{args:?}");
        assert_eq!(command.func(), Some(*func), "{args:?}");
        assert_eq!(command_args(&command), *expected, "{args:?}");
    }
}

#[test]
fn refusals_keep_original_prose_and_exit_one() {
    let scratch = Scratch::new("refusals");
    for (args, expected) in [
        (
            &["changes", "-f", "//depot/..."][..],
            "changes -f is not supported: the server has no restricted changelists that it could show; remove -f (#514)",
        ),
        (
            &["sync", "--sync-time", "//depot/..."][..],
            "sync --sync-time is not supported: the server records its own sync time; the request has no client-supplied time field (#514)",
        ),
    ] {
        let output = run_cli(&scratch, 1, args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(expected), "{args:?}: {stderr}");
    }
}

#[test]
fn server_output_follows_utf8_and_replacement_rules() {
    let scratch = Scratch::new("utf8");
    let peer = spawn_peer(|stream| {
        let mut message = Message::new();
        message
            .put("data", b"caf\xc3\xa9 \xff" as &[u8])
            .put("func", "client-OutputText");
        send(stream, &message);
        release(stream);
    });
    let output = run_cli(&scratch, peer.port, &["-Mj", "print", "//depot/a.txt"]);
    let _ = peer.hello.recv().unwrap();
    let _ = peer.command.recv().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "{\"data\":\"caf\u{e9} \u{fffd}\"}\n"
    );
}
