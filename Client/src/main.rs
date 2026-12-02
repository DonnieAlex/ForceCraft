//! `fcc` — the ForceCraft clean-room command-line client.
//!
//! It speaks the p4 binary wire protocol directly (no libp4, no vendor code),
//! supports plain TCP and TLS with trust-on-first-use, and covers the common
//! workspace and administration commands implemented by the ForceCraft server.

use forcecraft_client::config;
use forcecraft_client::net::{self, ServerAddr, TrustStore};
use forcecraft_client::session::{Config, Session};
use forcecraft_client::ui::Ui;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Terminal implementation of the session output sink.
struct CliUi;

impl Ui for CliUi {
    fn line(&mut self, text: &str, error: bool) {
        if error {
            eprintln!("{text}");
        } else {
            println!("{text}");
        }
    }

    fn text(&mut self, data: &[u8]) {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(data);
        let _ = out.flush();
    }

    fn debug(&mut self, text: &str) {
        eprintln!("{text}");
    }

    fn password(&mut self, prompt: &str) -> Result<String, String> {
        match rpassword::prompt_password(prompt) {
            Ok(password) => Ok(password),
            Err(error) => {
                // No terminal (piped stdin): read one line like p4 does.
                use std::io::BufRead;
                let mut line = String::new();
                std::io::stdin()
                    .lock()
                    .read_line(&mut line)
                    .map_err(|_| format!("read password: {error}"))?;
                let value = line.trim_end_matches(['\r', '\n']).to_string();
                if value.is_empty() {
                    Err(format!("read password: {error}"))
                } else {
                    Ok(value)
                }
            }
        }
    }
}

fn main() -> ExitCode {
    #[cfg(unix)]
    unsafe {
        // Restore default SIGPIPE so `fcc ... | head` exits quietly instead of
        // panicking on a broken stdout.
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    match real_main() {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("fcc: {e}");
            ExitCode::from(1)
        }
    }
}

