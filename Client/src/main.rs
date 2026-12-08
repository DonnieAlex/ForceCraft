//! `fcc` — the ForceCraft clean-room command-line client.
//!
//! It speaks the p4 binary wire protocol directly (no libp4, no vendor code),
//! supports plain TCP and TLS with trust-on-first-use, and covers the common
//! workspace and administration commands implemented by the ForceCraft server.

use forcecraft_client::config;
use forcecraft_client::net::{self, ProxyConfig, ServerAddr, TrustStore};
use forcecraft_client::output::{self, Format, OutputOptions, Record};
use forcecraft_client::session::{Config, PrintRange, Session};
use forcecraft_client::ui::Ui;
use forcecraft_client::utils;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Terminal implementation of the session output sink. The writers are
/// injected so command-level tests can assert which stream received each kind
/// of output instead of inspecting the process by eye.
struct CliUi<O: Write, E: Write> {
    out: O,
    err: E,
    /// `-s`: prefix line-oriented output with `info`/`error`, and raw text
    /// lines with `data`.
    message_tags: bool,
}

impl<O: Write, E: Write> CliUi<O, E> {
    fn new(out: O, err: E, message_tags: bool) -> Self {
        Self {
            out,
            err,
            message_tags,
        }
    }
}

fn write_prefixed_lines(writer: &mut impl Write, tag: &str, text: &str) {
    for line in text.split_inclusive('\n') {
        let (body, newline) = match line.strip_suffix('\n') {
            Some(body) => (body, true),
            None => (line, false),
        };
        if body.is_empty() {
            if newline {
                let _ = writer.write_all(b"\n");
            }
        } else {
            let _ = write!(writer, "{tag}: {body}\n");
        }
    }
}

impl<O: Write, E: Write> Ui for CliUi<O, E> {
    fn line(&mut self, text: &str, error: bool) {
        let writer: &mut dyn Write = if error {
            &mut self.err
        } else {
            &mut self.out
        };
        if self.message_tags && !text.is_empty() {
            let tag = if error { "error" } else { "info" };
            let _ = writeln!(writer, "{tag}: {text}");
        } else {
            let _ = writeln!(writer, "{text}");
        }
        let _ = writer.flush();
    }

    fn text(&mut self, data: &[u8]) {
        if self.message_tags {
            if let Ok(text) = std::str::from_utf8(data) {
                write_prefixed_lines(&mut self.out, "data", text);
                let _ = self.out.flush();
                return;
            }
        }
        let _ = self.out.write_all(data);
        let _ = self.out.flush();
    }

    fn error_text(&mut self, data: &[u8]) {
        let _ = self.err.write_all(data);
        let _ = self.err.flush();
    }

    fn warning(&mut self, text: &str) {
        if self.message_tags && !text.is_empty() {
            let _ = writeln!(self.err, "warning: {text}");
        } else {
            let _ = writeln!(self.err, "{text}");
        }
        let _ = self.err.flush();
    }

    fn debug(&mut self, text: &str) {
        let _ = writeln!(self.err, "{text}");
        let _ = self.err.flush();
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
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut out = std::io::stdout().lock();
    let mut err = std::io::stderr().lock();
    ExitCode::from(run_and_report(&argv, &mut out, &mut err))
}

/// Run one command line, reporting any failure on stderr. Keeping the failure
/// path here makes stream routing testable without a real terminal.
fn run_and_report(argv: &[String], out: &mut impl Write, err: &mut impl Write) -> u8 {
    let parsed = parse_args(argv);
    let (opts, command, cmd_args) = match parsed {
        Ok(parts) => parts,
        Err(error) => {
            // Parsing may fail before the options are available. Recover the
            // requested representation from the leading global flags so even
            // this error is a well-formed machine record.
            report_error(detect_output_options(argv), err, &error);
            return 1;
        }
    };
    let output = opts.output;
    match real_main(opts, command, cmd_args, out, err) {
        Ok(code) => code,
        Err(error) => {
            report_error(output, err, &error);
            1
        }
    }
}

/// Best-effort output selection used only when argument parsing itself fails.
fn detect_output_options(argv: &[String]) -> OutputOptions {
    let mut output = OutputOptions::default();
    for arg in argv {
        if arg == "--" || !arg.starts_with('-') {
            break;
        }
        match arg.as_str() {
            "-Mj" | "--json" => output.format = Format::Json,
            "-G" | "--marshalled" => output.format = Format::Marshalled,
            "-z" | "--tagged" | "--tag" => output.format = Format::Tagged,
            "-s" | "--message-tags" => output.message_tags = true,
            "-I" | "--progress" => output.progress = true,
            other if other.starts_with("-M") && other.ends_with('j') => {
                output.format = Format::Json;
            }
            _ => {}
        }
    }
    output
}

fn report_error(output: OutputOptions, err: &mut impl Write, message: &str) {
    if output.is_machine() {
        let record = Record::error(message);
        let _ = err.write_all(&output::render(output.format, &record));
    } else if output.message_tags {
        let _ = writeln!(err, "error: fcc: {message}");
    } else {
        let _ = writeln!(err, "fcc: {message}");
    }
    let _ = err.flush();
}

fn real_main(
    opts: Options,
    command: Option<String>,
    cmd_args: Vec<String>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> Result<u8, String> {
    if opts.help {
        // The global help flag stands alone; a following word is a command,
        // not a help topic.
        print_help(None, out);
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

    // A user alias replaces the command word before dispatch and may carry its
    // own arguments. The commands that manage the local stores keep their names
    // so the alias list stays reachable even when a file defines the same word.
    let (command, cmd_args) = match command {
        Some(name) if !is_local_utility(&name) => {
            let table = utils::AliasTable::load(&settings, Path::new(&cwd));
            let (name, args) = table.expand(&name, &cmd_args)?;
            (Some(name), args)
        }
        other => (other, cmd_args),
    };

    if command.as_deref() == Some("help") {
        let topic = cmd_args.first().map(String::as_str);
        if let Some(topic) = topic {
            if command_func(topic).is_none()
                && unsupported_dvcs_reason(topic).is_none()
                && !matches!(
                    topic,
                    "help" | "version" | "trust" | "aliases" | "ignores" | "set" | "tickets"
                )
            {
                return Err(format!(
                    "no help for '{topic}'; run `fcc help` for the command list"
                ));
            }
        }
        print_help(topic, out);
        return Ok(0);
    }
    if opts.version || command.as_deref() == Some("version") {
        write_line(out, &format!("fcc {VERSION}"));
        return Ok(0);
    }
    if let Some(command) = command.as_deref() {
        // `remote -i` carries its record on stdin. Reading it here proves the
        // shape before the refusal; the text is never stored.
        let remote_spec = if command == "remote" && cmd_args.iter().any(|arg| arg == "-i") {
            let mut text = String::new();
            std::io::stdin()
                .read_to_string(&mut text)
                .map_err(|error| format!("read remote specification from stdin: {error}"))?;
            Some(text)
        } else {
            None
        };
        if let Some(reason) =
            unsupported_dvcs_message(command, &cmd_args, remote_spec.as_deref())
        {
            return Err(reason);
        }
    }
    // Precedence: command line, environment, P4CONFIG/P4ENVIRO, defaults.
    // Both FCC* and P4* spellings are accepted; FCC wins when both are set.
    let lookup = |name: &str| config::resolve(name, &settings);

    // The core negotiates one encoding and writes `charset=1`. A configured
    // value that names a different encoding cannot be honored, so refuse it
    // before opening a connection instead of silently treating it as UTF-8.
    for name in ["P4CHARSET", "P4COMMANDCHARSET"] {
        if let Some(value) = lookup(name) {
            validate_charset_value(name, &value)?;
        }
    }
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
    let ticket_store = opts
        .ticket_store
        .clone()
        .or_else(|| lookup("FORCECRAFT_TICKET_STORE"))
        .map(|value| net::TicketStoreMode::parse(&value))
        .transpose()?
        .unwrap_or_default();
    let trust = lookup("FORCECRAFT_TRUST")
        .or_else(|| lookup("P4TRUST"))
        .map(PathBuf::from)
        .unwrap_or_else(net::trust_path);
    let ca_file = opts
        .ca_file
        .clone()
        .or_else(|| lookup("FORCECRAFT_CA_FILE"))
        .map(PathBuf::from);
    if ca_file.is_some() && opts.insecure {
        return Err(
            "--insecure cannot be combined with a CA file; choose certificate pinning or \
             CA-chain validation, not both"
                .to_string(),
        );
    }
    let proxy = opts
        .proxy
        .clone()
        .or_else(|| lookup("FORCECRAFT_PROXY"))
        .map(|value| ProxyConfig::parse_optional(&value))
        .transpose()?
        .flatten();

    if command.as_deref() == Some("trust") {
        if opts.output.is_machine() {
            return Err("machine output is not supported for trust".to_string());
        }
        if opts.xargs.is_some() {
            return Err("-x is not supported for trust".to_string());
        }
        return cmd_trust(&port, &trust, &cmd_args, proxy.as_ref(), out);
    }

    if let Some(local) = command.as_deref() {
        match local {
            "aliases" => return cmd_aliases(&opts, &settings, &cwd, out, err),
            "ignores" => return cmd_ignores(&opts, &settings, &cwd, out, err),
            "set" => return cmd_set(&opts, &settings, &cwd, &cmd_args, out, err),
            "tickets" => {
                return cmd_tickets(
                    &opts,
                    &user,
                    &tickets,
                    ticket_store,
                    &cmd_args,
                    out,
                    err,
                )
            }
            _ => {}
        }
    }

    let Some(command) = command else {
        print_help(None, out);
        return Ok(2);
    };
    let Some(func) = command_func(&command) else {
        return Err(format!(
            "unknown command '{command}'; run `fcc help` for the command list"
        ));
    };
    validate_output_options(&opts, &command)?;
    validate_command_options(&command, &cmd_args)?;

    // `-x` supplies arguments from a file. The default batch is one argument
    // per command; `-b` groups successive arguments into larger batches.
    let batches: Vec<Vec<String>> = if let Some(file) = &opts.xargs {
        let arguments = read_argument_file(file)?;
        if arguments.is_empty() {
            return Err(format!("argument file '{file}' has no arguments"));
        }
        if cmd_args.iter().any(|arg| arg == "-i")
            || arguments.iter().any(|arg| arg == "-i")
        {
            return Err("-x cannot be combined with a spec read from stdin (-i)".to_string());
        }
        let size = opts.batch_size.unwrap_or(1);
        batch_arguments(&arguments, size)
    } else {
        vec![Vec::new()]
    };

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

    let addr = ServerAddr::parse(&port)?;
    let ignore_rules = utils::IgnoreRules::load(&settings, Path::new(&cwd));
    let base = Config {
        addr,
        user,
        client,
        cwd,
        host: net::hostname(),
        insecure: opts.insecure,
        ca_file,
        password,
        input_spec: None,
        verbose: opts.verbose,
        tickets,
        ticket_store,
        trust,
        print_output: None,
        print_range: None,
        ignore_rules,
    };

    let mut exit = 0;
    for batch in batches {
        let mut args = cmd_args.clone();
        args.extend(batch);
        let code = run_one(
            &opts,
            &command,
            func,
            &args,
            &base,
            proxy.as_ref(),
            input_spec.clone(),
            out,
            err,
        )?;
        if code != 0 {
            exit = code;
        }
    }
    Ok(exit)
}

fn validate_output_options(opts: &Options, command: &str) -> Result<(), String> {
    if opts.output.message_tags && opts.output.is_machine() {
        return Err("-s cannot be combined with -Mj, -G or -z".to_string());
    }
    if opts.output.format == Format::Marshalled && !marshalled_supported(command) {
        return Err(format!(
            "-G is not supported for '{command}'; supported commands are the record-producing \
             commands such as files, fstat, changes, opened, clients and specs"
        ));
    }
    if opts.batch_size.is_some() && opts.xargs.is_none() {
        return Err("option -b needs an argument file: -x FILE -b N".to_string());
    }
    Ok(())
}

/// One documented per-command option and whether this client honors or refuses
/// it. `value` marks an option that consumes the following argument, so a value
/// that starts with `-` is never mistaken for another option.
struct CommandOptionSpec {
    flag: &'static str,
    value: bool,
    refused: bool,
}

use self::CommandOptionSpec as Opt;

const fn pass(flag: &'static str, value: bool) -> Opt {
    Opt {
        flag,
        value,
        refused: false,
    }
}

const fn refuse(flag: &'static str, value: bool) -> Opt {
    Opt {
        flag,
        value,
        refused: true,
    }
}

const PRINT_OPTIONS: &[Opt] = &[
    pass("-q", false),
    pass("-a", false),
    pass("-o", true),
    pass("-T", true),
    pass("--offset", true),
    pass("--size", true),
    refuse("-A", false),
    refuse("-K", false),
    refuse("-U", false),
    refuse("-m", false),
];

const FSTAT_OPTIONS: &[Opt] = &[
    pass("-T", true),
    pass("-O", true),
    refuse("-F", false),
    refuse("-L", false),
    refuse("-c", false),
    refuse("-e", false),
    refuse("-m", false),
    refuse("-r", false),
];

const SYNC_OPTIONS: &[Opt] = &[
    pass("-f", false),
    pass("-k", false),
    pass("-n", false),
    pass("-q", false),
    refuse("-p", false),
    refuse("-m", false),
    refuse("-L", false),
    refuse("-N", false),
    refuse("-E", false),
    refuse("--sync-time", true),
];

const SUBMIT_OPTIONS: &[Opt] = &[
    pass("-c", true),
    pass("-r", false),
    pass("-d", true),
    refuse("-f", false),
    refuse("-e", false),
    refuse("-K", false),
    refuse("-So", false),
    refuse("-Sx", false),
    refuse("--noretransfer", false),
];

const CHANGES_OPTIONS: &[Opt] = &[
    pass("-c", true),
    pass("-l", false),
    pass("-m", true),
    pass("-s", true),
    pass("-u", true),
    refuse("-L", false),
    refuse("-e", false),
    refuse("-f", false),
    refuse("-i", false),
    refuse("-r", false),
    refuse("-t", false),
];

const DESCRIBE_OPTIONS: &[Opt] = &[
    pass("-d", false),
    pass("-ds", false),
    pass("-s", false),
    refuse("-O", true),
    refuse("-S", false),
    refuse("-a", false),
    refuse("-m", false),
];

const TRUST_OPTIONS: &[Opt] = &[
    pass("-y", false),
    pass("--yes", false),
    pass("-l", false),
    pass("--list", false),
    pass("-d", false),
    pass("--delete", false),
    refuse("-i", false),
    refuse("-n", false),
    refuse("-r", false),
    refuse("-f", false),
];

const PASSWD_OPTIONS: &[Opt] = &[refuse("-O", true), refuse("-P", true)];

const RECONCILE_OPTIONS: &[Opt] = &[
    pass("-n", false),
    refuse("-w", false),
    refuse("-e", false),
    refuse("-d", false),
    refuse("-l", false),
    refuse("-m", false),
    refuse("-k", false),
    refuse("-c", true),
    refuse("-t", false),
    refuse("-I", false),
    refuse("-K", false),
    refuse("-M", false),
    refuse("-a", false),
    refuse("-f", false),
];

const SHELVE_OPTIONS: &[Opt] = &[
    pass("-c", true),
    pass("-d", false),
    pass("-g", false),
    pass("--global", false),
    refuse("-p", false),
    refuse("-r", false),
    refuse("-s", false),
    refuse("-Af", false),
    refuse("-As", false),
];

const UNSHELVE_OPTIONS: &[Opt] = &[
    pass("-c", true),
    pass("-s", true),
    refuse("-p", false),
    refuse("-r", false),
    refuse("-Af", false),
    refuse("-As", false),
    refuse("-f", false),
];

const RESHELVE_OPTIONS: &[Opt] = &[
    pass("-c", true),
    pass("-s", true),
    refuse("-p", false),
];

const STREAM_OPTIONS: &[Opt] = &[
    pass("-o", false),
    pass("-i", false),
    pass("-d", false),
    pass("-t", true),
    pass("-P", true),
    refuse("--obliterate", false),
    refuse("--source-comments", false),
    refuse("-a", false),
    refuse("-c", true),
    refuse("-f", false),
    refuse("-n", false),
    refuse("-q", false),
    refuse("-v", false),
    refuse("-y", false),
];

const DIRS_OPTIONS: &[Opt] = &[refuse("--streamviews", false)];
const FILES_OPTIONS: &[Opt] = &[refuse("--streamviews", false)];
const HAVE_OPTIONS: &[Opt] = &[refuse("--graph-only", false)];

fn command_option_specs(command: &str) -> Option<&'static [Opt]> {
    match command {
        "print" => Some(PRINT_OPTIONS),
        "fstat" => Some(FSTAT_OPTIONS),
        "sync" | "update" => Some(SYNC_OPTIONS),
        "submit" => Some(SUBMIT_OPTIONS),
        "changes" | "changelists" => Some(CHANGES_OPTIONS),
        "describe" => Some(DESCRIBE_OPTIONS),
        "trust" => Some(TRUST_OPTIONS),
        "passwd" => Some(PASSWD_OPTIONS),
        "reconcile" | "rec" => Some(RECONCILE_OPTIONS),
        "shelve" => Some(SHELVE_OPTIONS),
        "unshelve" => Some(UNSHELVE_OPTIONS),
        "reshelve" => Some(RESHELVE_OPTIONS),
        "stream" => Some(STREAM_OPTIONS),
        "dirs" => Some(DIRS_OPTIONS),
        "files" => Some(FILES_OPTIONS),
        "have" => Some(HAVE_OPTIONS),
        _ => None,
    }
}

/// Match one argument against an option spec. A short option accepts an inline
/// value (`-c5`), a long option accepts `=` (`--size=5`), and both accept a
/// separate value. Boolean options match exactly so a cluster stays a cluster.
fn match_option<'a>(specs: &'a [Opt], arg: &str) -> Option<(&'a Opt, bool)> {
    for spec in specs {
        if arg == spec.flag {
            return Some((spec, false));
        }
        if !spec.value {
            continue;
        }
        if spec.flag.starts_with("--") {
            if let Some(rest) = arg.strip_prefix(spec.flag).and_then(|r| r.strip_prefix('=')) {
                if !rest.is_empty() {
                    return Some((spec, true));
                }
            }
        } else if arg.len() > spec.flag.len() && arg.starts_with(spec.flag) {
            return Some((spec, true));
        }
    }
    None
}

/// A refused boolean short option may appear inside a cluster such as `-qA`.
/// Only refused flags take part, so implemented clusters keep working.
fn clustered_refusal(specs: &[Opt], arg: &str) -> Option<&'static str> {
    if !arg.starts_with('-') || arg.starts_with("--") || arg.len() < 2 {
        return None;
    }
    for spec in specs.iter().filter(|spec| spec.refused && !spec.value) {
        if !spec.flag.starts_with('-') || spec.flag.starts_with("--") {
            continue;
        }
        let letter = spec.flag.trim_start_matches('-');
        if letter.len() == 1 && arg[1..].contains(letter) {
            return Some(spec.flag);
        }
    }
    None
}

