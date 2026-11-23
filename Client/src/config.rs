//! Per-directory and per-installation settings.
//!
//! `P4CONFIG` names a file (normally `.p4config`). It is searched for from the
//! working directory upwards, and the first match supplies defaults.
//! `P4ENVIRO` names a single settings file (the Unix equivalent of the stored
//! `p4 set` values). Explicit command-line options and environment variables
//! take precedence over both.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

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
    if let Some(path) = env::var_os("P4ENVIRO") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    #[cfg(unix)]
    {
        if let Some(home) = env::var_os("HOME") {
            let path = PathBuf::from(home).join(".p4enviro");
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

fn config_path(cwd: &Path) -> Option<PathBuf> {
    let name = env::var("P4CONFIG")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| ".p4config".to_string());
    let named = Path::new(&name);
    if named.is_absolute() {
        return named.is_file().then(|| named.to_path_buf());
    }

    let mut dir = if cwd.is_dir() {
        cwd.to_path_buf()
    } else {
        cwd.parent()?.to_path_buf()
    };
    loop {
        let candidate = dir.join(&name);
        if candidate.is_file() {
            return Some(candidate);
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
        if !(key.starts_with("P4") || key.starts_with("FORCECRAFT_")) {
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
    fn reads_assignment_lines_and_quotes() {
        let dir = std::env::temp_dir().join(format!(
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
}