fn real_main() -> Result<u8, String> {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let (opts, command, cmd_args) = parse_args(&argv)?;

    if opts.help || command.as_deref() == Some("help") {
        print_help(cmd_args.first().map(String::as_str));
        return Ok(0);
    }
    if opts.version || command.as_deref() == Some("version") {
        println!("fcc {VERSION}");
        return Ok(0);
    }
    let cwd = match &opts.cwd {
        Some(c) => c.clone(),
        None => std::env::current_dir()
            .map_err(|e| format!("current directory: {e}"))?
            .to_string_lossy()
            .into_owned(),
    };
    let settings = config::load_settings(Path::new(&cwd));

    // Precedence: command line, environment, P4CONFIG/P4ENVIRO, defaults.
    // Both FCC* and P4* spellings are accepted; FCC wins when both are set.
    let lookup = |name: &str| {
        let suffix = name.strip_prefix("P4").unwrap_or(name);
        let fcc = format!("FCC{suffix}");
        config::env_p4(name)
            .or_else(|| settings.get(&fcc).cloned())
            .or_else(|| settings.get(name).cloned())
            .filter(|v| !v.is_empty())
    };
    let port = if opts.port_cli {
        opts.port.clone()
    } else {
        lookup("P4PORT").unwrap_or_else(|| "localhost:1666".to_string())
    };
    let user = opts
        .user
        .clone()
        .or_else(|| lookup("P4USER"))
        .unwrap_or_else(default_user);
    let client = opts
        .client
        .clone()
        .or_else(|| lookup("P4CLIENT"))
        .unwrap_or_else(|| net::hostname());
    let password = opts.password.clone().or_else(|| lookup("P4PASSWD"));
    let tickets = lookup("P4TICKETS")
        .or_else(|| lookup("FORCECRAFT_TICKETS"))
        .map(PathBuf::from)
        .unwrap_or_else(net::tickets_path);
    let trust = lookup("FORCECRAFT_TRUST")
        .or_else(|| lookup("P4TRUST"))
        .map(PathBuf::from)
        .unwrap_or_else(net::trust_path);

    if command.as_deref() == Some("trust") {
        return cmd_trust(&port, &trust, &cmd_args);
    }

    let Some(command) = command else {
        print_help(None);
        return Ok(2);
    };
    let Some(func) = command_func(&command) else {
        return Err(format!(
            "unknown command '{command}'; run `fcc help` for the command list"
        ));
    };

    // `move`/`rename` are the only commands where the CLI also has to change
    // the workspace after the server accepts the command. Parse first so bad
    // arguments fail before a connection is opened.
    let move_command = if matches!(command.as_str(), "move" | "rename") {
        Some(parse_move_command(&cmd_args)?)
    } else {
        None
    };
    // Send the operands plus the move options the server needs. Option values
    // such as a changelist number or filetype are never mistaken for paths.
    let server_args: Vec<String> = match &move_command {
        Some(mv) => {
            let mut args = Vec::new();
            if mv.preview {
                args.push("-n".to_string());
            }
            if mv.force {
                args.push("-f".to_string());
            }
            if mv.keep_local {
                args.push("-k".to_string());
            }
            if mv.strict {
                args.push("-r".to_string());
            }
            if let Some(change) = &mv.change {
                args.push("-c".to_string());
                args.push(change.clone());
            }
            if let Some(filetype) = &mv.filetype {
                args.push("-t".to_string());
                args.push(filetype.clone());
            }
            args.push(mv.from.clone());
            args.push(mv.to.clone());
            args
        }
        None => cmd_args.clone(),
    };

    let addr = ServerAddr::parse(&port)?;

    let needs_spec = is_spec_command(&command) && cmd_args.iter().any(|a| a == "-i");
    let input_spec = if needs_spec {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|e| format!("read spec from stdin: {e}"))?;
        Some(text)
    } else {
        None
    };

    let cfg = Config {
        addr,
        user,
        client,
        cwd,
        host: net::hostname(),
        insecure: opts.insecure,
        password,
        input_spec,
        verbose: opts.verbose,
        tickets,
        trust,
    };

    let outcome = Session::open(&cfg, &mut CliUi)?.run(func, &server_args)?;
    if let Some(spec) = outcome.spec {
        print!("{spec}");
        if !spec.ends_with('\n') {
            println!();
        }
        // p4 terminates every printed specification form with a blank line.
        // This applies to spec output only, never to file content.
        println!();
    }
    let mut exit = if outcome.error { 1 } else { 0 };
    if let Some(mv) = &move_command {
        // The server has created the move records. Mirror the reference CLI by
        // renaming the workspace file, except for previews, `-k` (server-side
        // rename only), server errors, and depot-only arguments.
        if !outcome.error
            && !mv.preview
            && !mv.keep_local
            && !mv.from.starts_with("//")
            && !mv.to.starts_with("//")
        {
            if let Err(error) = move_workspace_file(&cfg.cwd, mv) {
                eprintln!(
                    "fcc: the depot move succeeded, but the workspace file was not moved: {error}"
                );
                eprintln!(
                    "fcc: the move remains pending on the server and was not rolled back; move the \
                     file manually or revert the move before submitting."
                );
                exit = 1;
            }
        }
    }
    Ok(exit)
}

#[derive(Default)]
struct Options {
    port: String,
    port_cli: bool,
    user: Option<String>,
    client: Option<String>,
    cwd: Option<String>,
    password: Option<String>,
    insecure: bool,
    verbose: bool,
    help: bool,
    version: bool,
}

fn parse_args(argv: &[String]) -> Result<(Options, Option<String>, Vec<String>), String> {
    let mut opts = Options {
        port: config::env_p4("P4PORT")
            .unwrap_or_else(|| "localhost:1666".to_string()),
        ..Options::default()
    };
    let mut i = 0;
    while i < argv.len() {
        let arg = &argv[i];
        match arg.as_str() {
            "-p" | "--port" => {
                opts.port = take_value(argv, &mut i, arg)?;
                opts.port_cli = true;
            }
            "-u" | "--user" => {
                opts.user = Some(take_value(argv, &mut i, arg)?);
            }
            "-c" | "--client" => {
                opts.client = Some(take_value(argv, &mut i, arg)?);
            }
            "-d" | "--cwd" => {
                opts.cwd = Some(take_value(argv, &mut i, arg)?);
            }
            "-P" | "--password" => {
                opts.password = Some(take_value(argv, &mut i, arg)?);
            }
            "--insecure" | "-k" => opts.insecure = true,
            "-v" | "--verbose" => opts.verbose = true,
            "-h" | "--help" => opts.help = true,
            "-V" | "--version" => opts.version = true,
            "--" => {
                i += 1;
                break;
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown global option '{other}' (put command options after the command)"));
            }
            _ => break,
        }
        i += 1;
    }

    if i >= argv.len() {
        return Ok((opts, None, Vec::new()));
    }
    let command = argv[i].clone();
    i += 1;
    Ok((opts, Some(command), argv[i..].to_vec()))
}