/// Refuse every documented option this client does not honor before a session
/// is opened. Each sentence names the missing behavior and a supported route.
fn refusal_reason(command: &str, flag: &str) -> String {
    let reason = match (command, flag) {
        ("print", "-A") => {
            "the print reply has no field for an alternate revision set; use -a for every \
             revision or name a revision with #rev"
        }
        ("print", "-K") => {
            "print bodies are streamed and the protocol has no keep-a-local-copy action; \
             use -o FILE to write the body"
        }
        ("print", "-U") => {
            "this client writes the stored bytes unchanged and has no line-ending conversion \
             step; remove -U"
        }
        ("print", "-m") => {
            "the print reply cannot switch its multi-file framing; selected files are already \
             concatenated in path order"
        }
        ("fstat", "-F") => {
            "the fstat reply has no filetype filter; request headType with -T and filter the \
             result"
        }
        ("fstat", "-L") => {
            "the fstat reply does not accept a local-path selection field; pass a workspace \
             path as the operand instead"
        }
        ("fstat", "-c") => {
            "the fstat reply has no changelist restriction field; use changes -c and describe \
             the changelist"
        }
        ("fstat", "-e") => {
            "the fstat reply describes the head only; use filelog to read other revisions"
        }
        ("fstat", "-m") => {
            "the server does not accept a result-count limit for fstat; the client cannot \
             enforce one before the reply is complete"
        }
        ("fstat", "-r") => {
            "the fstat reply is ordered by depot path; the protocol has no reverse-order field"
        }
        ("sync", "-p") => {
            "the sync protocol is one ordered request stream; this client has no bounded \
             parallel worker pool and will not start unsynchronized sessions"
        }
        ("sync", "-m") => {
            "the sync reply has no file-count limit field; stop the command after reviewing \
             the preview instead"
        }
        ("sync", "-L") => {
            "the sync request has no local-only selector; name workspace paths or use the \
             workspace view as the operand"
        }
        ("sync", "-N") => {
            "the sync request has no field for suppressing the have-record update; use -n to \
             preview without writing"
        }
        ("sync", "-E") => {
            "the sync request has no field for the alternate comparison this option names; \
             use -f to refresh the named files"
        }
        ("sync", "--sync-time") => {
            "the server records its own sync time; the request has no client-supplied time field"
        }
        ("submit", "-f") => {
            "the submit request has no submit-unchanged selector; the server decides from the \
             open file actions"
        }
        ("submit", "-e") => {
            "this client does not open an editor for the submit description; pass -d TEXT"
        }
        ("submit", "-K") => {
            "the submit protocol releases the submitted files and has no retain-lock field"
        }
        ("submit", "-So") | ("submit", "-Sx") => {
            "the submit request has no per-command submit-option override; the workspace \
             submit options are already fixed for the session"
        }
        ("submit", "--noretransfer") => {
            "the submit protocol has no retransfer-suppression field; the client sends the \
             selected file bodies"
        }
        ("changes", "-L") => {
            "the changes reply has no second long format; use -l for full descriptions"
        }
        ("changes", "-e") => {
            "the changes reply has no expiry field; remove -e"
        }
        ("changes", "-f") => {
            "the changes reply has no force mode; remove -f"
        }
        ("changes", "-i") => {
            "the server matches change fields case-sensitively and has no case-folding field"
        }
        ("changes", "-r") => {
            "the changes reply is always newest first; the protocol has no reverse-order field"
        }
        ("changes", "-t") => {
            "the changes reply has no time-window filter field; use the date in the output to \
             select records"
        }
        ("describe", "-O") => {
            "this client has no output-file redirection for describe; redirect standard output"
        }
        ("describe", "-S") => {
            "the describe reply is ordered by depot path and has no sort selector"
        }
        ("describe", "-a") => {
            "the describe reply has no alternate-content selector; use -d for differences"
        }
        ("describe", "-m") => {
            "the describe reply has no affected-file count limit field"
        }
        ("trust", "-i") => {
            "this client learns a fingerprint only from a live TLS handshake; there is no \
             import source. Review the fingerprint and use -y to pin it"
        }
        ("trust", "-n") => {
            "there is no explicit do-not-trust action; leaving out -y never adds a pin"
        }
        ("trust", "-r") => {
            "this client has one removal mode; use -d to remove the pin"
        }
        ("trust", "-f") => {
            "this client does not read a fingerprint from a file; pin the live certificate \
             with -y"
        }
        ("passwd", "-O") => {
            "the server prompts for the new password and the request has no old-password \
             field; passing secrets on the command line is refused"
        }
        ("passwd", "-P") => {
            "the server prompts for the new password; passing it as an argument would expose \
             it in process listings"
        }
        ("reconcile", "-w") => {
            "the reconcile reply has no preview-only-adds mode; use -n to preview every action"
        }
        ("reconcile", "-e") => {
            "the reconcile reply reports every tracked edit; the request has no edit-only filter"
        }
        ("reconcile", "-d") => {
            "the reconcile reply reports missing files as deletes; the request has no \
             delete-only filter"
        }
        ("reconcile", "-l") => {
            "the reconcile reply has no local-file listing mode"
        }
        ("reconcile", "-m") => {
            "the reconcile request has no modification-time tolerance field"
        }
        ("reconcile", "-k") => {
            "the reconcile request has no keep-open selector"
        }
        ("reconcile", "-c") => {
            "the reconcile request has no target-changelist field; reopen the files after \
             reconcile"
        }
        ("reconcile", "-t") => {
            "the reconcile request has no test mode; use -n to preview"
        }
        ("reconcile", "-I") => {
            "the reconcile request has no ignore-case selector"
        }
        ("reconcile", "-K") => {
            "the reconcile request has no keep-local selector"
        }
        ("reconcile", "-M") => {
            "the reconcile request has no mod-time comparison selector"
        }
        ("reconcile", "-a") => {
            "the reconcile reply reports both adds and edits; the request has no add-only filter"
        }
        ("reconcile", "-f") => {
            "the reconcile request has no force mode; use -n to review the proposed actions"
        }
        ("shelve", "-p") => {
            "the shelve request has no separate promote mode; -c selects the changelist and \
             -g promotes an existing shelf globally"
        }
        ("shelve", "-r") => {
            "the shelve request has no replace mode; shelving the same changelist replaces its \
             shelf contents"
        }
        ("shelve", "-s") => {
            "the shelve request has no single-file replacement mode; name the files as operands"
        }
        ("shelve", "-Af") => {
            "the shelve request has no archive-force mode"
        }
        ("shelve", "-As") => {
            "the shelve request has no archive-submit mode"
        }
        ("unshelve", "-p") => {
            "the unshelve request has no preview mode; the shelf content is copied into the \
             workspace"
        }
        ("unshelve", "-r") => {
            "the unshelve request has no replace-shelf mode"
        }
        ("unshelve", "-Af") => {
            "the unshelve request has no archive-force mode"
        }
        ("unshelve", "-As") => {
            "the unshelve request has no archive-submit mode"
        }
        ("unshelve", "-f") => {
            "unshelve already replaces the workspace copy; the request has no separate force \
             field"
        }
        ("reshelve", "-p") => {
            "the reshelve request has no preview mode; -s names the source and -c the target"
        }
        ("stream", "--obliterate") => {
            "this client has no purge protocol and will not remove stream history; -d deletes a \
             stream through the normal permission and child checks"
        }
        ("stream", "--source-comments") => {
            "the stream specification has no source-comment import field"
        }
        ("stream", "-a") => {
            "the stream reply has no all-streams mode; use streams to list stream names"
        }
        ("stream", "-c") => {
            "the stream specification has no change field"
        }
        ("stream", "-f") => {
            "the stream request has no force mode"
        }
        ("stream", "-n") => {
            "the stream reply has no preview mode; omit -d to read the specification"
        }
        ("stream", "-q") => {
            "the stream reply has no quiet mode"
        }
        ("stream", "-v") => {
            "the stream reply has no per-command verbose mode; use the global -v"
        }
        ("stream", "-y") => {
            "the stream request has no automatic-confirmation mode; deletion follows the \
             existing permission rules"
        }
        ("dirs", "--streamviews") => {
            "the dirs reply returns depot directories only and has no stream-view row type"
        }
        ("files", "--streamviews") => {
            "the files reply returns depot files only and has no stream-view row type"
        }
        ("have", "--graph-only") => {
            "the have reply has no graph-only content field; use graph for graph history"
        }
        _ => "the request has no field for this option",
    };
    format!("{command} {flag} is not supported: {reason} (#514)")
}

fn validate_command_options(command: &str, args: &[String]) -> Result<(), String> {
    let Some(specs) = command_option_specs(command) else {
        return Ok(());
    };
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--" {
            break;
        }
        if let Some((spec, inline)) = match_option(specs, arg) {
            if spec.refused {
                return Err(refusal_reason(command, spec.flag));
            }
            if spec.value && !inline {
                index += 1;
            }
            index += 1;
            continue;
        }
        if let Some(flag) = clustered_refusal(specs, arg) {
            return Err(refusal_reason(command, flag));
        }
        index += 1;
    }
    Ok(())
}

/// Raw-content commands cannot be represented as marshalled records without
/// changing the payload. Refuse them rather than emit a dictionary that drops
/// or mangles the content.
fn marshalled_supported(command: &str) -> bool {
    !matches!(
        command,
        "print" | "diff" | "diff2" | "annotate" | "blame" | "grep" | "graph"
    )
}

fn read_argument_file(path: &str) -> Result<Vec<String>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("read argument file '{path}': {error}"))?;
    let arguments: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    Ok(arguments)
}

fn batch_arguments(arguments: &[String], size: usize) -> Vec<Vec<String>> {
    arguments.chunks(size).map(|chunk| chunk.to_vec()).collect()
}

/// Write a specification or raw payload after the session ends. Machine
/// formats wrap the payload in one record; the default path is unchanged.
fn write_outcome(
    out: &mut impl Write,
    output: OutputOptions,
    func: &str,
    data: &str,
) {
    if output.is_machine() {
        let record = if emits_spec(func) {
            Record::spec(data)
        } else {
            Record::data(data.as_bytes())
        };
        let _ = out.write_all(&output::render(output.format, &record));
        let _ = out.flush();
    } else if output.message_tags {
        let tag = if emits_spec(func) { "spec" } else { "data" };
        write_prefixed_lines(out, tag, data);
        let _ = out.flush();
    } else {
        // A specification form ends with one blank line. Raw
        // `client-OutputData` (graph cat-file content) is file content and
        // keeps its exact bytes.
        write_output(out, func, data);
    }
}

#[allow(clippy::too_many_arguments)]
fn run_one(
    opts: &Options,
    command: &str,
    func: &str,
    cmd_args: &[String],
    base: &Config,
    proxy: Option<&ProxyConfig>,
    input_spec: Option<String>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> Result<u8, String> {
    // `move`/`rename` are the only commands where the CLI also has to change
    // the workspace after the server accepts the command. Parse first so bad
    // arguments fail before a connection is opened.
    let move_command = if matches!(command, "move" | "rename") {
        Some(parse_move_command(cmd_args)?)
    } else {
        None
    };
    // Send the operands plus the move options the server needs. Option values
    // such as a changelist number or filetype are never mistaken for paths.
    let mut server_args: Vec<String> = match &move_command {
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
        None => cmd_args.to_vec(),
    };

    // `print -o <file>` and the byte window are client-side controls. Keep the
    // operand list the server understands, and remember the destination and
    // range for the transfer.
    let (print_output, print_range) = if command == "print" {
        let (args, output, range) = parse_print_output(&server_args)?;
        server_args = args;
        (
            output.map(|path| session_local_path(&base.cwd, &path)),
            range,
        )
    } else {
        (None, None)
    };

    // An explicit add still has to respect the workspace ignore files. Skip the
    // ignored operands before connecting, and stay silent when nothing else was
    // asked for rather than opening a session with no path.
    if command == "add" {
        let filtered = filter_add_arguments(&server_args, &base.ignore_rules, err);
        if !filtered.skipped.is_empty() && !filtered.kept_path {
            return Ok(0);
        }
        server_args = filtered.args;
    }

    if command == "repo" {
        if let Some(error) = repo_validation_error(&server_args, input_spec.as_deref()) {
            return Err(error);
        }
    }

    let mut cfg = base.clone();
    cfg.input_spec = input_spec;
    cfg.print_output = print_output;
    cfg.print_range = print_range;

    let outcome = {
        let mut ui = CliUi::new(&mut *out, &mut *err, opts.output.message_tags);
        Session::open_with_proxy(&cfg, &mut ui, proxy)?
            .with_output(opts.output)
            .run(func, &server_args)?
    };
    if let Some(data) = outcome.spec {
        write_outcome(out, opts.output, func, &data);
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
                report_error(
                    opts.output,
                    err,
                    &format!(
                        "the depot move succeeded, but the workspace file was not moved: {error}"
                    ),
                );
                report_error(
                    opts.output,
                    err,
                    "the move remains pending on the server and was not rolled back; move the \
                     file manually or revert the move before submitting.",
                );
                exit = 1;
            }
        }
    }
    Ok(exit)
}

