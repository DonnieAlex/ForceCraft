//! Read-only verifier for the optional ForceCraft audit hash chain.
//!
//! Usage: `forcecraft-audit-verify <audit.log>`
//!
//! The exit status is 0 for an intact chain, 1 for the first broken link
//! (including a tail the anchor says must be longer), and 2 when the file or
//! its anchor cannot be read at all.

use std::process::ExitCode;

fn main() -> ExitCode {
    let mut arguments = std::env::args().skip(1);
    let Some(path) = arguments.next() else {
        eprintln!("usage: forcecraft-audit-verify <audit.log>");
        return ExitCode::from(2);
    };
    if arguments.next().is_some() {
        eprintln!("usage: forcecraft-audit-verify <audit.log>");
        return ExitCode::from(2);
    }
    match forcecraft::auditchain::verify_path(&path) {
        Ok(report) => {
            if let Some(failure) = report.failure {
                match failure.line {
                    Some(line) => println!(
                        "audit chain broken at line {line}: {}",
                        failure.message
                    ),
                    None => println!("audit chain broken at end: {}", failure.message),
                }
                return ExitCode::from(1);
            }
            println!(
                "audit chain ok: {} record(s); last {}",
                report.records,
                report.last_hash.as_deref().unwrap_or("<none>")
            );
            if !report.anchored {
                println!(
                    "note: no .head anchor beside {path}; a shortened tail cannot be ruled out"
                );
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("forcecraft-audit-verify: cannot verify {path}: {error}");
            ExitCode::from(2)
        }
    }
}