fn take_value(argv: &[String], i: &mut usize, flag: &str) -> Result<String, String> {
    *i += 1;
    argv.get(*i)
        .cloned()
        .ok_or_else(|| format!("option {flag} needs a value"))
}

/// Parsed `fcc move`/`fcc rename` arguments.
#[derive(Debug, PartialEq, Eq)]
struct MoveCommand {
    from: String,
    to: String,
    preview: bool,
    force: bool,
    /// `-k`: rename on the server only; leave the workspace file in place.
    keep_local: bool,
    /// `-r`: strict rename without an existing open.
    strict: bool,
    change: Option<String>,
    filetype: Option<String>,
}

/// Parse move arguments. Options that take a separate value are consumed, so a
/// changelist number or filetype is never selected as a file operand. As with
/// p4, the last two positional arguments are the source and destination.
fn parse_move_command(args: &[String]) -> Result<MoveCommand, String> {
    let mut positional: Vec<String> = Vec::new();
    let mut command = MoveCommand {
        from: String::new(),
        to: String::new(),
        preview: false,
        force: false,
        keep_local: false,
        strict: false,
        change: None,
        filetype: None,
    };
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        match arg.as_str() {
            "--" => {
                positional.extend(args[i + 1..].iter().cloned());
                break;
            }
            "-n" | "--preview" => command.preview = true,
            "-f" | "--force" => command.force = true,
            "-k" | "--keep" => command.keep_local = true,
            "-r" => command.strict = true,
            "-M" => {}
            "-c" | "--change" => {
                i += 1;
                command.change = Some(
                    args.get(i)
                        .cloned()
                        .ok_or_else(|| format!("option {arg} needs a value"))?,
                );
            }
            "-t" | "--type" => {
                i += 1;
                command.filetype = Some(
                    args.get(i)
                        .cloned()
                        .ok_or_else(|| format!("option {arg} needs a value"))?,
                );
            }
            value if value.starts_with("--parallel") => {}
            value if value.starts_with('-') && value != "-" => {
                // Other move flags are boolean; keep scanning rather than
                // treating the flag itself as a path.
            }
            _ => positional.push(arg.clone()),
        }
        i += 1;
    }
    if positional.len() < 2 {
        return Err(
            "move needs a source and destination: fcc move [options] from to".to_string(),
        );
    }
    command.from = positional[positional.len() - 2].clone();
    command.to = positional[positional.len() - 1].clone();
    Ok(command)
}

/// Resolve a command-line path against the session working directory.
fn session_local_path(cwd: &str, path: &str) -> PathBuf {
    let path = Path::new(path);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        Path::new(cwd).join(path)
    }
}

/// Rename the workspace file after the server accepted a move. Cross-device
/// renames are completed with copy+remove; the source is removed only after
/// the copy succeeds.
fn move_workspace_file(cwd: &str, command: &MoveCommand) -> Result<(), String> {
    let from = session_local_path(cwd, &command.from);
    let to = session_local_path(cwd, &command.to);
    if from == to {
        return Ok(());
    }
    let metadata = std::fs::symlink_metadata(&from)
        .map_err(|error| format!("source file not found: {} ({error})", from.display()))?;
    if !metadata.file_type().is_file() && !metadata.file_type().is_symlink() {
        return Err(format!("source is not a file: {}", from.display()));
    }
    if to.exists() && !command.force {
        return Err(format!(
            "destination already exists: {} (use -f to replace it)",
            to.display()
        ));
    }
    if let Some(parent) = to.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("create {}: {error}", parent.display()))?;
        }
    }
    match std::fs::rename(&from, &to) {
        Ok(()) => Ok(()),
        Err(error) if error.raw_os_error() == Some(libc::EXDEV) => {
            if to.exists() {
                std::fs::remove_file(&to)
                    .map_err(|error| format!("remove existing {}: {error}", to.display()))?;
            }
            let permissions = metadata.permissions();
            std::fs::copy(&from, &to).map_err(|error| {
                format!(
                    "copy {} to {} across filesystems: {error}",
                    from.display(),
                    to.display()
                )
            })?;
            let _ = std::fs::set_permissions(&to, permissions);
            std::fs::remove_file(&from).map_err(|error| {
                format!(
                    "copied {} to {} but could not remove the source: {error}",
                    from.display(),
                    to.display()
                )
            })?;
            Ok(())
        }
        Err(error) => Err(format!(
            "rename {} to {}: {error}",
            from.display(),
            to.display()
        )),
    }
}