#[derive(Debug, Default)]
struct Options {
    port: String,
    port_cli: bool,
    user: Option<String>,
    client: Option<String>,
    cwd: Option<String>,
    password: Option<String>,
    insecure: bool,
    ca_file: Option<String>,
    proxy: Option<String>,
    ticket_store: Option<String>,
    verbose: bool,
    help: bool,
    version: bool,
    output: OutputOptions,
    /// `-x FILE`: command arguments come from this file instead of the line.
    xargs: Option<String>,
    /// `-b N`: arguments per command invocation when `-x` is used.
    batch_size: Option<usize>,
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
        if arg == "--" {
            i += 1;
            break;
        }
        if let Some(long) = arg.strip_prefix("--") {
            let (name, inline) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value.to_string())),
                None => (long, None),
            };
            match name {
                "port" => {
                    opts.port = option_value(argv, &mut i, "--port", inline)?;
                    opts.port_cli = true;
                }
                "user" => opts.user = Some(option_value(argv, &mut i, "--user", inline)?),
                "client" => opts.client = Some(option_value(argv, &mut i, "--client", inline)?),
                "cwd" => opts.cwd = Some(option_value(argv, &mut i, "--cwd", inline)?),
                "charset" => {
                    let value = option_value(argv, &mut i, "--charset", inline)?;
                    validate_charset_value("--charset", &value)?;
                }
                "command-charset" => {
                    let value =
                        option_value(argv, &mut i, "--command-charset", inline)?;
                    validate_charset_value("--command-charset", &value)?;
                }
                "password" => {
                    opts.password = Some(option_value(argv, &mut i, "--password", inline)?)
                }
                "insecure" => {
                    require_no_value("--insecure", &inline)?;
                    opts.insecure = true;
                }
                "ca-file" => {
                    opts.ca_file = Some(option_value(argv, &mut i, "--ca-file", inline)?)
                }
                "proxy" => {
                    opts.proxy = Some(option_value(argv, &mut i, "--proxy", inline)?)
                }
                "ticket-store" => {
                    opts.ticket_store = Some(option_value(argv, &mut i, "--ticket-store", inline)?)
                }
                "verbose" => {
                    require_no_value("--verbose", &inline)?;
                    opts.verbose = true;
                }
                "json" => {
                    require_no_value("--json", &inline)?;
                    set_output_format(&mut opts, Format::Json, "--json")?;
                }
                "marshalled" => {
                    require_no_value("--marshalled", &inline)?;
                    set_output_format(&mut opts, Format::Marshalled, "--marshalled")?;
                }
                "tagged" | "tag" => {
                    require_no_value("--tagged", &inline)?;
                    set_output_format(&mut opts, Format::Tagged, "--tagged")?;
                }
                "message-tags" => {
                    require_no_value("--message-tags", &inline)?;
                    opts.output.message_tags = true;
                }
                "progress" => {
                    require_no_value("--progress", &inline)?;
                    opts.output.progress = true;
                }
                "xargs" | "args-file" => {
                    opts.xargs = Some(option_value(argv, &mut i, "--xargs", inline)?);
                }
                "batch-size" => {
                    let value = option_value(argv, &mut i, "--batch-size", inline)?;
                    opts.batch_size = Some(parse_batch_size(&value, "--batch-size")?);
                }
                "help" => {
                    require_no_value("--help", &inline)?;
                    opts.help = true;
                }
                "version" => {
                    require_no_value("--version", &inline)?;
                    opts.version = true;
                }
                _ => {
                    return Err(unknown_global_option(arg));
                }
            }
            i += 1;
            continue;
        }
        if arg.starts_with('-') && arg.len() > 1 {
            // Short options may be clustered, and a value-taking option takes
            // the rest of the cluster or the next argument: -vp1666 is the
            // same as -v -p 1666.
            let chars: Vec<char> = arg[1..].chars().collect();
            let mut j = 0;
            while j < chars.len() {
                match chars[j] {
                    'p' | 'u' | 'c' | 'd' | 'P' | 'x' | 'b' | 'C' | 'Q' => {
                        let rest: String = chars[j + 1..].iter().collect();
                        let inline = if rest.is_empty() { None } else { Some(rest) };
                        let flag = format!("-{}", chars[j]);
                        let value = option_value(argv, &mut i, &flag, inline)?;
                        match chars[j] {
                            'p' => {
                                opts.port = value;
                                opts.port_cli = true;
                            }
                            'u' => opts.user = Some(value),
                            'c' => opts.client = Some(value),
                            'd' => opts.cwd = Some(value),
                            'P' => opts.password = Some(value),
                            'x' => opts.xargs = Some(value),
                            'b' => opts.batch_size = Some(parse_batch_size(&value, "-b")?),
                            'C' => validate_charset_value("-C", &value)?,
                            'Q' => validate_charset_value("-Q", &value)?,
                            _ => unreachable!(),
                        }
                        break;
                    }
                    'M' => {
                        let rest: String = chars[j + 1..].iter().collect();
                        if rest != "j" {
                            return Err(if rest.is_empty() {
                                "option -M needs a format (for example -Mj)".to_string()
                            } else {
                                format!("unknown -M format '-M{rest}' (the supported form is -Mj)")
                            });
                        }
                        set_output_format(&mut opts, Format::Json, "-Mj")?;
                        break;
                    }
                    'G' => set_output_format(&mut opts, Format::Marshalled, "-G")?,
                    'z' => set_output_format(&mut opts, Format::Tagged, "-z")?,
                    's' => opts.output.message_tags = true,
                    'I' => opts.output.progress = true,
                    'k' => opts.insecure = true,
                    'v' => opts.verbose = true,
                    'h' => opts.help = true,
                    'V' => opts.version = true,
                    other => {
                        if chars.len() == 1 {
                            return Err(unknown_global_option(arg));
                        }
                        return Err(format!(
                            "unknown global option '-{other}' in '{arg}' (put command options after the command)"
                        ));
                    }
                }
                j += 1;
            }
            i += 1;
            continue;
        }
        break;
    }

    if i >= argv.len() {
        return Ok((opts, None, Vec::new()));
    }
    let command = argv[i].clone();
    i += 1;
    Ok((opts, Some(command), argv[i..].to_vec()))
}

/// Read an option value from an inline long form, the rest of a short cluster,
/// or the next argument. The hint names the single-letter form so a clustered
/// error still says which option is short of a value.
fn option_value(
    argv: &[String],
    i: &mut usize,
    flag: &str,
    inline: Option<String>,
) -> Result<String, String> {
    if let Some(value) = inline {
        return Ok(value);
    }
    *i += 1;
    argv.get(*i)
        .cloned()
        .ok_or_else(|| format!("option {flag} needs a value"))
}

fn require_no_value(flag: &str, inline: &Option<String>) -> Result<(), String> {
    if inline.is_some() {
        return Err(format!("option {flag} does not take a value"));
    }
    Ok(())
}

fn set_output_format(opts: &mut Options, format: Format, flag: &str) -> Result<(), String> {
    if opts.output.format != Format::Human && opts.output.format != format {
        return Err(format!(
            "choose one output format: -Mj, -G or -z (conflict at {flag})"
        ));
    }
    opts.output.format = format;
    Ok(())
}

fn parse_batch_size(value: &str, flag: &str) -> Result<usize, String> {
    match value.parse::<usize>() {
        Ok(size) if size > 0 => Ok(size),
        _ => Err(format!("option {flag} needs a positive batch size")),
    }
}

fn unknown_global_option(arg: &str) -> String {
    format!("unknown global option '{arg}' (put command options after the command)")
}

/// True for the UTF-8 spellings the fixed-encoding core can honor. The wire
/// negotiation carries a single marker, so a name is either UTF-8 or it is
/// outside what this client can do.
fn charset_is_utf8(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "utf8" | "utf-8"
    )
}

/// Refuse a charset setting that would require conversion. The same sentence
/// serves `-C`, `-Q`, `P4CHARSET` and `P4COMMANDCHARSET` so the failure is
/// testable and never varies by entry point.
fn unsupported_charset(source: &str, value: &str) -> String {
    format!(
        "{source} '{value}' is not supported: this client always uses UTF-8 \
         (wire charset=1) and does not convert other encodings (#513). Convert \
         the text to UTF-8 before connecting."
    )
}

/// Accept UTF-8 aliases and reject everything else without a fallback.
fn validate_charset_value(source: &str, value: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        return Err(format!(
            "{source} needs a character-set name; UTF-8 is the only supported \
             value (#513)"
        ));
    }
    if charset_is_utf8(value) {
        Ok(())
    } else {
        Err(unsupported_charset(source, value.trim()))
    }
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

/// Split client-side `print` controls from the operands sent to the server.
/// `-o` selects a destination and `--offset`/`--size` select a byte window.
/// The range is applied to each printed file body, not to the status line.
fn parse_print_output(
    args: &[String],
) -> Result<(Vec<String>, Option<String>, Option<PrintRange>), String> {
    let mut server = Vec::new();
    let mut output = None;
    let mut offset: Option<u64> = None;
    let mut size: Option<u64> = None;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "-o" {
            index += 1;
            let value = args
                .get(index)
                .ok_or_else(|| "option -o needs a file path".to_string())?;
            output = Some(value.clone());
        } else if let Some(value) = arg.strip_prefix("--offset=") {
            if offset.is_some() {
                return Err("option --offset was given more than once".to_string());
            }
            offset = Some(parse_print_count("--offset", value)?);
        } else if arg == "--offset" {
            if offset.is_some() {
                return Err("option --offset was given more than once".to_string());
            }
            index += 1;
            let value = args
                .get(index)
                .ok_or_else(|| "option --offset needs a byte count".to_string())?;
            offset = Some(parse_print_count("--offset", value)?);
        } else if let Some(value) = arg.strip_prefix("--size=") {
            if size.is_some() {
                return Err("option --size was given more than once".to_string());
            }
            size = Some(parse_print_count("--size", value)?);
        } else if arg == "--size" {
            if size.is_some() {
                return Err("option --size was given more than once".to_string());
            }
            index += 1;
            let value = args
                .get(index)
                .ok_or_else(|| "option --size needs a byte count".to_string())?;
            size = Some(parse_print_count("--size", value)?);
        } else {
            server.push(arg.clone());
        }
        index += 1;
    }
    if (offset.is_some() || size.is_some())
        && server.iter().any(|arg| arg == "-T" || arg.starts_with("-T"))
    {
        return Err(
            "print --offset/--size cannot be combined with -T: -T prints a trait value, \
             not file content"
                .to_string(),
        );
    }
    let range = if offset.is_some() || size.is_some() {
        Some(PrintRange {
            offset: offset.unwrap_or(0),
            size,
        })
    } else {
        None
    };
    Ok((server, output, range))
}

fn parse_print_count(flag: &str, value: &str) -> Result<u64, String> {
    value.parse::<u64>().map_err(|_| {
        format!("option {flag} needs a non-negative byte count, not '{value}'")
    })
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

/// One line of normal command output. Wire errors are returned to
/// `run_and_report`, which writes them to stderr.
fn write_line(out: &mut impl Write, text: &str) {
    let _ = writeln!(out, "{text}");
    let _ = out.flush();
}

/// Write a specification form with exactly one trailing blank line.
fn write_spec(out: &mut impl Write, spec: &str) {
    let body = spec.trim_end_matches('\n');
    let _ = out.write_all(body.as_bytes());
    let _ = out.write_all(b"\n\n");
    let _ = out.flush();
}

/// Write raw content (file bytes, diffs, blob payloads) unchanged.
fn write_text(out: &mut impl Write, data: &[u8]) {
    let _ = out.write_all(data);
    let _ = out.flush();
}

/// True when `client-OutputData` carries a specification form for this wire
/// command. Other output-data commands (graph cat-file) carry file content.
fn emits_spec(func: &str) -> bool {
    matches!(
        func,
        "user-client"
            | "user-workspace"
            | "user-user"
            | "user-group"
            | "user-change"
            | "user-label"
            | "user-branch"
            | "user-depot"
            | "user-stream"
            | "user-streamspec"
            | "user-server"
            | "user-repo"
            | "user-job"
            | "user-spec"
            | "user-protect"
            | "user-triggers"
            | "user-typemap"
            | "user-configure"
            | "user-attribute"
    )
}

/// Render one `client-OutputData` payload with the trailing-blank rule that
/// belongs to its command.
fn write_output(out: &mut impl Write, func: &str, data: &str) {
    if emits_spec(func) {
        write_spec(out, data);
    } else {
        write_text(out, data.as_bytes());
    }
}

/// Commands served entirely from local files or stores. They are never looked
/// up as wire functions and aliases cannot shadow their names.
fn is_local_utility(command: &str) -> bool {
    matches!(
        command,
        "help" | "version" | "trust" | "aliases" | "ignores" | "set" | "tickets"
    )
}

struct FilteredAdd {
    args: Vec<String>,
    skipped: Vec<String>,
    kept_path: bool,
}

/// Remove ignored path operands from an add command without touching options or
/// their values. Each removed path is named on stderr; the ticket and trust
/// files keep their existing exclusion in the session scan.
fn filter_add_arguments(
    args: &[String],
    rules: &utils::IgnoreRules,
    err: &mut impl Write,
) -> FilteredAdd {
    let mut out = Vec::new();
    let mut skipped = Vec::new();
    let mut kept_path = false;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--" {
            out.push(arg.clone());
            index += 1;
            while index < args.len() {
                let path = &args[index];
                if rules.is_ignored(Path::new(path)) {
                    skipped.push(path.clone());
                } else {
                    out.push(path.clone());
                    kept_path = true;
                }
                index += 1;
            }
            break;
        }
        if arg == "-t" {
            out.push(arg.clone());
            if let Some(value) = args.get(index + 1) {
                out.push(value.clone());
                index += 2;
            } else {
                index += 1;
            }
            continue;
        }
        if arg.starts_with('-') && arg != "-" {
            out.push(arg.clone());
            index += 1;
            continue;
        }
        if rules.is_ignored(Path::new(arg)) {
            skipped.push(arg.clone());
        } else {
            out.push(arg.clone());
            kept_path = true;
        }
        index += 1;
    }
    for path in &skipped {
        let _ = writeln!(
            err,
            "fcc: {path} - ignored by the workspace ignore rules"
        );
    }
    let _ = err.flush();
    FilteredAdd {
        args: out,
        skipped,
        kept_path,
    }
}

fn write_utility_line(opts: &Options, out: &mut impl Write, text: &str) {
    if opts.output.message_tags && !text.is_empty() {
        let _ = writeln!(out, "info: {text}");
    } else {
        let _ = writeln!(out, "{text}");
    }
    let _ = out.flush();
}

fn write_utility_record(opts: &Options, out: &mut impl Write, record: &Record) {
    if opts.output.is_machine() {
        let _ = out.write_all(&output::render(opts.output.format, record));
        let _ = out.flush();
    }
}

fn cmd_aliases(
    opts: &Options,
    settings: &std::collections::BTreeMap<String, String>,
    cwd: &str,
    out: &mut impl Write,
    err: &mut impl Write,
) -> Result<u8, String> {
    let table = utils::AliasTable::load(settings, Path::new(cwd));
    for warning in table.warnings() {
        let _ = writeln!(err, "fcc: {warning}");
    }
    let _ = err.flush();

    if opts.output.is_machine() {
        for (name, expansion) in table.entries() {
            let record = Record::new()
                .field("alias", name)
                .field("expansion", expansion.join(" "));
            write_utility_record(opts, out, &record);
        }
    } else if table.is_empty() {
        match table.path() {
            Some(path) => write_utility_line(
                opts,
                out,
                &format!("No aliases defined in {}.", path.display()),
            ),
            None => write_utility_line(opts, out, "No alias file is configured."),
        }
    } else {
        for (name, expansion) in table.entries() {
            write_utility_line(opts, out, &format!("{name} = {}", expansion.join(" ")));
        }
    }
    Ok(0)
}

fn cmd_ignores(
    opts: &Options,
    settings: &std::collections::BTreeMap<String, String>,
    cwd: &str,
    out: &mut impl Write,
    err: &mut impl Write,
) -> Result<u8, String> {
    let rules = utils::IgnoreRules::load(settings, Path::new(cwd));
    for warning in rules.warnings() {
        let _ = writeln!(err, "fcc: {warning}");
    }
    let _ = err.flush();

    if opts.output.is_machine() {
        for rule in rules.rules() {
            let record = Record::new()
                .field("pattern", rule.display_pattern())
                .field("source", rule.source().display().to_string())
                .field("line", rule.line().to_string())
                .field("negated", if rule.negated() { "1" } else { "0" });
            write_utility_record(opts, out, &record);
        }
    } else if rules.is_empty() {
        write_utility_line(opts, out, "No ignore rules apply to this directory.");
    } else {
        for rule in rules.rules() {
            let marker = if rule.negated() { "!" } else { "" };
            write_utility_line(
                opts,
                out,
                &format!(
                    "{marker}{}\t{}:{}",
                    rule.display_pattern(),
                    rule.source().display(),
                    rule.line()
                ),
            );
        }
    }
    Ok(0)
}

