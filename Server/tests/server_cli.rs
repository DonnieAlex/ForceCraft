#![cfg(unix)]

use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const ENVIRONMENT: &[&str] = &[
    "FORCECRAFT_ROOT",
    "P4ROOT",
    "FORCECRAFT_PORT",
    "P4PORT",
    "FORCECRAFT_BIND",
    "P4JOURNAL",
    "FORCECRAFT_JOURNAL",
    "P4LOG",
    "FORCECRAFT_AUDIT_LOG",
    "P4AUDIT",
    "P4DEBUG",
    "FORCECRAFT_THREADS",
    "FORCECRAFT_QUIET",
    "FORCECRAFT_MAINTENANCE",
    "FORCECRAFT_SINGLE_THREADED",
];

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_forcecraft")
}

fn scratch(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("forcecraft-server-cli-{name}-{nanos}"));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn command() -> Command {
    let mut command = Command::new(binary());
    for name in ENVIRONMENT {
        command.env_remove(name);
    }
    command
}

fn run(arguments: &[String], environment: &[(&str, String)]) -> Output {
    let mut command = command();
    command.args(arguments);
    for (name, value) in environment {
        command.env(name, value);
    }
    command.output().unwrap()
}

fn assert_success(output: &Output, context: &str) {
    assert!(
        output.status.success(),
        "{context}: status {:?}\nstdout:\n{}\nstderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn wait_for_port(port: u16, child: &mut Child) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return;
        }
        if let Some(status) = child.try_wait().unwrap() {
            panic!("server exited before listening: {status:?}");
        }
        assert!(Instant::now() < deadline, "server did not listen on port {port}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn unknown_option_exits_nonzero_before_creating_a_root_or_binding() {
    let scratch = scratch("unknown");
    let root = scratch.join("root");
    let port = free_port();
    let arguments = vec![
        "-r".to_string(),
        root.display().to_string(),
        "-p".to_string(),
        format!("127.0.0.1:{port}"),
        "--not-a-real-option".to_string(),
    ];
    let output = run(&arguments, &[]);
    assert!(!output.status.success());
    assert!(
        !root.exists(),
        "unknown option created the server root {}",
        root.display()
    );
    TcpListener::bind(("127.0.0.1", port))
        .expect("unknown option left a listener on the requested port");
    let _ = std::fs::remove_dir_all(&scratch);
}

#[test]
fn explicit_root_port_log_and_journal_take_effect() {
    let scratch = scratch("live");
    let root = scratch.join("root");
    let log = scratch.join("server.log");
    let journal = scratch.join("custom.journal");
    let audit = scratch.join("audit.log");
    let port = free_port();
    let arguments = vec![
        "-r".to_string(),
        root.display().to_string(),
        "-p".to_string(),
        format!("127.0.0.1:{port}"),
        "-L".to_string(),
        log.display().to_string(),
        "-J".to_string(),
        journal.display().to_string(),
        "-A".to_string(),
        audit.display().to_string(),
    ];
    let mut command = command();
    command
        .args(&arguments)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = command.spawn().unwrap();
    wait_for_port(port, &mut child);
    let _ = TcpStream::connect(("127.0.0.1", port)).unwrap();
    assert!(audit.is_file(), "the audit log was not created");

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut text = String::new();
    while Instant::now() < deadline {
        text = std::fs::read_to_string(&log).unwrap_or_default();
        if text.contains("listening on 127.0.0.1") {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        text.contains(&format!("listening on 127.0.0.1:{port}")),
        "log did not record the requested listener: {text}"
    );
    assert!(
        text.contains(&root.display().to_string()),
        "log did not record the requested root: {text}"
    );

    child.kill().unwrap();
    child.wait().unwrap();
    let _ = std::fs::remove_dir_all(&scratch);
}

#[test]
fn checkpoint_uses_the_explicit_root_and_journal_and_never_listens() {
    let scratch = scratch("checkpoint");
    let root = scratch.join("root");
    let environment_root = scratch.join("environment-root");
    let journal = scratch.join("custom.journal");
    let port = free_port();
    // Holding the port makes a hidden listener fail instead of racing.
    let _held = TcpListener::bind(("127.0.0.1", port)).unwrap();
    let arguments = vec![
        "-r".to_string(),
        root.display().to_string(),
        "-J".to_string(),
        journal.display().to_string(),
        "-p".to_string(),
        format!("127.0.0.1:{port}"),
        "-jc".to_string(),
    ];
    let output = run(
        &arguments,
        &[("FORCECRAFT_ROOT", environment_root.display().to_string())],
    );
    assert_success(&output, "checkpoint");
    assert!(
        root.join("checkpoint.1.db").is_file(),
        "checkpoint.1.db was not written under the explicit root"
    );
    assert!(
        journal.is_file(),
        "the configured journal was not created"
    );
    assert_eq!(
        std::fs::metadata(&journal).unwrap().len(),
        0,
        "the active journal was not truncated"
    );
    assert!(
        journal.with_file_name("custom.journal.1").is_file(),
        "the rotated journal was not written"
    );
    assert!(
        !environment_root.exists(),
        "the environment root was touched instead of the explicit root"
    );

    let verify = vec![
        "-r".to_string(),
        root.display().to_string(),
        "-jv".to_string(),
        root.join("checkpoint.1.db").display().to_string(),
    ];
    let output = run(&verify, &[]);
    assert_success(&output, "verify checkpoint");
    let _ = std::fs::remove_dir_all(&scratch);
}

#[test]
fn journal_rotation_checkpoint_dump_verify_and_gzip_run_and_exit() {
    let scratch = scratch("journal");
    let root = scratch.join("root");
    std::fs::create_dir_all(&root).unwrap();

    let rotate = vec![
        "-r".to_string(),
        root.display().to_string(),
        "-jj".to_string(),
    ];
    let output = run(&rotate, &[]);
    assert_success(&output, "journal rotate");
    assert!(root.join("journal").is_file());
    assert!(root.join("journal.1").is_file());

    let dump = vec![
        "-r".to_string(),
        root.display().to_string(),
        "-jd".to_string(),
        root.join("backup.db").display().to_string(),
        "-z".to_string(),
    ];
    let output = run(&dump, &[]);
    assert_success(&output, "dump checkpoint");
    assert!(root.join("backup.db.gz").is_file());
    assert!(!root.join("backup.db").exists());

    let verify = vec![
        "-r".to_string(),
        root.display().to_string(),
        "-jv".to_string(),
        root.join("backup.db.gz").display().to_string(),
    ];
    let output = run(&verify, &[]);
    assert_success(&output, "verify gzip checkpoint");

    let broken = root.join("broken.journal");
    std::fs::write(&broken, b"this is not a checkpoint").unwrap();
    let verify = vec![
        "-r".to_string(),
        root.display().to_string(),
        "-jv".to_string(),
        broken.display().to_string(),
    ];
    let output = run(&verify, &[]);
    assert!(!output.status.success(), "a malformed journal was accepted");
    let _ = std::fs::remove_dir_all(&scratch);
}

#[test]
fn help_version_and_missing_values_have_the_expected_exit_status() {
    let help = run(&["--help".to_string()], &[]);
    assert_success(&help, "help");
    let text = String::from_utf8_lossy(&help.stdout);
    assert!(text.contains("Usage:"), "{text}");
    assert!(text.contains("-jc"), "{text}");

    let version = run(&["--version".to_string()], &[]);
    assert_success(&version, "version");
    assert!(String::from_utf8_lossy(&version.stdout).contains("ForceCraft"));

    let missing = run(&["-r".to_string()], &[]);
    assert!(!missing.status.success());
    assert!(
        String::from_utf8_lossy(&missing.stderr).contains("needs a value"),
        "{}",
        String::from_utf8_lossy(&missing.stderr)
    );
}