fn default_user() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "unknown".to_string())
}

fn cmd_trust(port: &str, trust: &Path, args: &[String]) -> Result<u8, String> {
    let addr = ServerAddr::parse(port)?;
    let store = TrustStore::load_from(trust);

    if args.iter().any(|a| a == "-l" || a == "--list") {
        for (key, fp) in store.entries() {
            println!("{key} {fp}");
        }
        return Ok(0);
    }
    if args.iter().any(|a| a == "-d" || a == "--delete") {
        let mut store = store;
        if store.remove(&addr.key()) {
            println!("Removed trust for {}.", addr.key());
        } else {
            println!("No trust entry for {}.", addr.key());
        }
        return Ok(0);
    }

    if !addr.tls {
        return Err(format!(
            "{} is not a TLS address; add the ssl: prefix (ssl:host:port)",
            addr.key()
        ));
    }
    let link = net::connect(&addr, net::TrustPolicy::AcceptAny)?;
    let Some(cert) = link.cert else {
        return Err("the server did not present a certificate".to_string());
    };
    let fp = net::fingerprint(&cert);
    println!("The fingerprint of the server certificate is:");
    println!("{fp}");
    if args.iter().any(|a| a == "-y" || a == "--yes") {
        let mut store = store;
        store.set(&addr.key(), &fp);
        println!("Trusted {}.", addr.key());
    } else {
        println!();
        println!("To trust this server, run: fcc trust -y");
    }
    Ok(0)
}

fn is_spec_command(cmd: &str) -> bool {
    matches!(
        cmd,
        "client"
            | "workspace"
            | "user"
            | "group"
            | "change"
            | "label"
            | "branch"
            | "depot"
            | "stream"
            | "server"
            | "repo"
            | "job"
            | "spec"
            | "protect"
            | "triggers"
            | "typemap"
            | "configure"
            | "attribute"
    )
}

fn command_func(cmd: &str) -> Option<&'static str> {
    let func = match cmd {
        "info" => "user-info",
        "files" => "user-files",
        "fstat" => "user-fstat",
        "print" => "user-print",
        "sync" => "user-sync",
        "add" => "user-add",
        "edit" => "user-edit",
        "open" => "user-open",
        "delete" => "user-delete",
        "opened" => "user-opened",
        "submit" => "user-submit",
        "revert" => "user-revert",
        "changes" => "user-changes",
        "changelists" => "user-changelists",
        "describe" => "user-describe",
        "where" => "user-where",
        "have" => "user-have",
        "status" => "user-status",
        "reconcile" => "user-reconcile",
        "rec" => "user-rec",
        "dirs" => "user-dirs",
        "clients" => "user-clients",
        "workspaces" => "user-workspaces",
        "users" => "user-users",
        "depots" => "user-depots",
        "protects" => "user-protects",
        "protect" => "user-protect",
        "client" => "user-client",
        "workspace" => "user-workspace",
        "user" => "user-user",
        "group" => "user-group",
        "groups" => "user-groups",
        "change" => "user-change",
        "changelist" => "user-change",
        "label" => "user-label",
        "labels" => "user-labels",
        "branch" => "user-branch",
        "branches" => "user-branches",
        "depot" => "user-depot",
        "stream" => "user-stream",
        "streams" => "user-streams",
        "server" => "user-server",
        "servers" => "user-servers",
        "repo" => "user-repo",
        "repos" => "user-repos",
        "job" => "user-job",
        "jobs" => "user-jobs",
        "grep" => "user-grep",
        "annotate" => "user-annotate",
        "blame" => "user-annotate",
        "filelog" => "user-filelog",
        "sizes" => "user-sizes",
        "diff" => "user-diff",
        "diff2" => "user-diff2",
        "fix" => "user-fix",
        "fixes" => "user-fixes",
        "reviews" => "user-reviews",
        "review" => "user-review",
        "lock" => "user-lock",
        "unlock" => "user-unlock",
        "move" => "user-move",
        "rename" => "user-rename",
        "integrate" => "user-integrate",
        "copy" => "user-copy",
        "merge" => "user-merge",
        "resolve" => "user-resolve",
        "resolved" => "user-resolved",
        "shelve" => "user-shelve",
        "unshelve" => "user-unshelve",
        "resubmit" => "user-resubmit",
        "reshelve" => "user-reshelve",
        "unsubmit" => "user-unsubmit",
        "reopen" => "user-reopen",
        "populate" => "user-populate",
        "prune" => "user-prune",
        "switch" => "user-switch",
        "unload" => "user-unload",
        "reload" => "user-reload",
        "unloaded" => "user-unloaded",
        "undo" => "user-undo",
        "clean" => "user-clean",
        "archive" => "user-archive",
        "restore" => "user-restore",
        "fetch" => "user-fetch",
        "pull" => "user-pull",
        "push" => "user-push",
        "configure" => "user-configure",
        "triggers" => "user-triggers",
        "typemap" => "user-typemap",
        "admin" => "user-admin",
        "key" => "user-key",
        "keys" => "user-keys",
        "property" => "user-property",
        "counter" => "user-counter",
        "counters" => "user-counters",
        "dbstat" => "user-dbstat",
        "verify" => "user-verify",
        "update" => "user-update",
        "monitor" => "user-monitor",
        "logger" => "user-logger",
        "journalcopy" => "user-journalcopy",
        "attribute" => "user-attribute",
        "tag" => "user-tag",
        "spec" => "user-spec",
        "istat" => "user-istat",
        "cstat" => "user-cstat",
        "interchanges" => "user-interchanges",
        "integrated" => "user-integrated",
        "list" => "user-list",
        "graph" => "user-graph",
        "login" => "user-login",
        "login2" => "user-login2",
        "logout" => "user-logout",
        "passwd" => "user-passwd",
        "streamlog" => "user-streamlog",
        "streamspec" => "user-streamspec",
        "labelsync" => "user-labelsync",
        "flush" => "user-flush",
        "broker" => "user-broker",
        _ => return None,
    };
    Some(func)
}