fn client_variables(
    opts: &Options,
    settings: &std::collections::BTreeMap<String, String>,
    cwd: &str,
) -> Vec<utils::VariableRow> {
    const NAMES: &[&str] = &[
        "P4PORT",
        "P4USER",
        "P4CLIENT",
        "P4PASSWD",
        "P4TICKETS",
        "P4CONFIG",
        "P4ENVIRO",
        "P4ALIASES",
        "P4IGNORE",
        "P4TRUST",
        "FORCECRAFT_TICKET_STORE",
        "FORCECRAFT_TRUST",
        "FORCECRAFT_CA_FILE",
        "FORCECRAFT_PROXY",
    ];

    let aliases = utils::AliasTable::load(settings, Path::new(cwd));
    let aliases_default = aliases
        .path()
        .map(|path| path.display().to_string());
    let ignores = utils::IgnoreRules::load(settings, Path::new(cwd));
    let ignores_default = if ignores.files().is_empty() {
        None
    } else {
        let separator = if cfg!(windows) { ';' } else { ':' };
        Some(
            ignores
                .files()
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(&separator.to_string()),
        )
    };

    NAMES
        .iter()
        .map(|name| {
            let name: &'static str = *name;
            let override_value = match name {
                "P4PORT" if opts.port_cli => Some(opts.port.clone()),
                "P4USER" => opts.user.clone(),
                "P4CLIENT" => opts.client.clone(),
                "P4PASSWD" => opts.password.clone(),
                "FORCECRAFT_CA_FILE" => opts.ca_file.clone(),
                "FORCECRAFT_PROXY" => opts.proxy.clone(),
                "FORCECRAFT_TICKET_STORE" => opts.ticket_store.clone(),
                _ => None,
            };
            let default = match name {
                "P4PORT" => Some("localhost:1666".to_string()),
                "P4USER" => Some(default_user()),
                "P4CLIENT" => Some(net::hostname()),
                "P4TICKETS" => Some(net::tickets_path().display().to_string()),
                "P4TRUST" | "FORCECRAFT_TRUST" => {
                    Some(net::trust_path().display().to_string())
                }
                "P4ALIASES" => aliases_default.clone(),
                "P4IGNORE" => ignores_default.clone(),
                "FORCECRAFT_TICKET_STORE" => Some("file".to_string()),
                _ => None,
            };
            utils::variable_row(
                name,
                override_value,
                config::env_p4(name),
                settings,
                default,
            )
        })
        .collect()
}

fn cmd_set(
    opts: &Options,
    settings: &std::collections::BTreeMap<String, String>,
    cwd: &str,
    args: &[String],
    out: &mut impl Write,
    err: &mut impl Write,
) -> Result<u8, String> {
    let store = utils::settings_store_path(settings, Path::new(cwd));
    let mut action: Option<(String, Option<String>)> = None;

    match args {
        [] => {}
        [flag, name] if flag == "-u" || flag == "--unset" => {
            action = Some((name.clone(), None));
        }
        [one] if one.contains('=') => {
            let (name, value) = one.split_once('=').unwrap();
            action = Some((name.to_string(), Some(value.to_string())));
        }
        [name, value] => {
            action = Some((name.clone(), Some(value.clone())));
        }
        [name] => {
            return Err(format!(
                "set {name} needs a value; use `fcc set -u {name}` to remove it"
            ))
        }
        _ => return Err("usage: fcc set [NAME[=VALUE] | -u NAME]".to_string()),
    }

    if let Some((name, value)) = action {
        utils::update_setting(&store, &name, value.as_deref())?;
        if opts.output.is_machine() {
            let record = Record::new()
                .field("recordType", "setting")
                .field("variable", name.as_str())
                .field(
                    "action",
                    if value.is_some() { "set" } else { "unset" },
                )
                .field("source", "settings");
            write_utility_record(opts, out, &record);
        } else if value.is_some() {
            write_utility_line(opts, out, &format!("Set {name}."));
        } else {
            write_utility_line(opts, out, &format!("Unset {name}."));
        }
        return Ok(0);
    }

    let rows = client_variables(opts, settings, cwd);
    if opts.output.is_machine() {
        for row in &rows {
            let record = Record::new()
                .field("variable", row.name)
                .field("value", row.display_value().unwrap_or_default())
                .field("source", row.source)
                .field("secret", if row.secret { "1" } else { "0" });
            write_utility_record(opts, out, &record);
        }
    } else {
        for row in &rows {
            match row.display_value() {
                Some(value) => write_utility_line(
                    opts,
                    out,
                    &format!("{}={} ({})", row.name, value, row.source),
                ),
                None => write_utility_line(opts, out, &format!("{} (unset)", row.name)),
            }
        }
    }
    let _ = err.flush();
    Ok(0)
}

fn cmd_tickets(
    opts: &Options,
    user: &str,
    path: &Path,
    mode: net::TicketStoreMode,
    args: &[String],
    out: &mut impl Write,
    err: &mut impl Write,
) -> Result<u8, String> {
    let mut all = false;
    for arg in args {
        match arg.as_str() {
            "-a" | "--all" => all = true,
            other => {
                return Err(format!(
                    "tickets does not take '{other}'; use -a to include every user"
                ))
            }
        }
    }

    let store = net::TicketStore::load_mode(path, mode);
    if let Some(note) = store.fallback_notice() {
        let _ = writeln!(err, "fcc: {note}");
        let _ = err.flush();
    }
    let rows = utils::ticket_rows(&store, if all { None } else { Some(user) });
    let now = utils::now();

    if opts.output.is_machine() {
        for row in &rows {
            let expires = row.expires.map(utils::format_epoch).unwrap_or_default();
            let epoch = row
                .expires
                .map(|value| value.to_string())
                .unwrap_or_default();
            let record = Record::new()
                .field("server", row.server.as_str())
                .field("user", row.user.as_str())
                .field("expires", expires)
                .field("expiresEpoch", epoch)
                .field("store", row.store);
            write_utility_record(opts, out, &record);
        }
    } else if rows.is_empty() {
        let subject = if all { String::new() } else { format!(" for {user}") };
        write_utility_line(opts, out, &format!("No tickets stored{subject}."));
    } else {
        for row in &rows {
            let expiry = match row.expires {
                Some(value) => format!(
                    "{} ({})",
                    utils::format_epoch(value),
                    utils::relative_expiry(value, now)
                ),
                None => "unknown".to_string(),
            };
            write_utility_line(
                opts,
                out,
                &format!(
                    "{} {} expires {} [{}]",
                    row.server, row.user, expiry, row.store
                ),
            );
        }
    }
    Ok(0)
}

fn cmd_trust(
    port: &str,
    trust: &Path,
    args: &[String],
    proxy: Option<&ProxyConfig>,
    out: &mut impl Write,
) -> Result<u8, String> {
    validate_command_options("trust", args)?;
    let addr = ServerAddr::parse(port)?;
    let store = TrustStore::load_from(trust);

    if args.iter().any(|a| a == "-l" || a == "--list") {
        for (key, fp) in store.entries() {
            write_line(out, &format!("{key} {fp}"));
        }
        return Ok(0);
    }
    if args.iter().any(|a| a == "-d" || a == "--delete") {
        let mut store = store;
        if store.remove(&addr.key()) {
            write_line(out, &format!("Removed trust for {}.", addr.key()));
        } else {
            write_line(out, &format!("No trust entry for {}.", addr.key()));
        }
        return Ok(0);
    }

    if !addr.tls {
        return Err(format!(
            "{} is not a TLS address; add the ssl: prefix (ssl:host:port)",
            addr.key()
        ));
    }
    let link = net::connect_with_proxy(&addr, net::TrustPolicy::AcceptAny, None, proxy)?;
    let Some(cert) = link.cert else {
        return Err("the server did not present a certificate".to_string());
    };
    let fp = net::fingerprint(&cert);
    write_line(out, "The fingerprint of the server certificate is:");
    write_line(out, &fp);
    if args.iter().any(|a| a == "-y" || a == "--yes") {
        let mut store = store;
        store.set(&addr.key(), &fp)?;
        write_line(out, &format!("Trusted {}.", addr.key()));
    } else {
        write_line(out, "");
        write_line(out, "To trust this server, run: fcc trust -y");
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

/// Repository commands the server cannot serve. They are rejected before a
/// connection so the reason is about the product, not a misleading network or
/// configuration failure. There is deliberately no local fallback: a faked
/// clone or fetch would leave a workspace that only looks synchronized.
fn unsupported_dvcs_reason(command: &str) -> Option<&'static str> {
    match command {
        "init" => Some(
            "init is not supported: the server can create a bare repository with \
             `fcc repo -i`, but it has no command that builds a local worktree and \
             workspace for it",
        ),
        "clone" => Some(
            "clone is not supported: the server exposes repository administration and \
             read-only graph queries, and no command copies a repository and its \
             history into a workspace",
        ),
        "fetch" => Some(
            "fetch is not supported: the server has no Git fetch service, so there is no \
             remote connection, ref negotiation or object transfer to run",
        ),
        "remote" => Some(
            "remote is not supported: the client has no remote store, endpoint resolver or \
             transport, so a named record would describe a destination that cannot be \
             contacted",
        ),
        "remotes" => Some(
            "remotes is not supported: the client has no remote store, so there are no \
             remote records to list",
        ),
        "zip" => Some(
            "zip is not supported: no repository package format or offline transport exists, \
             so no archive can be produced",
        ),
        "unzip" => Some(
            "unzip is not supported: no repository package format, manifest reader or offline \
             transport exists, so an archive cannot be verified or installed",
        ),
        _ => None,
    }
}

/// A remote record is client-side configuration: a name, an address, a
/// repository path and an optional branch. No store exists yet, so this parser
/// only proves whether a supplied form could be stored safely. It never writes
/// or returns a value to persist.
#[derive(Debug)]
struct RemoteRecord {
    name: String,
    address: String,
    repo: String,
    branch: Option<String>,
}

fn valid_remote_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphanumeric())
        && name.len() <= 64
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn credential_like_field(field: &str) -> bool {
    matches!(
        field.to_ascii_lowercase().as_str(),
        "password"
            | "passwd"
            | "token"
            | "secret"
            | "private-key"
            | "privatekey"
            | "credential"
            | "credentials"
    )
}

fn parse_remote_record(spec: &str) -> Result<RemoteRecord, String> {
    let mut name: Option<String> = None;
    let mut address: Option<String> = None;
    let mut repo: Option<String> = None;
    let mut branch: Option<String> = None;

    for (index, raw) in spec.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((field, value)) = line.split_once(':') else {
            return Err(format!("line {} is not a 'Field: value' record", index + 1));
        };
        let field = field.trim();
        let value = value.trim();
        if value.is_empty() {
            return Err(format!("{field}: must not be empty"));
        }
        let slot = match field {
            "Remote" => &mut name,
            "Address" => &mut address,
            "Repo" => &mut repo,
            "Branch" => &mut branch,
            other if credential_like_field(other) => {
                return Err(format!(
                    "field '{other}' would store a credential; a remote record carries no \
                     password, token or key"
                ))
            }
            other => {
                return Err(format!(
                    "unknown field '{other}'; expected Remote, Address, Repo and optional Branch"
                ))
            }
        };
        if slot.replace(value.to_string()).is_some() {
            return Err(format!("field '{field}' appears more than once"));
        }
    }

    let name = name.ok_or("missing the Remote: field")?;
    let address = address.ok_or("missing the Address: field")?;
    let repo = repo.ok_or("missing the Repo: field")?;

    if !valid_remote_name(&name) {
        return Err(format!(
            "invalid remote name '{name}'; use letters, digits, dot, underscore or hyphen, \
             starting with a letter or digit"
        ));
    }
    if address.contains('@') {
        return Err(format!(
            "address '{address}' embeds user information; a remote record carries no \
             credentials"
        ));
    }
    ServerAddr::parse(&address).map_err(|error| format!("invalid Address: {error}"))?;
    if !valid_repo_name(&repo) {
        return Err(format!(
            "invalid Repo '{repo}'; use a // depot path with at least two components, such as \
             //depot/repo/name"
        ));
    }
    if let Some(branch) = &branch {
        if !branch.starts_with("refs/") || branch.chars().any(char::is_whitespace) {
            return Err(format!(
                "invalid Branch '{branch}'; use a full ref name such as refs/heads/main"
            ));
        }
    }

    Ok(RemoteRecord {
        name,
        address,
        repo,
        branch,
    })
}

fn remote_detail(args: &[String], spec: Option<&str>) -> String {
    if let Some(spec) = spec {
        return match parse_remote_record(spec) {
            Ok(record) => {
                let branch = record
                    .branch
                    .as_deref()
                    .map(|branch| format!(" with default branch '{branch}'"))
                    .unwrap_or_default();
                format!(
                    "the supplied record is well formed for remote '{}' at '{}' and repository \
                     '{}'{} but nothing was stored",
                    record.name, record.address, record.repo, branch
                )
            }
            Err(error) => {
                format!("the supplied record is invalid: {error}; nothing was stored")
            }
        };
    }
    let Some(name) = repo_positional_arg(args) else {
        return "no remote name or specification was supplied and no record was read or \
                written"
            .to_string();
    };
    if valid_remote_name(name) {
        format!("remote '{name}' was not read or written and no record was changed")
    } else {
        format!(
            "remote name '{name}' is invalid: use letters, digits, dot, underscore or hyphen, \
             starting with a letter or digit; no record was read or written"
        )
    }
}

fn package_requirements() -> &'static str {
    "a future implementation needs a versioned manifest (format version, repository name, \
     refs with object ids, default branch, object count, byte count and a SHA-256 digest over \
     a pack), a pack writer and reader, object-closure verification, conflict rules that \
     accept only an empty target or a fast-forward, an archive layout confirmed by a \
     round-trip compatibility test, and a contract that excludes credentials, absolute \
     server paths, configuration and hooks"
}

fn zip_detail(args: &[String]) -> String {
    let requirements = package_requirements();
    match repo_positional_arg(args) {
        Some(path) => format!("{requirements}; no package was written to '{path}'"),
        None => format!("{requirements}; no package file was created"),
    }
}

fn unzip_detail(args: &[String]) -> String {
    let requirements = package_requirements();
    match repo_positional_arg(args) {
        Some(path) => {
            format!("{requirements}; no local target was created or changed at '{path}'")
        }
        None => format!("{requirements}; no local target was created or changed"),
    }
}

/// Add the caller's arguments to the fixed reason so a missing or supplied
/// remote is named accurately instead of producing a generic refusal.
fn unsupported_dvcs_message(
    command: &str,
    args: &[String],
    remote_spec: Option<&str>,
) -> Option<String> {
    let reason = unsupported_dvcs_reason(command)?;
    let target = args
        .iter()
        .find(|arg| !arg.starts_with('-'))
        .map(String::as_str);
    let detail = match command {
        "clone" => match target {
            Some(source) => format!("cannot copy '{source}'"),
            None => "no source was supplied because the operation is unavailable".to_string(),
        },
        "fetch" => match target {
            Some(remote) => format!("remote '{remote}' was not contacted"),
            None => "no remote was supplied and no default remote exists".to_string(),
        },
        "remote" => remote_detail(args, remote_spec),
        "remotes" => "no records were read, written or created".to_string(),
        "zip" => zip_detail(args),
        "unzip" => unzip_detail(args),
        _ => "no local workspace was created or changed".to_string(),
    };
    Some(format!(
        "{reason}; {detail}; supported commands: repo, repos, graph"
    ))
}

/// Repository names use the server's rule: a `//` depot path with at least two
/// safe components. Validating here catches a typo before a connection and
/// keeps the error independent of the server's wording.
fn valid_repo_name(name: &str) -> bool {
    if !name.starts_with("//") {
        return false;
    }
    let rest = name.trim_start_matches('/');
    let components: Vec<&str> = rest.split('/').collect();
    components.len() >= 2
        && components.iter().all(|component| {
            !component.is_empty()
                && *component != "."
                && *component != ".."
                && !component.contains('\\')
                && !component.contains(':')
                && !component.contains('\0')
        })
}

fn validate_repo_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("repository name is required (for example //depot/repo/name)".to_string());
    }
    if !valid_repo_name(name) {
        return Err(format!(
            "invalid repository name '{name}'; use a // depot path with at least two \
             components, such as //depot/repo/name"
        ));
    }
    Ok(())
}

/// The last non-option word is the repository the server will read or delete.
fn repo_positional_arg(args: &[String]) -> Option<&str> {
    args.iter()
        .rev()
        .find(|arg| !arg.starts_with('-'))
        .map(String::as_str)
}

/// The `Repo` field from a repository specification form.
fn repo_spec_name(spec: &str) -> Option<&str> {
    spec.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key.trim() == "Repo").then(|| value.trim())
    })
}

/// Validate the repository operands the client is about to send. `-i` carries
/// its name in the specification body; `-d` and reads carry it on the command
/// line.
fn repo_validation_error(args: &[String], input_spec: Option<&str>) -> Option<String> {
    if args.iter().any(|arg| arg == "-i") {
        return match input_spec.and_then(repo_spec_name) {
            None => Some("repository specification is missing the Repo: field".to_string()),
            Some(name) => validate_repo_name(name).err(),
        };
    }
    let positional = repo_positional_arg(args);
    if positional.is_none() && args.iter().any(|arg| arg == "-d") {
        return Some("repository name is required after -d".to_string());
    }
    positional.and_then(|name| validate_repo_name(name).err())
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
        "mfa" => "user-mfa",
        "streamlog" => "user-streamlog",
        "streamspec" => "user-streamspec",
        "labelsync" => "user-labelsync",
        "flush" => "user-flush",
        "broker" => "user-broker",
        _ => return None,
    };
    Some(func)
}

