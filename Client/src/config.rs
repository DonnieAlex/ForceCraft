//! Per-directory and per-installation settings.
//!
//! `P4CONFIG` names a file (normally `.p4config`). It is searched for from the
//! working directory upwards, and the first match supplies defaults.
//! `P4ENVIRO` names a single settings file (the Unix equivalent of the stored
//! `p4 set` values). Explicit command-line options and environment variables
//! take precedence over both.
//!
//! Every p4-style environment variable has an interchangeable `FCC` spelling
//! (`P4USER` / `FCCUSER`, `P4PORT` / `FCCPORT`, ...). The `FCC` form wins when
//! both are set; the reference-prefixed form remains a fallback for interoperability.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Resolve a p4-style environment variable, preferring its `FCC` spelling.
///
/// `env_p4("P4USER")` reads `FCCUSER` first, then `P4USER`.
pub fn env_p4(name: &str) -> Option<String> {
    let suffix = name.strip_prefix("P4").unwrap_or(name);
    let fcc = format!("FCC{suffix}");
    for key in [fcc.as_str(), name] {
        if let Ok(value) = env::var(key) {
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

/// Read P4ENVIRO first, then the nearest P4CONFIG, so the nearer file wins.
pub fn load_settings(cwd: &Path) -> BTreeMap<String, String> {
    let mut values = BTreeMap::new();
    if let Some(path) = enviro_path() {
        read_settings(&path, &mut values);
    }
    if let Some(path) = config_path(cwd) {
        read_settings(&path, &mut values);
    }
    values
}

fn enviro_path() -> Option<PathBuf> {
    if let Some(path) = env_p4("P4ENVIRO") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    #[cfg(unix)]
    {
        if let Some(home) = env::var_os("HOME") {
            for name in [".fccenviro", ".p4enviro"] {
                let path = PathBuf::from(&home).join(name);
                if path.is_file() {
                    return Some(path);
                }
            }
        }
    }
    None
}

fn config_path(cwd: &Path) -> Option<PathBuf> {
    let named = env_p4("P4CONFIG");
    let names: Vec<String> = match &named {
        Some(name) => vec![name.clone()],
        None => vec![".fccconfig".to_string(), ".p4config".to_string()],
    };

    // An absolute P4CONFIG/FCCONFIG always names exactly one file.
    if let Some(name) = &named {
        let path = Path::new(name);
        if path.is_absolute() {
            return path.is_file().then(|| path.to_path_buf());
        }
    }

    let mut dir = if cwd.is_dir() {
        cwd.to_path_buf()
    } else {
        cwd.parent()?.to_path_buf()
    };
    loop {
        for name in &names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        if !dir.pop() {
            return None;
        }
    }
}

fn read_settings(path: &Path, values: &mut BTreeMap<String, String>) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if !(key.starts_with("P4") || key.starts_with("FCC") || key.starts_with("FORCECRAFT_")) {
            continue;
        }
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
            .unwrap_or(value);
        values.insert(key.to_ascii_uppercase(), value.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn reads_assignment_lines_and_quotes() {        let dir = std::env::temp_dir().join(format!(
            "fcc-config-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(".p4config"),
            "# comment\nP4PORT=ssl:example:1666\nP4USER = \"alice\"\nIGNORED=1\n",
        )
        .unwrap();
        let mut values = BTreeMap::new();
        read_settings(&dir.join(".p4config"), &mut values);
        assert_eq!(values.get("P4PORT").unwrap(), "ssl:example:1666");
        assert_eq!(values.get("P4USER").unwrap(), "alice");
        assert!(!values.contains_key("IGNORED"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn fcc_env_alias_wins_over_p4() {
        let p4 = "P4FCCTESTVALUE";
        let fcc = "FCCFCCTESTVALUE";
        std::env::set_var(p4, "from-p4");
        std::env::set_var(fcc, "from-fcc");
        assert_eq!(env_p4(p4).as_deref(), Some("from-fcc"));
        std::env::remove_var(fcc);
        assert_eq!(env_p4(p4).as_deref(), Some("from-p4"));
        std::env::remove_var(p4);
        assert_eq!(env_p4(p4), None);
    }
}