fn print_help(topic: Option<&str>) {
    if let Some(topic) = topic {
        if let Some(func) = command_func(topic) {
            println!("usage: fcc [global options] {topic} [options] [arguments]");
            println!();
            println!("Wire command: {func}");
            println!("Run `fcc help` for global options and the command list.");
            return;
        }
        if topic == "trust" {
            println!("usage: fcc [global options] trust [-y] [-l] [-d]");
            println!();
            println!("  -y, --yes      accept and pin the server certificate");
            println!("  -l, --list     list pinned certificates");
            println!("  -d, --delete   remove the pin for this server");
            return;
        }
    }

    println!("fcc {VERSION} — ForceCraft clean-room client");
    println!();
    println!("usage: fcc [global options] <command> [command options] [arguments]");
    println!();
    println!("global options (before the command):");
    println!("  -p, --port ADDR       server as host:port or ssl:host:port (env P4PORT/FCCPORT)");
    println!("  -u, --user NAME       user name (env P4USER/FCCUSER)");
    println!("  -c, --client NAME     client/workspace name (env P4CLIENT/FCCCLIENT)");
    println!("  -d, --cwd PATH        working directory sent to the server");
    println!("  -P, --password PASS   password for login/passwd (env P4PASSWD/FCCPASSWD)");
    println!("      --insecure        accept any TLS certificate (testing only)");
    println!("  -v, --verbose         show wire message names on stderr");
    println!("  -h, --help            this help");
    println!("  -V, --version         client version");
    println!();
    println!("common commands:");
    println!("  info                  server and client identity");
    println!("  login [-s]            obtain a ticket; -s shows ticket status");
    println!("  logout                discard the ticket");
    println!("  passwd [user]         set a password (super user may set another's)");
    println!("  trust [-y|-l|-d]      pin, list, or remove TLS certificate pins");
    println!("  files [path...]       list depot files");
    println!("  fstat [path...]       stat depot files");
    println!("  print [-q] [-a] [p]   print depot file content");
    println!("  sync [-f] [-n] [p]    synchronize the workspace");
    println!("  add|edit|delete [p]   open files for add/edit/delete");
    println!("  opened [path...]      list open files");
    println!("  submit [-d text]      submit open files");
    println!("  revert [-a] [path...] revert open files");
    println!("  changes|describe      changelists");
    println!("  where|have|dirs       workspace mapping information");
    println!("  unload|reload         archive/restore a workspace, label or stream");
    println!("  clients|users|depots  server inventory");
    println!("  protects              protection table");
    println!();
    println!("spec commands (use -o to print, -i to read stdin):");
    println!("  client, user, group, change, label, branch, depot, stream,");
    println!("  server, repo, job, protect, triggers, typemap, configure");
    println!();
    println!("administration:");
    println!("  admin, key, keys, property, counter, counters, dbstat, verify, monitor");
    println!();
    println!("environment: P4PORT|FCCPORT, P4USER|FCCUSER, P4CLIENT|FCCCLIENT,");
    println!("             P4PASSWD|FCCPASSWD, P4TICKETS|FCCTICKETS, P4CONFIG|FCCCONFIG,");
    println!("             P4ENVIRO|FCCENVIRO, FORCECRAFT_TRUST (pin store)");
    println!();
    println!("Every p4-style variable has an interchangeable FCC spelling (the FCC form");
    println!("wins when both are set). P4CONFIG selects a per-directory settings file");
    println!("(default .p4config, .fccconfig also accepted), searched upward from the");
    println!("working directory. P4ENVIRO names a stored settings file. Explicit options");
    println!("and environment variables override both.");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    fn command(from: &str, to: &str) -> MoveCommand {
        MoveCommand {
            from: from.to_string(),
            to: to.to_string(),
            preview: false,
            force: false,
            keep_local: false,
            strict: false,
            change: None,
            filetype: None,
        }
    }

    fn unique_dir(tag: &str) -> PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "fcc-move-{tag}-{}-{nonce}",
            std::process::id()
        ))
    }

    #[test]
    fn move_arguments_skip_option_values_and_take_the_last_two_paths() {
        let parsed = parse_move_command(&strings(&[
            "-c", "42", "-t", "text", "-f", "old.txt", "new.txt",
        ]))
        .unwrap();
        assert_eq!(parsed.from, "old.txt");
        assert_eq!(parsed.to, "new.txt");
        assert!(parsed.force);
        assert_eq!(parsed.change.as_deref(), Some("42"));
        assert_eq!(parsed.filetype.as_deref(), Some("text"));

        let parsed =
            parse_move_command(&strings(&["-n", "-k", "src/a.c", "src/b.c"])).unwrap();
        assert!(parsed.preview);
        assert!(parsed.keep_local);

        let parsed = parse_move_command(&strings(&["one", "two", "three"])).unwrap();
        assert_eq!(parsed.from, "two");
        assert_eq!(parsed.to, "three");
    }

    #[test]
    fn move_arguments_after_double_dash_are_paths() {
        let parsed =
            parse_move_command(&strings(&["-f", "--", "-weird-name", "target"])).unwrap();
        assert!(parsed.force);
        assert_eq!(parsed.from, "-weird-name");
        assert_eq!(parsed.to, "target");
        assert!(parse_move_command(&strings(&["only-one"])).is_err());
        assert!(parse_move_command(&strings(&["-c"])).is_err());
    }

    #[test]
    fn relative_paths_resolve_against_the_session_cwd() {
        assert_eq!(
            session_local_path("/work", "a/b.txt"),
            PathBuf::from("/work/a/b.txt")
        );
        assert_eq!(
            session_local_path("/work", "/tmp/b.txt"),
            PathBuf::from("/tmp/b.txt")
        );
    }

    #[test]
    fn move_workspace_file_renames_and_handles_existing_destinations() {
        let dir = unique_dir("rename");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), b"source").unwrap();

        move_workspace_file(&dir.to_string_lossy(), &command("a.txt", "sub/b.txt")).unwrap();
        assert!(!dir.join("a.txt").exists());
        assert_eq!(std::fs::read(dir.join("sub/b.txt")).unwrap(), b"source".to_vec());

        std::fs::write(dir.join("a.txt"), b"new source").unwrap();
        std::fs::write(dir.join("sub/b.txt"), b"old target").unwrap();
        let error =
            move_workspace_file(&dir.to_string_lossy(), &command("a.txt", "sub/b.txt")).unwrap_err();
        assert!(error.contains("destination already exists"), "{error}");
        assert!(dir.join("a.txt").exists());

        let mut overwrite = command("a.txt", "sub/b.txt");
        overwrite.force = true;
        move_workspace_file(&dir.to_string_lossy(), &overwrite).unwrap();
        assert!(!dir.join("a.txt").exists());
        assert_eq!(std::fs::read(dir.join("sub/b.txt")).unwrap(), b"new source".to_vec());

        let missing = move_workspace_file(&dir.to_string_lossy(), &command("missing", "x"))
            .unwrap_err();
        assert!(missing.contains("source file not found"), "{missing}");

        std::fs::remove_dir_all(&dir).ok();
    }
}