/// Extra help for the repository surface. The notes name the limit rather
/// than describing a full DVCS workflow that does not exist.
fn dvcs_command_note(topic: &str) -> Option<&'static str> {
    match topic {
        "repo" => Some(
            "Read, save or delete a repository specification. `-o` prints one, `-i` reads \
             a form from stdin and `-d` deletes; saving or deleting requires a super user. \
             A saved repository is a bare Git repository on the server.",
        ),
        "repos" => Some("List repositories; `-e PATTERN` filters by name prefix."),
        "graph" => Some(
            "Read a graph repository without changing it: `graph log -n REPO`, \
             `graph rev-list -n REPO` or `graph cat-file -n REPO SHA`.",
        ),
        "push" => Some(
            "Replicate ForceCraft server state to an edge server configured with \
             FORCECRAFT_EDGE; requires a super user. This is not a Git repository push and \
             does not send graph commits.",
        ),
        "pull" => Some(
            "Pull ForceCraft server state into a replica configured with FORCECRAFT_MASTER; \
             requires a super user. This is not a Git repository pull and does not receive \
             graph commits.",
        ),
        _ => None,
    }
}

/// Per-command option notes. Each documented option is either described as
/// active or refused with the reason the request cannot carry it. The text is
/// original ForceCraft prose.
fn command_option_help(topic: &str) -> Option<&'static str> {
    let text = match topic {
        "print" => {
            "options:\n\
             \x20 -q              omit the revision status line\n\
             \x20 -a              print every revision of the named files\n\
             \x20 -o FILE         write the body to FILE instead of standard output\n\
             \x20 -T TRAIT        print the value of one attribute instead of content\n\
             \x20 --offset N      start each printed body at byte N (client-side)\n\
             \x20 --size N        print at most N bytes of each body (client-side)\n\
             \x20 -A, -K, -U, -m  refused: the print reply has no field for an alternate\n\
             \x20  revision set, a keep-local copy, line-ending conversion\n\
             \x20  or different multi-file framing\n"
        }
        "fstat" => {
            "options:\n\
             \x20 -T FIELDS       keep only the named reply fields; * and suffix* work\n\
             \x20 -O...           include attribute fields selected by the letters\n\
             \x20 -F, -L, -c, -e, -m, -r  refused: the fstat reply has no filetype, local-\n\
             \x20  path, changelist, other-revision, count-limit or reverse-\n\
             \x20  order field\n"
        }
        "sync" => {
            "options:\n\
             \x20 -f              refresh files that already match the target revision\n\
             \x20 -k              keep existing workspace files when the server offers them\n\
             \x20 -n              preview the transfer without writing\n\
             \x20 -q              omit the per-file progress lines\n\
             \x20 -p, -m, -L, -N, -E, --sync-time  refused: the sync request is one ordered\n\
             \x20  stream with no parallel-pool, count-limit, local-only,\n\
             \x20  have-suppression, alternate-comparison or client-time field\n"
        }
        "submit" => {
            "options:\n\
             \x20 -c CHANGE       submit the opens assigned to CHANGE\n\
             \x20 -r              reopen the submitted files after the commit\n\
             \x20 -d TEXT         use TEXT as the changelist description\n\
             \x20 -f, -e, -K, -So, -Sx, --noretransfer  refused: the submit request has no\n\
             \x20  submit-unchanged, editor, retain-lock, submit-option or\n\
             \x20  retransfer-suppression field\n"
        }
        "changes" | "changelists" => {
            "options:\n\
             \x20 -c CLIENT       list changes recorded for CLIENT\n\
             \x20 -l              show the full description for each change\n\
             \x20 -m MAX          stop after MAX changes\n\
             \x20 -s STATUS       select pending, shelved or submitted records\n\
             \x20 -u USER         list changes recorded for USER\n\
             \x20 -L, -e, -f, -i, -r, -t  refused: the changes reply has no second long form,\n\
             \x20  expiry, force, case-folding, reverse-order or time-window\n\
             \x20  field\n"
        }
        "describe" => {
            "options:\n\
             \x20 -s              show only the header and affected files\n\
             \x20 -d              show the differences for each affected file\n\
             \x20 -ds             show a per-file difference summary\n\
             \x20 -O, -S, -a, -m  refused: describe has no output-file, sort, alternate-content\n\
             \x20  or affected-file count limit field\n"
        }
        "trust" => {
            "options:\n\
             \x20 -y, --yes       pin the fingerprint shown for the live certificate\n\
             \x20 -l, --list      list stored pins\n\
             \x20 -d, --delete    remove the pin for the configured server\n\
             \x20 -i, -n, -r, -f  refused: trust learns fingerprints only from a live TLS\n\
             \x20  handshake and has one removal mode; it reads no import\n\
             \x20  file and has no separate no-trust or force action\n"
        }
        "passwd" => {
            "options:\n\
             \x20 -O, -P          refused: the server prompts for the new password, the request\n\
             \x20  has no old-password field, and a command-line secret would\n\
             \x20  be visible to other users\n"
        }
        "reconcile" | "rec" => {
            "options:\n\
             \x20 -n              preview the proposed adds, edits and deletes; write nothing\n\
             \x20 -w, -e, -d, -l, -m, -k, -c, -t, -I, -K, -M, -a, -f  refused: the reconcile\n\
             \x20  request has no mode, filter, tolerance, target-change or\n\
             \x20  case field beyond the preview flag\n"
        }
        "shelve" => {
            "options:\n\
             \x20 -c CHANGE       shelve the opens assigned to CHANGE\n\
             \x20 -d              delete the shelved files for CHANGE\n\
             \x20 -g, --global    promote the shelf so readers of every shelved file may use it\n\
             \x20 -p, -r, -s, -Af, -As  refused: the shelve request has no separate promote,\n\
             \x20  replace, single-file or archive mode beyond -g and -d\n"
        }
        "unshelve" => {
            "options:\n\
             \x20 -s CHANGE       read the shelf stored on CHANGE\n\
             \x20 -c CHANGE       put the restored opens into CHANGE\n\
             \x20 -p, -r, -f, -Af, -As  refused: unshelve always replaces the workspace copy\n\
             \x20  and the request has no preview, replace-shelf or archive\n\
             \x20  field\n"
        }
        "reshelve" => {
            "options:\n\
             \x20 -s CHANGE       copy the shelf stored on CHANGE\n\
             \x20 -c CHANGE       write the copied shelf to CHANGE\n\
             \x20 -p              refused: the reshelve request has no preview mode\n"
        }
        "stream" => {
            "options:\n\
             \x20 -o              print the stream specification\n\
             \x20 -i              read a stream specification from standard input\n\
             \x20 -d              delete the named stream\n\
             \x20 -t TYPE         create a mainline or development stream\n\
             \x20 -P PARENT       name the parent of a development stream\n\
             \x20 --obliterate     refused: there is no purge protocol; -d follows the normal\n\
             \x20  permission and child-stream checks\n\
             \x20 --source-comments  refused: the stream specification has no comment import\n\
             \x20 -a, -c, -f, -n, -q, -v, -y  refused: the stream request has no all-streams,\n\
             \x20  change, force, preview, quiet, per-command verbose or\n\
             \x20  automatic-confirmation field\n"
        }
        "dirs" => {
            "options:\n\
             \x20 --streamviews   refused: the dirs reply returns depot directories only and\n\
             \x20  has no stream-view row type\n"
        }
        "files" => {
            "options:\n\
             \x20 --streamviews   refused: the files reply returns depot files only and has no\n\
             \x20  stream-view row type\n"
        }
        "have" => {
            "options:\n\
             \x20 --graph-only    refused: the have reply has no graph-only content field;\n\
             \x20  use graph for graph history\n"
        }
        _ => return None,
    };
    Some(text)
}

fn help_text(topic: Option<&str>) -> String {
    use std::fmt::Write as _;
    let mut text = String::new();

    if let Some(topic) = topic {
        if topic == "help" {
            let _ = writeln!(text, "usage: fcc help [command]");
            let _ = writeln!(text);
            let _ = writeln!(text, "Show global usage or the usage of one command.");
            return text;
        }
        if topic == "version" {
            let _ = writeln!(text, "usage: fcc [global options] version");
            let _ = writeln!(text);
            let _ = writeln!(text, "Print the client version.");
            return text;
        }
        if topic == "shelve" {
            let _ = writeln!(
                text,
                "usage: fcc [global options] shelve [options] [file ...]"
            );
            let _ = writeln!(text);
            let _ = writeln!(text, "Wire command: user-shelve");
            let _ = writeln!(text);
            let _ = writeln!(
                text,
                "  -c CHANGE       target changelist; required for promotion"
            );
            let _ = writeln!(
                text,
                "  -g, --global    promote the existing shelf in -c CHANGE so other"
            );
            let _ = writeln!(
                text,
                "                  users who can read every shelved file may unshelve it"
            );
            let _ = writeln!(
                text,
                "  -d              delete the shelved files; owner or super user only"
            );
            let _ = writeln!(
                text,
                "  -p, -r, -s, -Af, -As  refused: there is no separate promote, replace,"
            );
            let _ = writeln!(
                text,
                "                  single-file or archive mode beyond -c, -g and -d"
            );
            let _ = writeln!(text);
            let _ = writeln!(
                text,
                "Global shelf promotion is a ForceCraft extension; it is not part of the reference command surface."
            );
            return text;
        }
        if is_local_utility(topic) && !matches!(topic, "help" | "version" | "trust") {
            match topic {
                "aliases" => {
                    let _ = writeln!(text, "usage: fcc aliases");
                    let _ = writeln!(text);
                    let _ = writeln!(
                        text,
                        "List the aliases read from P4ALIASES, a home alias file or the"
                    );
                    let _ = writeln!(
                        text,
                        "working directory. An alias replaces the command word and may add"
                    );
                    let _ = writeln!(
                        text,
                        "arguments; expansion stops with an error when the names form a cycle."
                    );
                }
                "ignores" => {
                    let _ = writeln!(text, "usage: fcc ignores");
                    let _ = writeln!(text);
                    let _ = writeln!(
                        text,
                        "List the ignore patterns that apply here and the file and line that"
                    );
                    let _ = writeln!(
                        text,
                        "supplied each one. Files matching a pattern are left out of add,"
                    );
                    let _ = writeln!(text, "reconcile and status scans.");
                }
                "set" => {
                    let _ = writeln!(text, "usage: fcc set [NAME[=VALUE] | -u NAME]");
                    let _ = writeln!(text);
                    let _ = writeln!(
                        text,
                        "With no argument, list the client variables and whether each came"
                    );
                    let _ = writeln!(
                        text,
                        "from the command line, the environment, a settings file or a built-in"
                    );
                    let _ = writeln!(
                        text,
                        "default. Secret values are always shown as hidden."
                    );
                    let _ = writeln!(text);
                    let _ = writeln!(
                        text,
                        "  -u, --unset NAME   remove NAME from the settings store"
                    );
                    let _ = writeln!(
                        text,
                        "NAME=VALUE or NAME VALUE writes NAME to the P4ENVIRO settings file."
                    );
                }
                "tickets" => {
                    let _ = writeln!(text, "usage: fcc tickets [-a]");
                    let _ = writeln!(text);
                    let _ = writeln!(
                        text,
                        "List the stored tickets for the current user with their server,"
                    );
                    let _ = writeln!(
                        text,
                        "expiry and storage backend. Ticket values are never printed."
                    );
                    let _ = writeln!(text);
                    let _ = writeln!(
                        text,
                        "  -a, --all      include tickets belonging to other users"
                    );
                }
                _ => {}
            }
            return text;
        }
        if let Some(func) = command_func(topic).filter(|_| topic != "mfa") {
            let _ = writeln!(text, "usage: fcc [global options] {topic} [options] [arguments]");
            let _ = writeln!(text);
            let _ = writeln!(text, "Wire command: {func}");
            if let Some(note) = dvcs_command_note(topic) {
                let _ = writeln!(text);
                let _ = writeln!(text, "{note}");
            }
            if let Some(note) = command_option_help(topic) {
                let _ = writeln!(text);
                let _ = write!(text, "{note}");
            }
            let _ = writeln!(text, "Run `fcc help` for global options and the command list.");
            return text;
        }
        if let Some(reason) = unsupported_dvcs_reason(topic) {
            let usage = match topic {
                "remote" => "fcc [global options] remote [-o|-i|-d] [NAME]",
                "remotes" => "fcc [global options] remotes",
                "zip" => "fcc [global options] zip [ARCHIVE]",
                "unzip" => "fcc [global options] unzip [ARCHIVE] [TARGET]",
                _ => "fcc [global options] {topic} [arguments]",
            };
            let _ = writeln!(text, "usage: {usage}");
            let _ = writeln!(text);
            let _ = writeln!(text, "{reason}.");
            let _ = writeln!(text);
            let _ = writeln!(
                text,
                "Supported repository commands: repo, repos, graph."
            );
            let _ = writeln!(text);
            let _ = writeln!(
                text,
                "No connection is opened and no local state is written."
            );
            return text;
        }
        if topic == "trust" {
            let _ = writeln!(text, "usage: fcc [global options] trust [-y] [-l] [-d]");
            let _ = writeln!(text);
            let _ = writeln!(text, "  -y, --yes      accept and pin the server certificate");
            let _ = writeln!(text, "  -l, --list     list pinned certificates");
            let _ = writeln!(text, "  -d, --delete   remove the pin for this server");
            let _ = writeln!(text);
            let _ = writeln!(
                text,
                "  -i, -n, -r, -f  refused: a pin is learned only from the live TLS"
            );
            let _ = writeln!(
                text,
                "                  handshake, and removal has one mode (-d); no import file,"
            );
            let _ = writeln!(
                text,
                "                  explicit no-trust action or force mode exists"
            );
            return text;
        }
        if topic == "mfa" {
            let _ = writeln!(
                text,
                "usage: fcc [global options] mfa [status|enroll|confirm|disable] [-u USER] [-c CODE]"
            );
            let _ = writeln!(text);
            let _ = writeln!(
                text,
                "  status      show whether MFA is enabled and how many recovery codes remain"
            );
            let _ = writeln!(
                text,
                "  enroll      print a new TOTP secret and recovery codes; confirm before it is active"
            );
            let _ = writeln!(
                text,
                "  confirm     activate a pending enrollment with a current TOTP code"
            );
            let _ = writeln!(
                text,
                "  disable     remove MFA; your own account needs -c CODE unless you are a super user"
            );
            let _ = writeln!(text);
            let _ = writeln!(
                text,
                "-u USER names another account and requires a super user. At login, set"
            );
            let _ = writeln!(
                text,
                "FORCECRAFT_MFA_CODE (or FCCMFA) for a non-interactive TOTP answer."
            );
            return text;
        }
    }

    let _ = writeln!(text, "fcc {VERSION} — ForceCraft clean-room client");
    let _ = writeln!(text);
    let _ = writeln!(text, "usage: fcc [global options] <command> [command options] [arguments]");
    let _ = writeln!(text);
    let _ = writeln!(text, "global options (before the command):");
    let _ = writeln!(
        text,
        "  -p, --port ADDR       server as host:port or ssl:host:port (env P4PORT/FCCPORT)"
    );
    let _ = writeln!(text, "  -u, --user NAME       user name (env P4USER/FCCUSER)");
    let _ = writeln!(
        text,
        "  -c, --client NAME     client/workspace name (env P4CLIENT/FCCCLIENT)"
    );
    let _ = writeln!(
        text,
        "  -d, --cwd PATH        working directory sent to the server"
    );
    let _ = writeln!(
        text,
        "  -P, --password PASS   password for login/passwd (env P4PASSWD/FCCPASSWD)"
    );
    let _ = writeln!(
        text,
        "  -C, --charset NAME    only UTF-8; other encodings are refused (#513)"
    );
    let _ = writeln!(
        text,
        "  -Q, --command-charset NAME  same UTF-8-only rule for command text (#513)"
    );
    let _ = writeln!(
        text,
        "      --insecure        accept any TLS certificate (testing only)"
    );
    let _ = writeln!(
        text,
        "      --ca-file PATH    validate the server chain and name against a CA PEM file"
    );
    let _ = writeln!(
        text,
        "      --proxy URL       HTTP CONNECT or SOCKS5 proxy (env FORCECRAFT_PROXY)"
    );
    let _ = writeln!(
        text,
        "      --ticket-store M  ticket storage: file (default) or keyring"
    );
    let _ = writeln!(text, "  -v, --verbose         show wire message names on stderr");
    let _ = writeln!(
        text,
        "  -Mj, --json            one JSON object per output record"
    );
    let _ = writeln!(
        text,
        "  -G, --marshalled       Python-compatible records for record commands"
    );
    let _ = writeln!(
        text,
        "  -z, --tagged           field value lines with a blank record separator"
    );
    let _ = writeln!(
        text,
        "  -s, --message-tags     prefix human lines with info, warning, error or data"
    );
    let _ = writeln!(
        text,
        "  -I, --progress         write transfer progress to stderr"
    );
    let _ = writeln!(
        text,
        "  -x, --xargs FILE       read command arguments from FILE, one per line"
    );
    let _ = writeln!(
        text,
        "  -b, --batch-size N     arguments per command when -x is used (default 1)"
    );
    let _ = writeln!(text, "  -h, --help            this help");
    let _ = writeln!(text, "  -V, --version         client version");
    let _ = writeln!(text);
    let _ = writeln!(text, "common commands:");
    let _ = writeln!(text, "  info                  server and client identity");
    let _ = writeln!(
        text,
        "  login [-s]            obtain a ticket; -s shows ticket status"
    );
    let _ = writeln!(text, "  logout                discard the ticket");
    let _ = writeln!(
        text,
        "  passwd [user]         set a password (super user may set another's)"
    );
    let _ = writeln!(
        text,
        "  mfa [status|enroll|confirm|disable]  manage server MFA and recovery codes"
    );
    let _ = writeln!(
        text,
        "  trust [-y|-l|-d]      pin, list, or remove TLS certificate pins"
    );
    let _ = writeln!(text, "  files [path...]       list depot files; --streamviews is refused");
    let _ = writeln!(text, "  fstat [-T fields] [path...]  stat depot files");
    let _ = writeln!(
        text,
        "  print [-q] [-a] [-T trait] [-o file] [--offset N] [--size N] [path...]"
    );
    let _ = writeln!(text, "  sync [-f] [-k] [-n] [-q] [p]  synchronize the workspace");
    let _ = writeln!(
        text,
        "  add|edit|delete [p]   open files for add/edit/delete"
    );
    let _ = writeln!(text, "  opened [path...]      list open files");
    let _ = writeln!(text, "  submit [-c change] [-r] [-d text]  submit open files");
    let _ = writeln!(text, "  revert [-a] [path...] revert open files");
    let _ = writeln!(
        text,
        "  changes [-c client] [-l] [-m max] [path...]  list changelists"
    );
    let _ = writeln!(
        text,
        "  describe [-s|-d|-ds] change  read one changelist"
    );
    let _ = writeln!(
        text,
        "  where|have|dirs       workspace mapping; --graph-only and --streamviews are refused"
    );
    let _ = writeln!(
        text,
        "  unload|reload         archive/restore a workspace, label or stream"
    );
    let _ = writeln!(text, "  clients|users|depots  server inventory");
    let _ = writeln!(text, "  protects              protection table");
    let _ = writeln!(text);
    let _ = writeln!(text, "spec commands (use -o to print, -i to read stdin):");
    let _ = writeln!(
        text,
        "  client, user, group, change, label, branch, depot, stream,"
    );
    let _ = writeln!(
        text,
        "  server, repo, job, protect, triggers, typemap, configure"
    );
    let _ = writeln!(text);
    let _ = writeln!(text, "repository (DVCS) commands:");
    let _ = writeln!(
        text,
        "  repo [-o|-i|-d]       read, save or delete a repository specification"
    );
    let _ = writeln!(text, "  repos [-e PATTERN]    list repositories");
    let _ = writeln!(
        text,
        "  graph <subcommand>    read graph history or content; -n names the repo"
    );
    let _ = writeln!(
        text,
        "  init, clone, fetch    unavailable here; each command states why"
    );
    let _ = writeln!(
        text,
        "  remote, remotes       no remote store; each command states why"
    );
    let _ = writeln!(
        text,
        "  zip, unzip            no verified package or transport; each states why"
    );
    let _ = writeln!(
        text,
        "  push, pull            replica replication, not Git push/pull"
    );
    let _ = writeln!(text);
    let _ = writeln!(text, "administration:");
    let _ = writeln!(
        text,
        "  admin, key, keys, property, counter, counters, dbstat, verify, monitor"
    );
    let _ = writeln!(text);
    let _ = writeln!(text, "client utilities:");
    let _ = writeln!(text, "  aliases               list command aliases");
    let _ = writeln!(text, "  ignores               list the ignore patterns that apply here");
    let _ = writeln!(text, "  set [NAME[=VALUE]|-u NAME]  list or edit client variables");
    let _ = writeln!(text, "  tickets [-a]          list stored ticket metadata");
    let _ = writeln!(text);
    let _ = writeln!(
        text,
        "environment: P4PORT|FCCPORT, P4USER|FCCUSER, P4CLIENT|FCCCLIENT,"
    );
    let _ = writeln!(
        text,
        "             P4PASSWD|FCCPASSWD, P4TICKETS|FCCTICKETS, P4CONFIG|FCCCONFIG,"
    );
    let _ = writeln!(
        text,
        "             P4CHARSET|FCCCHARSET (UTF-8 only; other values are refused),"
    );
    let _ = writeln!(
        text,
        "             P4ALIASES|FCCALIASES, P4IGNORE|FCCIGNORE,"
    );
    let _ = writeln!(
        text,
        "             FORCECRAFT_TICKET_STORE (file|keyring),"
    );
    let _ = writeln!(
        text,
        "             P4ENVIRO|FCCENVIRO, FORCECRAFT_TRUST (pin store),"
    );
    let _ = writeln!(
        text,
        "             FORCECRAFT_CA_FILE (CA-chain validation),"
    );
    let _ = writeln!(
        text,
        "             FORCECRAFT_PROXY (HTTP CONNECT or SOCKS5 proxy)"
    );
    let _ = writeln!(text);
    let _ = writeln!(
        text,
        "Every p4-style variable has an interchangeable FCC spelling (the FCC form"
    );
    let _ = writeln!(
        text,
        "wins when both are set). P4CONFIG selects a per-directory settings file"
    );
    let _ = writeln!(
        text,
        "(default .p4config, .fccconfig also accepted), searched upward from the"
    );
    let _ = writeln!(
        text,
        "working directory. P4ENVIRO names a stored settings file. Explicit options"
    );
    let _ = writeln!(text, "and environment variables override both.");
    text
}

fn print_help(topic: Option<&str>, out: &mut impl Write) {
    let text = help_text(topic);
    let _ = out.write_all(text.as_bytes());
    let _ = out.flush();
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
    fn print_output_option_is_split_from_server_operands() {
        let (args, output, range) =
            parse_print_output(&strings(&["-q", "-o", "out.bin", "//depot/a.bin"])).unwrap();
        assert_eq!(args, strings(&["-q", "//depot/a.bin"]));
        assert_eq!(output.as_deref(), Some("out.bin"));
        assert_eq!(range, None);

        let (args, output, range) =
            parse_print_output(&strings(&["//depot/a.bin"])).unwrap();
        assert_eq!(args, strings(&["//depot/a.bin"]));
        assert_eq!(output, None);
        assert_eq!(range, None);

        assert!(parse_print_output(&strings(&["-o"])).is_err());
    }

    #[test]
    fn print_byte_window_is_removed_from_server_arguments() {
        let (args, output, range) = parse_print_output(&strings(&[
            "--offset",
            "4",
            "--size=3",
            "//depot/a.bin",
        ]))
        .unwrap();
        assert_eq!(args, strings(&["//depot/a.bin"]));
        assert_eq!(output, None);
        assert_eq!(range, Some(PrintRange { offset: 4, size: Some(3) }));

        let (_, _, range) =
            parse_print_output(&strings(&["--size", "10", "//depot/a.bin"])).unwrap();
        assert_eq!(range, Some(PrintRange { offset: 0, size: Some(10) }));

        let error = parse_print_output(&strings(&["--offset", "-1", "//depot/a"])).unwrap_err();
        assert!(error.contains("non-negative byte count"), "{error}");

        let error =
            parse_print_output(&strings(&["--offset", "1", "-T", "mode", "//depot/a"]))
                .unwrap_err();
        assert!(error.contains("cannot be combined with -T"), "{error}");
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

    #[test]
    fn cli_ui_routes_lines_text_and_debug_by_stream() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        {
            let mut ui = CliUi::new(&mut out, &mut err, false);
            ui.line("normal line", false);
            ui.line("error line", true);
            ui.text(b"raw content\n");
            ui.debug("wire trace");
        }
        assert_eq!(out, b"normal line\nraw content\n");
        assert_eq!(err, b"error line\nwire trace\n");
    }

    #[test]
    fn help_version_and_no_command_write_only_to_stdout() {
        for args in [
            &["--help"][..],
            &["-h"][..],
            &["help"][..],
            &["-V"][..],
            &["version"][..],
            &[][..],
        ] {
            let mut out = Vec::new();
            let mut err = Vec::new();
            let code = run_and_report(&strings(args), &mut out, &mut err);
            assert!(!out.is_empty(), "{args:?} wrote no stdout");
            assert!(
                err.is_empty(),
                "{args:?} wrote to stderr: {}",
                String::from_utf8_lossy(&err)
            );
            if !args.is_empty() {
                assert_eq!(code, 0, "{args:?}");
            }
        }
    }

    #[test]
    fn unknown_command_and_bad_option_write_only_to_stderr() {
        for args in [&["definitely-not-a-command"][..], &["-p"][..]] {
            let mut out = Vec::new();
            let mut err = Vec::new();
            let code = run_and_report(&strings(args), &mut out, &mut err);
            assert_eq!(code, 1, "{args:?}");
            assert!(out.is_empty(), "{args:?} wrote to stdout");
            let text = String::from_utf8_lossy(&err);
            assert!(text.starts_with("fcc: "), "{args:?}: {text}");
        }
    }

    #[test]
    fn command_aliases_keep_their_wire_commands() {
        for (alias, wire) in [
            ("changelist", "user-change"),
            ("changelists", "user-changelists"),
            ("workspace", "user-workspace"),
            ("workspaces", "user-workspaces"),
            ("rename", "user-rename"),
            ("rec", "user-rec"),
            ("update", "user-update"),
            ("blame", "user-annotate"),
            ("flush", "user-flush"),
            ("grep", "user-grep"),
            ("review", "user-review"),
            ("reviews", "user-reviews"),
        ] {
            assert_eq!(command_func(alias), Some(wire), "alias {alias}");
        }

        // The canonical spellings remain the ones the server names directly.
        assert_eq!(command_func("change"), Some("user-change"));
        assert_eq!(command_func("reconcile"), Some("user-reconcile"));
        assert_eq!(command_func("move"), Some("user-move"));
        assert_eq!(command_func("client"), Some("user-client"));
        assert_eq!(command_func("clients"), Some("user-clients"));
        assert_eq!(command_func("mfa"), Some("user-mfa"));
    }

    #[test]
    fn shelve_help_documents_the_global_promotion_extension() {
        let text = help_text(Some("shelve"));
        assert!(text.contains("Wire command: user-shelve"), "{text}");
        assert!(text.contains("-g, --global"), "{text}");
        assert!(text.contains("ForceCraft extension"), "{text}");
        assert!(text.contains("other"), "{text}");
        assert_eq!(command_func("shelve"), Some("user-shelve"));
    }

    #[test]
    fn alias_help_names_the_wire_command_and_unknown_topics_fail() {
        for (alias, wire) in [
            ("changelist", "user-change"),
            ("workspaces", "user-workspaces"),
            ("rename", "user-rename"),
            ("rec", "user-rec"),
            ("update", "user-update"),
        ] {
            let mut out = Vec::new();
            let mut err = Vec::new();
            let code = run_and_report(&strings(&["help", alias]), &mut out, &mut err);
            assert_eq!(code, 0, "help {alias}");
            assert!(err.is_empty(), "help {alias}: {}", String::from_utf8_lossy(&err));
            let text = String::from_utf8_lossy(&out);
            assert!(text.contains(&format!("Wire command: {wire}")), "{text}");
        }

        for (topic, usage) in [
            ("help", "usage: fcc help [command]"),
            ("version", "usage: fcc [global options] version"),
            ("trust", "usage: fcc [global options] trust"),
        ] {
            let mut out = Vec::new();
            let mut err = Vec::new();
            let code = run_and_report(&strings(&["help", topic]), &mut out, &mut err);
            assert_eq!(code, 0, "help {topic}");
            assert!(err.is_empty(), "help {topic}");
            let text = String::from_utf8_lossy(&out);
            assert!(text.contains(usage), "help {topic}: {text}");
        }

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_and_report(&strings(&["help", "not-a-command"]), &mut out, &mut err);
        assert_eq!(code, 1);
        assert!(out.is_empty(), "unknown help topic wrote to stdout");
        let text = String::from_utf8_lossy(&err);
        assert!(
            text.contains("no help for 'not-a-command'"),
            "unclear error: {text}"
        );
    }

    #[test]
    fn global_help_flag_ignores_a_following_word() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_and_report(&strings(&["-h", "changelist"]), &mut out, &mut err);
        assert_eq!(code, 0);
        assert!(err.is_empty(), "{}", String::from_utf8_lossy(&err));
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("global options (before the command)"), "{text}");
        assert!(!text.contains("Wire command:"), "{text}");
    }

    #[test]
    fn attached_and_clustered_global_options_are_accepted() {
        let (opts, command, args) = parse_args(&strings(&[
            "-pssl:example:1666",
            "-ualice",
            "-cmyws",
            "-d/work",
            "-Psecret",
            "-vV",
            "info",
        ]))
        .unwrap();
        assert_eq!(opts.port, "ssl:example:1666");
        assert!(opts.port_cli);
        assert_eq!(opts.user.as_deref(), Some("alice"));
        assert_eq!(opts.client.as_deref(), Some("myws"));
        assert_eq!(opts.cwd.as_deref(), Some("/work"));
        assert_eq!(opts.password.as_deref(), Some("secret"));
        assert!(opts.verbose);
        assert!(opts.version);
        assert!(!opts.help);
        assert_eq!(command.as_deref(), Some("info"));
        assert!(args.is_empty());

        let (opts, command, _) = parse_args(&strings(&[
            "--port=ssl:example:1666",
            "--user=bob",
            "--client=other",
            "--cwd=/tmp",
            "--password=pw",
            "--insecure",
            "info",
        ]))
        .unwrap();
        assert_eq!(opts.port, "ssl:example:1666");
        assert_eq!(opts.user.as_deref(), Some("bob"));
        assert_eq!(opts.client.as_deref(), Some("other"));
        assert_eq!(opts.cwd.as_deref(), Some("/tmp"));
        assert_eq!(opts.password.as_deref(), Some("pw"));
        assert!(opts.insecure);
        assert_eq!(command.as_deref(), Some("info"));

        // A value-taking letter ends the cluster and takes the rest of it.
        let (opts, command, _) = parse_args(&strings(&["-vkp1666", "info"])).unwrap();
        assert!(opts.verbose);
        assert!(opts.insecure);
        assert_eq!(opts.port, "1666");
        assert!(opts.port_cli);
        assert_eq!(command.as_deref(), Some("info"));

        // If nothing follows it in the cluster, the next argument is the value.
        let (opts, command, _) = parse_args(&strings(&["-kvp", "1666", "info"])).unwrap();
        assert!(opts.verbose);
        assert!(opts.insecure);
        assert_eq!(opts.port, "1666");
        assert_eq!(command.as_deref(), Some("info"));
    }

    #[test]
    fn ca_file_option_is_parsed_and_conflicts_with_insecure() {
        let (opts, command, _) =
            parse_args(&strings(&["--ca-file", "/etc/forcecraft/ca.pem", "info"])).unwrap();
        assert_eq!(opts.ca_file.as_deref(), Some("/etc/forcecraft/ca.pem"));
        assert_eq!(command.as_deref(), Some("info"));

        let (opts, _, _) =
            parse_args(&strings(&["--ca-file=/tmp/ca.pem", "info"])).unwrap();
        assert_eq!(opts.ca_file.as_deref(), Some("/tmp/ca.pem"));

        let (opts, command, _) =
            parse_args(&strings(&["--proxy", "socks5://127.0.0.1:1080", "info"])).unwrap();
        assert_eq!(opts.proxy.as_deref(), Some("socks5://127.0.0.1:1080"));
        assert_eq!(command.as_deref(), Some("info"));

        let (opts, _, _) =
            parse_args(&strings(&["--proxy=http://127.0.0.1:8080", "info"])).unwrap();
        assert_eq!(opts.proxy.as_deref(), Some("http://127.0.0.1:8080"));

        let (opts, command, _) =
            parse_args(&strings(&["--ticket-store", "keyring", "info"])).unwrap();
        assert_eq!(opts.ticket_store.as_deref(), Some("keyring"));
        assert_eq!(command.as_deref(), Some("info"));

        let (opts, _, _) =
            parse_args(&strings(&["--ticket-store=file", "info"])).unwrap();
        assert_eq!(opts.ticket_store.as_deref(), Some("file"));

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_and_report(
            &strings(&["--ca-file", "/tmp/ca.pem", "--insecure", "info"]),
            &mut out,
            &mut err,
        );
        assert_eq!(code, 1);
        assert!(out.is_empty());
        let text = String::from_utf8_lossy(&err);
        assert!(text.contains("cannot be combined with a CA file"), "{text}");
    }

    #[test]
    fn global_options_after_the_command_are_arguments() {
        let (opts, command, args) =
            parse_args(&strings(&["-v", "diff", "-du", "//depot/a.txt"])).unwrap();
        assert!(opts.verbose);
        assert_eq!(command.as_deref(), Some("diff"));
        assert_eq!(args, strings(&["-du", "//depot/a.txt"]));

        let (_, command, args) = parse_args(&strings(&["--", "-v", "extra"])).unwrap();
        assert_eq!(command.as_deref(), Some("-v"));
        assert_eq!(args, strings(&["extra"]));
    }

    #[test]
    fn charset_options_accept_utf8_and_refuse_conversion() {
        for args in [
            &["-C", "utf8", "info"][..],
            &["-CUTF-8", "info"][..],
            &["--charset=utf-8", "info"][..],
            &["-Q", "UTF8", "info"][..],
            &["--command-charset", "utf-8", "info"][..],
        ] {
            parse_args(&strings(args)).unwrap_or_else(|error| {
                panic!("{args:?} should be accepted as UTF-8: {error}")
            });
        }

        for (args, flag) in [
            (&["-C", "iso8859-1", "info"][..], "-C"),
            (&["-Q", "cp1252", "info"][..], "-Q"),
            (&["--charset=shift_jis", "info"][..], "--charset"),
            (&["--command-charset", "latin1", "info"][..], "--command-charset"),
        ] {
            let error = parse_args(&strings(args)).unwrap_err();
            assert!(error.contains(flag), "{args:?}: {error}");
            assert!(error.contains("is not supported"), "{args:?}: {error}");
            assert!(error.contains("always uses UTF-8"), "{args:?}: {error}");
            assert!(error.contains("wire charset=1"), "{args:?}: {error}");
            assert!(error.contains("#513"), "{args:?}: {error}");
        }
    }

    #[test]
    fn configured_charset_is_checked_before_connecting() {
        let dir = unique_dir("charset-config");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(".p4config"),
            "P4CHARSET=iso8859-1\n",
        )
        .unwrap();
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_and_report(
            &strings(&[
                "-d",
                dir.to_str().expect("utf-8 test path"),
                "-p",
                "127.0.0.1:1",
                "info",
            ]),
            &mut out,
            &mut err,
        );
        assert_eq!(code, 1);
        assert!(out.is_empty());
        let text = String::from_utf8_lossy(&err);
        assert!(text.contains("P4CHARSET 'iso8859-1'"), "{text}");
        assert!(text.contains("#513"), "{text}");
        assert!(
            !text.contains("Connection refused"),
            "the refusal must happen before a connection attempt: {text}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_option_values_name_the_option() {
        for (args, flag) in [
            (&["-p"][..], "-p"),
            (&["-u"][..], "-u"),
            (&["-c"][..], "-c"),
            (&["-d"][..], "-d"),
            (&["-P"][..], "-P"),
            (&["-C"][..], "-C"),
            (&["-Q"][..], "-Q"),
            (&["--port"][..], "--port"),
            (&["--user"][..], "--user"),
            (&["--charset"][..], "--charset"),
            (&["--command-charset"][..], "--command-charset"),
            (&["--ca-file"][..], "--ca-file"),
            (&["--proxy"][..], "--proxy"),
            (&["--ticket-store"][..], "--ticket-store"),
            (&["-vp"][..], "-p"),
            (&["-kvP"][..], "-P"),
        ] {
            let error = parse_args(&strings(args)).unwrap_err();
            assert!(error.contains(flag), "{args:?}: {error}");
            assert!(error.contains("needs a value"), "{args:?}: {error}");
        }
    }

    #[test]
    fn unknown_options_and_commands_are_reported_clearly() {
        for (args, expected) in [
            (&["-Z"][..], "unknown global option '-Z'"),
            (&["-vZ"][..], "unknown global option '-Z'"),
            (&["--bogus"][..], "unknown global option '--bogus'"),
            (&["--insecure=1"][..], "option --insecure does not take a value"),
            (
                &["definitely-not-a-command"][..],
                "unknown command 'definitely-not-a-command'",
            ),
        ] {
            let mut out = Vec::new();
            let mut err = Vec::new();
            let code = run_and_report(&strings(args), &mut out, &mut err);
            assert_eq!(code, 1, "{args:?}");
            assert!(out.is_empty(), "{args:?} wrote to stdout");
            let text = String::from_utf8_lossy(&err);
            assert!(text.starts_with("fcc: "), "{args:?}: {text}");
            assert!(text.contains(expected), "{args:?}: {text}");
        }
    }

    #[test]
    fn trust_list_and_delete_write_to_stdout_and_failures_are_errors() {
        let dir = unique_dir("trust-output");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("trust");
        let pin = "ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789";
        std::fs::write(&path, format!("example:1666 {pin}\n")).unwrap();

        let mut out = Vec::new();
        let code = cmd_trust("ssl:example:1666", &path, &strings(&["-l"]), None, &mut out).unwrap();
        assert_eq!(code, 0);
        assert_eq!(
            String::from_utf8_lossy(&out),
            format!("example:1666 {}\n", pin.to_ascii_lowercase())
        );

        let mut out = Vec::new();
        cmd_trust("ssl:example:1666", &path, &strings(&["-d"]), None, &mut out).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out),
            "Removed trust for example:1666.\n"
        );

        let mut out = Vec::new();
        cmd_trust("ssl:example:1666", &path, &strings(&["-d"]), None, &mut out).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out),
            "No trust entry for example:1666.\n"
        );

        let mut out = Vec::new();
        let error = cmd_trust("127.0.0.1:1666", &path, &strings(&[]), None, &mut out).unwrap_err();
        assert!(error.contains("not a TLS address"), "{error}");
        assert!(out.is_empty(), "an error wrote to stdout");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn specification_output_has_exactly_one_trailing_blank_line() {
        let mut out = Vec::new();
        write_spec(&mut out, "Client:\tws\n");
        assert_eq!(out, b"Client:\tws\n\n");

        // Extra newlines from the server must not turn into extra blank lines.
        out.clear();
        write_spec(&mut out, "Client:\tws\n\n\n");
        assert_eq!(out, b"Client:\tws\n\n");

        out.clear();
        write_spec(&mut out, "Client:\tws");
        assert_eq!(out, b"Client:\tws\n\n");
    }

    #[test]
    fn file_content_output_keeps_its_exact_bytes() {
        let mut out = Vec::new();
        write_output(&mut out, "user-graph", "blob without newline");
        assert_eq!(out, b"blob without newline");

        out.clear();
        write_output(&mut out, "user-graph", "blob with newline\n");
        assert_eq!(out, b"blob with newline\n");

        out.clear();
        write_output(&mut out, "user-client", "Client:\tws\n");
        assert_eq!(out, b"Client:\tws\n\n");
    }

    #[test]
    fn unsupported_dvcs_commands_explain_the_missing_service() {
        for (args, expected) in [
            (&["init", "/tmp/repo"][..], "init is not supported"),
            (&["clone"][..], "clone is not supported"),
            (
                &["clone", "git://example.invalid/repo"][..],
                "cannot copy 'git://example.invalid/repo'",
            ),
            (&["fetch"][..], "no remote was supplied"),
            (
                &["fetch", "git://example.invalid/repo"][..],
                "remote 'git://example.invalid/repo' was not contacted",
            ),
        ] {
            let mut out = Vec::new();
            let mut err = Vec::new();
            let code = run_and_report(&strings(args), &mut out, &mut err);
            assert_eq!(code, 1, "{args:?}");
            assert!(out.is_empty(), "{args:?} wrote to stdout");
            let text = String::from_utf8_lossy(&err);
            assert!(text.contains(expected), "{args:?}: {text}");
            assert!(
                text.contains("supported commands: repo, repos, graph"),
                "{args:?}: {text}"
            );
        }
    }

    #[test]
    fn remote_and_package_commands_refuse_precisely() {
        for (args, expected) in [
            (&["remote"][..], "no remote name or specification was supplied"),
            (
                &["remote", "-o", "origin"][..],
                "remote 'origin' was not read or written",
            ),
            (
                &["remote", "-d", "bad name"][..],
                "remote name 'bad name' is invalid",
            ),
            (
                &["remotes"][..],
                "no records were read, written or created",
            ),
            (
                &["zip", "/tmp/example-package.zip"][..],
                "no repository package format or offline transport",
            ),
            (
                &["unzip", "/tmp/example-package.zip"][..],
                "no repository package format, manifest reader or offline transport",
            ),
        ] {
            let mut out = Vec::new();
            let mut err = Vec::new();
            let code = run_and_report(&strings(args), &mut out, &mut err);
            assert_eq!(code, 1, "{args:?}");
            assert!(out.is_empty(), "{args:?} wrote to stdout");
            let text = String::from_utf8_lossy(&err);
            assert!(text.contains(expected), "{args:?}: {text}");
            assert!(
                text.contains("supported commands: repo, repos, graph"),
                "{args:?}: {text}"
            );
        }

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_and_report(
            &strings(&["zip", "/tmp/example-package.zip"]),
            &mut out,
            &mut err,
        );
        assert_eq!(code, 1);
        let text = String::from_utf8_lossy(&err);
        assert!(text.contains("versioned manifest"), "{text}");
        assert!(text.contains("SHA-256 digest"), "{text}");
        assert!(
            text.contains("no package was written to '/tmp/example-package.zip'"),
            "{text}"
        );

        out.clear();
        err.clear();
        let code = run_and_report(
            &strings(&["unzip", "/tmp/example-package.zip", "/tmp/checkout"]),
            &mut out,
            &mut err,
        );
        assert_eq!(code, 1);
        let text = String::from_utf8_lossy(&err);
        assert!(text.contains("fast-forward"), "{text}");
        assert!(
            text.contains("no local target was created or changed at '/tmp/checkout'"),
            "{text}"
        );
    }

    #[test]
    fn remote_record_shape_is_validated_without_storage() {
        let record = parse_remote_record(
            "Remote: origin\nAddress: ssl:example.invalid:1666\n\
             Repo: //depot/repo/alpha\nBranch: refs/heads/main\n",
        )
        .expect("valid remote record");
        assert_eq!(record.name, "origin");
        assert_eq!(record.address, "ssl:example.invalid:1666");
        assert_eq!(record.repo, "//depot/repo/alpha");
        assert_eq!(record.branch.as_deref(), Some("refs/heads/main"));

        for (spec, expected) in [
            (
                "Address: example.invalid:1666\nRepo: //depot/repo/alpha\n",
                "missing the Remote: field",
            ),
            (
                "Remote: origin\nRepo: //depot/repo/alpha\n",
                "missing the Address: field",
            ),
            (
                "Remote: origin\nAddress: example.invalid:1666\n",
                "missing the Repo: field",
            ),
            (
                "Remote: origin\nAddress: example.invalid:1666\nRepo: depot/repo\n",
                "invalid Repo 'depot/repo'",
            ),
            (
                "Remote: origin\nAddress: user@example.invalid:1666\n\
                 Repo: //depot/repo/alpha\n",
                "embeds user information",
            ),
            (
                "Remote: origin\nAddress: example.invalid:1666\n\
                 Repo: //depot/repo/alpha\nPassword: hunter2\n",
                "would store a credential",
            ),
            (
                "Remote: origin\nAddress: example.invalid:1666\n\
                 Repo: //depot/repo/alpha\nBranch: master\n",
                "invalid Branch 'master'",
            ),
            (
                "Remote: origin\nAddress: example.invalid:1666\n\
                 Repo: //depot/repo/alpha\nUnknown: value\n",
                "unknown field 'Unknown'",
            ),
            (
                "Remote: bad name\nAddress: example.invalid:1666\n\
                 Repo: //depot/repo/alpha\n",
                "invalid remote name 'bad name'",
            ),
        ] {
            let error = parse_remote_record(spec).expect_err(spec);
            assert!(error.contains(expected), "{spec}: {error}");
        }

        let detail = remote_detail(
            &strings(&["-i"]),
            Some(
                "Remote: origin\nAddress: ssl:example.invalid:1666\n\
                 Repo: //depot/repo/alpha\n",
            ),
        );
        assert!(detail.contains("well formed"), "{detail}");
        assert!(detail.contains("nothing was stored"), "{detail}");

        let detail = remote_detail(&strings(&["-i"]), Some("Repo: depot/repo\n"));
        assert!(detail.contains("the supplied record is invalid"), "{detail}");
        assert!(detail.contains("nothing was stored"), "{detail}");
    }

    #[test]
    fn refused_remote_and_package_commands_write_no_local_state() {
        let dir = unique_dir("dvcs-refusal");
        std::fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("marker.txt");
        std::fs::write(&marker, "unchanged").unwrap();
        let archive = dir.join("repo.zip");
        let target = dir.join("checkout");
        let dir_arg = dir.to_string_lossy().into_owned();
        let archive_arg = archive.to_string_lossy().into_owned();
        let target_arg = target.to_string_lossy().into_owned();

        let cases = [
            strings(&["-d", &dir_arg, "remote", "-o", "origin"]),
            strings(&["-d", &dir_arg, "remotes"]),
            strings(&["-d", &dir_arg, "zip", &archive_arg]),
            strings(&["-d", &dir_arg, "unzip", &archive_arg, &target_arg]),
        ];
        for args in cases {
            let mut out = Vec::new();
            let mut err = Vec::new();
            let code = run_and_report(&args, &mut out, &mut err);
            assert_eq!(code, 1, "{args:?}");
            assert!(out.is_empty(), "{args:?} wrote to stdout");
            assert!(
                String::from_utf8_lossy(&err).contains("not supported"),
                "{args:?}: {}",
                String::from_utf8_lossy(&err)
            );
        }

        assert_eq!(
            std::fs::read_to_string(&marker).unwrap(),
            "unchanged",
            "an existing local file was changed"
        );
        assert!(!archive.exists(), "a package archive was created");
        assert!(!target.exists(), "an import target was created");
        let entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![std::ffi::OsString::from("marker.txt")]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn repository_names_use_the_depot_component_rule() {
        assert!(valid_repo_name("//depot/repo/alpha"));
        assert!(valid_repo_name("//depot/alpha"));
        for bad in [
            "",
            "depot/repo",
            "//",
            "//depot",
            "//depot/../alpha",
            "//depot//alpha",
            "//depot/alpha/",
            "//depot/alpha\\beta",
            "//depot/alpha:beta",
        ] {
            assert!(!valid_repo_name(bad), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn repository_operands_are_rejected_before_connecting() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_and_report(
            &strings(&["repo", "-o", "depot/repo"]),
            &mut out,
            &mut err,
        );
        assert_eq!(code, 1);
        assert!(out.is_empty());
        let text = String::from_utf8_lossy(&err);
        assert!(
            text.contains("invalid repository name 'depot/repo'"),
            "{text}"
        );

        out.clear();
        err.clear();
        let code = run_and_report(&strings(&["repo", "-d"]), &mut out, &mut err);
        assert_eq!(code, 1);
        assert!(out.is_empty());
        let text = String::from_utf8_lossy(&err);
        assert!(text.contains("repository name is required after -d"), "{text}");
    }

    #[test]
    fn repository_input_forms_name_a_valid_repo_field() {
        let input = strings(&["-i"]);
        assert!(repo_validation_error(&input, Some("Repo:\t//depot/repo/alpha\n")).is_none());

        let error = repo_validation_error(&input, Some("Repo:\tnot-a-repo\n"))
            .expect("invalid repository name");
        assert!(error.contains("invalid repository name 'not-a-repo'"), "{error}");

        let error = repo_validation_error(&input, Some("Owner:\tme\n"))
            .expect("missing Repo field");
        assert!(error.contains("missing the Repo: field"), "{error}");

        assert!(repo_validation_error(&strings(&["-d", "//depot/repo/alpha"]), None).is_none());
    }

    #[test]
    fn help_records_the_supported_repository_subset_and_limits() {
        let all = help_text(None);
        assert!(all.contains("repository (DVCS) commands:"), "{all}");
        assert!(all.contains("init, clone, fetch"), "{all}");
        assert!(all.contains("remote, remotes"), "{all}");
        assert!(all.contains("zip, unzip"), "{all}");
        assert!(all.contains("replica replication, not Git push/pull"), "{all}");

        let repo = help_text(Some("repo"));
        assert!(repo.contains("user-repo"), "{repo}");
        assert!(repo.contains("super user"), "{repo}");

        let clone = help_text(Some("clone"));
        assert!(clone.contains("clone is not supported"), "{clone}");

        let fetch = help_text(Some("fetch"));
        assert!(fetch.contains("no Git fetch service"), "{fetch}");

        for topic in ["remote", "remotes", "zip", "unzip"] {
            let help = help_text(Some(topic));
            assert!(
                help.contains(&format!("{topic} is not supported")),
                "{topic}: {help}"
            );
            assert!(help.contains("no local state is written"), "{topic}: {help}");
        }

        let remote = help_text(Some("remote"));
        assert!(remote.contains("no remote store"), "{remote}");
        assert!(remote.contains("remote [-o|-i|-d]"), "{remote}");

        let zip = help_text(Some("zip"));
        assert!(zip.contains("no repository package format"), "{zip}");

        let unzip = help_text(Some("unzip"));
        assert!(unzip.contains("manifest reader"), "{unzip}");

        let push = help_text(Some("push"));
        assert!(push.contains("not a Git repository push"), "{push}");

        let mfa = help_text(Some("mfa"));
        assert!(mfa.contains("user-mfa") || mfa.contains("mfa [status|enroll"), "{mfa}");
        assert!(mfa.contains("FORCECRAFT_MFA_CODE"), "{mfa}");
    }

    #[test]
    fn machine_and_global_output_options_are_parsed() {
        let (opts, command, args) =
            parse_args(&strings(&["-Mj", "files", "//depot/..."])).unwrap();
        assert_eq!(opts.output.format, Format::Json);
        assert_eq!(command.as_deref(), Some("files"));
        assert_eq!(args, strings(&["//depot/..."]));

        let (opts, _, _) = parse_args(&strings(&["-G", "files"])).unwrap();
        assert_eq!(opts.output.format, Format::Marshalled);

        let (opts, _, _) = parse_args(&strings(&["-z", "files"])).unwrap();
        assert_eq!(opts.output.format, Format::Tagged);

        let (opts, _, _) = parse_args(&strings(&["-sI", "files"])).unwrap();
        assert!(opts.output.message_tags);
        assert!(opts.output.progress);

        let (opts, command, _) =
            parse_args(&strings(&["-x", "list.txt", "-b", "4", "files"])).unwrap();
        assert_eq!(opts.xargs.as_deref(), Some("list.txt"));
        assert_eq!(opts.batch_size, Some(4));
        assert_eq!(command.as_deref(), Some("files"));

        let (opts, _, _) =
            parse_args(&strings(&["--json", "--message-tags", "--progress", "info"])).unwrap();
        assert_eq!(opts.output.format, Format::Json);
        assert!(opts.output.message_tags);
        assert!(opts.output.progress);
    }

    #[test]
    fn documented_command_options_are_implemented_or_refused() {
        for (command, accepted) in [
            ("print", vec!["-q", "-a", "-T", "mode", "--offset", "2", "--size", "4"]),
            ("fstat", vec!["-T", "headType,fileSize", "-Oa"]),
            ("sync", vec!["-f", "-k", "-n", "-q"]),
            ("submit", vec!["-c", "12", "-r", "-d", "note"]),
            ("changes", vec!["-c", "ws", "-l", "-m", "5", "-s", "pending"]),
            ("describe", vec!["-s", "-d", "-ds", "12"]),
            ("reconcile", vec!["-n"]),
            ("shelve", vec!["-c", "12", "-g", "-d"]),
            ("unshelve", vec!["-s", "12", "-c", "13"]),
            ("reshelve", vec!["-s", "12", "-c", "13"]),
            ("stream", vec!["-o", "-i", "-d", "-t", "mainline", "-P", "//p/main"]),
        ] {
            let args = strings(&accepted);
            assert!(
                validate_command_options(command, &args).is_ok(),
                "{command}: {args:?}"
            );
        }

        for (command, flag) in [
            ("print", "-A"),
            ("print", "-K"),
            ("print", "-U"),
            ("print", "-m"),
            ("fstat", "-F"),
            ("fstat", "-L"),
            ("fstat", "-c"),
            ("fstat", "-e"),
            ("fstat", "-m"),
            ("fstat", "-r"),
            ("sync", "-p"),
            ("sync", "-m"),
            ("sync", "-L"),
            ("sync", "-N"),
            ("sync", "-E"),
            ("sync", "--sync-time"),
            ("submit", "-f"),
            ("submit", "-e"),
            ("submit", "-K"),
            ("submit", "-So"),
            ("submit", "-Sx"),
            ("submit", "--noretransfer"),
            ("changes", "-L"),
            ("changes", "-e"),
            ("changes", "-f"),
            ("changes", "-i"),
            ("changes", "-r"),
            ("changes", "-t"),
            ("describe", "-O"),
            ("describe", "-S"),
            ("describe", "-a"),
            ("describe", "-m"),
            ("trust", "-i"),
            ("trust", "-n"),
            ("trust", "-r"),
            ("trust", "-f"),
            ("passwd", "-O"),
            ("passwd", "-P"),
            ("reconcile", "-w"),
            ("reconcile", "-e"),
            ("reconcile", "-d"),
            ("reconcile", "-l"),
            ("reconcile", "-m"),
            ("reconcile", "-k"),
            ("reconcile", "-c"),
            ("reconcile", "-t"),
            ("reconcile", "-I"),
            ("reconcile", "-K"),
            ("reconcile", "-M"),
            ("reconcile", "-a"),
            ("reconcile", "-f"),
            ("shelve", "-p"),
            ("shelve", "-r"),
            ("shelve", "-s"),
            ("shelve", "-Af"),
            ("shelve", "-As"),
            ("unshelve", "-p"),
            ("unshelve", "-r"),
            ("unshelve", "-Af"),
            ("unshelve", "-As"),
            ("reshelve", "-p"),
            ("stream", "--obliterate"),
            ("stream", "--source-comments"),
            ("dirs", "--streamviews"),
            ("files", "--streamviews"),
            ("have", "--graph-only"),
        ] {
            let error = validate_command_options(command, &strings(&[flag]))
                .expect_err(&format!("{command} {flag} must be refused"));
            assert!(error.contains(flag), "{command} {flag}: {error}");
            assert!(error.contains("not supported"), "{command} {flag}: {error}");
            assert!(error.contains("(#514)"), "{command} {flag}: {error}");
        }
    }

    #[test]
    fn refused_options_fail_before_a_connection_is_opened() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_and_report(
            &strings(&["print", "-A", "//depot/a.txt"]),
            &mut out,
            &mut err,
        );
        assert_eq!(code, 1);
        assert!(out.is_empty());
        let text = String::from_utf8_lossy(&err);
        assert!(text.contains("print -A is not supported"), "{text}");

        out.clear();
        err.clear();
        let code = run_and_report(
            &strings(&["sync", "--sync-time", "//depot/..."]),
            &mut out,
            &mut err,
        );
        assert_eq!(code, 1);
        assert!(out.is_empty());
        let text = String::from_utf8_lossy(&err);
        assert!(text.contains("sync --sync-time is not supported"), "{text}");
    }

    #[test]
    fn help_names_each_implemented_and_refused_command_option() {
        for (topic, needles) in [
            ("print", vec!["--offset N", "--size N", "-A, -K, -U, -m"]),
            ("fstat", vec!["-T FIELDS", "-F, -L, -c, -e, -m, -r"]),
            ("sync", vec!["-f", "--sync-time"]),
            ("submit", vec!["-c CHANGE", "--noretransfer"]),
            ("changes", vec!["-c CLIENT", "-L, -e, -f, -i, -r, -t"]),
            ("describe", vec!["-d", "-O, -S, -a, -m"]),
            ("passwd", vec!["-O, -P"]),
            ("reconcile", vec!["-n", "-w, -e, -d"]),
            ("shelve", vec!["-g, --global", "-Af, -As"]),
            ("unshelve", vec!["-s CHANGE", "-Af, -As"]),
            ("reshelve", vec!["-s CHANGE", "-p"]),
            ("stream", vec!["--obliterate", "--source-comments"]),
            ("dirs", vec!["--streamviews"]),
            ("files", vec!["--streamviews"]),
            ("have", vec!["--graph-only"]),
        ] {
            let help = help_text(Some(topic));
            for needle in needles {
                assert!(help.contains(needle), "{topic} help misses {needle}: {help}");
            }
        }
        let trust = help_text(Some("trust"));
        assert!(trust.contains("-i, -n, -r, -f"), "{trust}");
    }

    #[test]
    fn conflicting_or_incomplete_output_options_are_rejected() {
        let error = parse_args(&strings(&["-Mj", "-z", "files"])).unwrap_err();
        assert!(error.contains("choose one output format"), "{error}");

        let error = parse_args(&strings(&["-Mx", "files"])).unwrap_err();
        assert!(error.contains("unknown -M format"), "{error}");

        let error = parse_args(&strings(&["-b", "0", "-x", "args", "files"])).unwrap_err();
        assert!(error.contains("positive batch size"), "{error}");

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_and_report(&strings(&["-b", "2", "info"]), &mut out, &mut err);
        assert_eq!(code, 1);
        assert!(out.is_empty());
        assert!(
            String::from_utf8_lossy(&err).contains("needs an argument file"),
            "{}",
            String::from_utf8_lossy(&err)
        );

        out.clear();
        err.clear();
        let code = run_and_report(&strings(&["-s", "-Mj", "info"]), &mut out, &mut err);
        assert_eq!(code, 1);
        assert!(
            String::from_utf8_lossy(&err).contains("cannot be combined"),
            "{}",
            String::from_utf8_lossy(&err)
        );

        out.clear();
        err.clear();
        let code = run_and_report(&strings(&["-G", "print", "//depot/a"]), &mut out, &mut err);
        assert_eq!(code, 1);
        assert!(out.is_empty());
        assert!(
            String::from_utf8_lossy(&err).contains("-G is not supported for 'print'"),
            "{}",
            String::from_utf8_lossy(&err)
        );
    }

    #[test]
    fn machine_errors_are_jsonl_records_on_stderr() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_and_report(
            &strings(&["-Mj", "definitely-not-a-command"]),
            &mut out,
            &mut err,
        );
        assert_eq!(code, 1);
        assert!(out.is_empty());
        let text = String::from_utf8_lossy(&err);
        assert_eq!(text.lines().count(), 1, "{text}");
        let value: serde_json::Value = serde_json::from_str(text.trim_end()).unwrap();
        assert_eq!(value["recordType"], "error");
        assert_eq!(value["severity"], "error");
        assert!(
            value["error"].as_str().unwrap().contains("unknown command"),
            "{text}"
        );

        out.clear();
        err.clear();
        let code = run_and_report(&strings(&["-z", "definitely-not-a-command"]), &mut out, &mut err);
        assert_eq!(code, 1);
        let text = String::from_utf8_lossy(&err);
        assert!(text.contains("recordType error"), "{text}");
        assert!(text.contains("severity error"), "{text}");
        assert!(text.contains("error unknown command"), "{text}");
    }

    #[test]
    fn message_tags_prefix_lines_and_raw_text() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        {
            let mut ui = CliUi::new(&mut out, &mut err, true);
            ui.line("normal line", false);
            ui.line("error line", true);
            ui.warning("warning line");
            ui.text(b"first\n\nsecond\n");
        }
        assert_eq!(out, b"info: normal line\ndata: first\n\ndata: second\n");
        assert_eq!(err, b"error: error line\nwarning: warning line\n");
    }

    #[test]
    fn argument_files_are_trimmed_and_batched() {
        let dir = unique_dir("xargs");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("args.txt");
        std::fs::write(&path, "  //depot/a.txt \n\n\t//depot/b.txt\n//depot/c.txt\n").unwrap();
        let arguments = read_argument_file(&path.to_string_lossy()).unwrap();
        assert_eq!(
            arguments,
            strings(&["//depot/a.txt", "//depot/b.txt", "//depot/c.txt"])
        );
        assert_eq!(
            batch_arguments(&arguments, 2),
            vec![strings(&["//depot/a.txt", "//depot/b.txt"]), strings(&["//depot/c.txt"])]
        );
        assert_eq!(
            batch_arguments(&arguments, 1),
            vec![
                strings(&["//depot/a.txt"]),
                strings(&["//depot/b.txt"]),
                strings(&["//depot/c.txt"])
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn help_documents_machine_and_batch_options() {
        let text = help_text(None);
        for expected in [
            "-Mj, --json",
            "-G, --marshalled",
            "-z, --tagged",
            "-s, --message-tags",
            "-I, --progress",
            "-x, --xargs FILE",
            "-b, --batch-size N",
        ] {
            assert!(text.contains(expected), "missing {expected} in {text}");
        }
    }

    #[test]
    fn aliases_command_lists_the_configured_file() {
        let dir = unique_dir("aliases-command");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("aliases");
        std::fs::write(&file, "show = describe $1\n").unwrap();
        let mut settings = std::collections::BTreeMap::new();
        settings.insert(
            "FCCALIASES".to_string(),
            file.to_string_lossy().into_owned(),
        );
        let opts = Options::default();
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = cmd_aliases(
            &opts,
            &settings,
            &dir.to_string_lossy(),
            &mut out,
            &mut err,
        )
        .unwrap();
        assert_eq!(code, 0);
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("show = describe $1"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ignores_command_lists_patterns_with_their_source() {
        let dir = unique_dir("ignores-command");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("custom.ignore");
        std::fs::write(&file, "*.tmp\nbuild/\n").unwrap();
        let mut settings = std::collections::BTreeMap::new();
        settings.insert(
            "FCCIGNORE".to_string(),
            file.to_string_lossy().into_owned(),
        );
        let opts = Options::default();
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = cmd_ignores(
            &opts,
            &settings,
            &dir.to_string_lossy(),
            &mut out,
            &mut err,
        )
        .unwrap();
        assert_eq!(code, 0);
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("*.tmp"), "{text}");
        assert!(text.contains("build/"), "{text}");
        assert!(text.contains("custom.ignore:1"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_listing_hides_a_configured_password() {
        let dir = unique_dir("set-command");
        std::fs::create_dir_all(&dir).unwrap();
        let mut settings = std::collections::BTreeMap::new();
        settings.insert("P4PASSWD".to_string(), "swordfish".to_string());
        settings.insert("P4USER".to_string(), "alice".to_string());
        let opts = Options::default();
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = cmd_set(
            &opts,
            &settings,
            &dir.to_string_lossy(),
            &[],
            &mut out,
            &mut err,
        )
        .unwrap();
        assert_eq!(code, 0);
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("P4PASSWD=(hidden) ("), "{text}");
        assert!(!text.contains("swordfish"), "{text}");
        assert!(text.contains("P4USER="), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tickets_command_lists_metadata_without_the_value() {
        let dir = unique_dir("tickets-command");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("tickets");
        std::fs::write(
            &file,
            "# forcecraft-ticket-expiry srv:1666 alice 4000000000\nsrv:1666=alice:TOPSECRET\n",
        )
        .unwrap();
        let opts = Options::default();
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = cmd_tickets(
            &opts,
            "alice",
            &file,
            net::TicketStoreMode::File,
            &[],
            &mut out,
            &mut err,
        )
        .unwrap();
        assert_eq!(code, 0);
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("srv:1666 alice expires"), "{text}");
        assert!(text.contains("2096-10-02T07:06:40Z"), "{text}");
        assert!(!text.contains("TOPSECRET"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn add_filter_removes_ignored_operands_and_keeps_option_values() {
        let dir = unique_dir("add-filter");
        std::fs::create_dir_all(&dir).unwrap();
        let ignore = dir.join(".p4ignore");
        std::fs::write(&ignore, "*.tmp\n").unwrap();
        let rules = utils::IgnoreRules::load(
            &std::collections::BTreeMap::new(),
            &dir,
        );
        let args = strings(&["-t", "text", "keep.txt", "drop.tmp"]);
        let mut err = Vec::new();
        let filtered = filter_add_arguments(&args, &rules, &mut err);
        assert_eq!(filtered.args, strings(&["-t", "text", "keep.txt"]));
        assert_eq!(filtered.skipped, strings(&["drop.tmp"]));
        assert!(filtered.kept_path);
        let text = String::from_utf8_lossy(&err);
        assert!(text.contains("drop.tmp"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

