//! Client-side local repository layout for DVCS clone and transfer.
//!
//! A clone is a real working directory with a local bare Git object store and
//! refs under `.fcc/repo.git`, the materialized files of the selected branch,
//! and a local copy of the client specification. Fetch and push read and update
//! the same local store.

use crate::dvcs::{
    parse_package, sha256_hex, valid_oid, valid_ref_name, valid_repo_name, PackageManifest,
    PackageRef, MAX_PACKAGE_BYTES,
};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Local repository configuration stored in `.fcc/config`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalConfig {
    pub repo: String,
    pub default_branch: Option<String>,
    pub address: String,
    pub user: String,
    pub client: String,
}

impl LocalConfig {
    pub fn to_text(&self) -> String {
        let branch = self.default_branch.as_deref().unwrap_or("-");
        format!(
            "format=1\nrepo={}\ndefault-branch={}\naddress={}\nuser={}\nclient={}\n",
            self.repo, branch, self.address, self.user, self.client
        )
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let mut format = None;
        let mut repo = None;
        let mut default_branch = None;
        let mut address = None;
        let mut user = None;
        let mut client = None;
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                return Err(format!("malformed local repository setting '{line}'"));
            };
            match key.trim() {
                "format" => format = Some(value.trim().to_string()),
                "repo" => repo = Some(value.trim().to_string()),
                "default-branch" => {
                    default_branch = Some(if value.trim() == "-" {
                        None
                    } else {
                        Some(value.trim().to_string())
                    });
                }
                "address" => address = Some(value.trim().to_string()),
                "user" => user = Some(value.trim().to_string()),
                "client" => client = Some(value.trim().to_string()),
                other => return Err(format!("unknown local repository setting '{other}'")),
            }
        }
        if format.as_deref() != Some("1") {
            return Err("unsupported local repository format; expected format=1".to_string());
        }
        let repo = repo.ok_or_else(|| "local repository is missing repo".to_string())?;
        if !valid_repo_name(&repo) {
            return Err(format!("invalid local repository name '{repo}'"));
        }
        let default_branch = default_branch.unwrap_or(None);
        if let Some(branch) = &default_branch {
            if !valid_ref_name(branch) {
                return Err(format!("invalid local default branch '{branch}'"));
            }
        }
        Ok(Self {
            repo,
            default_branch,
            address: address.unwrap_or_default(),
            user: user.unwrap_or_default(),
            client: client.unwrap_or_default(),
        })
    }
}

pub fn meta_dir(root: &Path) -> PathBuf {
    root.join(".fcc")
}

pub fn git_dir(root: &Path) -> PathBuf {
    meta_dir(root).join("repo.git")
}

pub fn config_path(root: &Path) -> PathBuf {
    meta_dir(root).join("config")
}

pub fn client_spec_path(root: &Path) -> PathBuf {
    meta_dir(root).join("client.spec")
}

/// Walk upward from `start` to find a clone root.
pub fn find_local_root(start: &Path) -> Option<PathBuf> {
    let mut dir = if start.is_file() {
        start.parent()?.to_path_buf()
    } else {
        start.to_path_buf()
    };
    loop {
        if config_path(&dir).is_file() {
            return Some(dir);
        }
        if !dir.pop() {
            return None;
        }
    }
}

pub fn load_local(root: &Path) -> Result<LocalConfig, String> {
    let text = std::fs::read_to_string(config_path(root))
        .map_err(|error| format!("read local repository configuration: {error}"))?;
    LocalConfig::parse(&text)
}

pub fn save_local(root: &Path, config: &LocalConfig) -> Result<(), String> {
    std::fs::create_dir_all(meta_dir(root))
        .map_err(|error| format!("create local repository metadata: {error}"))?;
    std::fs::write(config_path(root), config.to_text())
        .map_err(|error| format!("write local repository configuration: {error}"))
}

/// Validate a package and return the owned manifest and pack bytes.
pub fn verify_package(bytes: &[u8]) -> Result<(PackageManifest, Vec<u8>), String> {
    let parsed = parse_package(bytes)?;
    Ok((parsed.manifest.clone(), parsed.pack.to_vec()))
}

/// Generate the client specification saved with a clone.
pub fn client_spec_text(client: &str, user: &str, repo: &str, target: &Path) -> String {
    format!(
        "# A ForceCraft Client Specification.\n#\n\nClient:\t{client}\n\nOwner:\t{user}\n\n\
         Description:\n\tClone of {repo}.\n\nRoot:\t{}\n\n\
         Options:\tnoallwrite noclobber nocompress unlocked nomodtime normdir noaltsync\n\n\
         SubmitOptions:\tsubmitunchanged\n\nLineEnd:\tlocal\n\nView:\n\t{repo}/... //{client}/...\n",
        target.display()
    )
}

fn git_output(gitdir: &Path, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let mut command = Command::new("git");
    command
        .arg(format!("--git-dir={}", gitdir.display()))
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| format!("git is not available: {error}"))?;
    if let Some(data) = input {
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(data)
                .map_err(|error| format!("write git input: {error}"))?;
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|error| format!("wait for git: {error}"))?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!(
            "git {} failed{}",
            args.first().copied().unwrap_or(""),
            if message.is_empty() {
                String::new()
            } else {
                format!(": {message}")
            }
        ));
    }
    Ok(output.stdout)
}

fn git_init_bare(path: &Path) -> Result<(), String> {
    let output = Command::new("git")
        .args(["init", "--bare", "--quiet"])
        .arg(path)
        .output()
        .map_err(|error| format!("git is not available: {error}"))?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!(
            "git init --bare failed{}",
            if message.is_empty() {
                String::new()
            } else {
                format!(": {message}")
            }
        ));
    }
    Ok(())
}

/// Install the package into a fresh local bare repository and set its refs.
fn install_objects(gitdir: &Path, manifest: &PackageManifest, pack: &[u8]) -> Result<(), String> {
    git_init_bare(gitdir)?;
    if !pack.is_empty() {
        git_output(gitdir, &["index-pack", "--stdin", "--strict"], Some(pack))?;
    }
    let oids: Vec<&str> = manifest.refs.iter().map(|entry| entry.oid.as_str()).collect();
    for oid in &oids {
        git_output(gitdir, &["cat-file", "-e", &format!("{oid}^{{object}}")], None)?;
    }
    if !oids.is_empty() {
        let mut input = String::new();
        for oid in &oids {
            input.push_str(oid);
            input.push('\n');
        }
        git_output(
            gitdir,
            &["rev-list", "--objects", "--stdin"],
            Some(input.as_bytes()),
        )?;
    }
    let mut updates = String::new();
    for entry in &manifest.refs {
        if entry.name.starts_with("refs/heads/") {
            let short = entry.name.trim_start_matches("refs/heads/");
            updates.push_str(&format!("create {} {}\n", entry.name, entry.oid));
            updates.push_str(&format!(
                "create refs/remotes/origin/{} {}\n",
                short, entry.oid
            ));
        } else {
            updates.push_str(&format!("create {} {}\n", entry.name, entry.oid));
        }
    }
    if !updates.is_empty() {
        git_output(gitdir, &["update-ref", "--stdin"], Some(updates.as_bytes()))?;
    }
    if let Some(branch) = manifest
        .default_branch
        .as_deref()
        .filter(|name| name.starts_with("refs/heads/"))
    {
        git_output(gitdir, &["symbolic-ref", "HEAD", branch], None)?;
    } else if let Some(first) = manifest
        .refs
        .iter()
        .find(|entry| entry.name.starts_with("refs/heads/"))
    {
        git_output(gitdir, &["symbolic-ref", "HEAD", &first.name], None)?;
    }
    Ok(())
}

fn safe_tree_path(raw: &[u8]) -> Result<PathBuf, String> {
    let text = std::str::from_utf8(raw)
        .map_err(|_| "repository tree contains a path that is not UTF-8".to_string())?;
    if text.starts_with('/') || text.contains('\0') {
        return Err(format!("repository tree path '{text}' is not safe"));
    }
    let mut path = PathBuf::new();
    for component in text.split('/') {
        if component.is_empty()
            || component == "."
            || component == ".."
            || component == ".fcc"
            || component.contains('\\')
        {
            return Err(format!("repository tree path '{text}' is not safe"));
        }
        path.push(component);
    }
    if path.as_os_str().is_empty() {
        return Err("repository tree contains an empty path".to_string());
    }
    Ok(path)
}

/// Materialize one commit into `target` using safe regular files only.
fn checkout_tree(gitdir: &Path, target: &Path, commit: &str) -> Result<usize, String> {
    let listing = git_output(
        gitdir,
        &["ls-tree", "-r", "-z", "--full-tree", commit],
        None,
    )?;
    let mut entries = Vec::new();
    for raw in listing.split(|byte| *byte == 0) {
        if raw.is_empty() {
            continue;
        }
        let Some(tab) = raw.iter().position(|byte| *byte == b'\t') else {
            return Err("git ls-tree returned a malformed entry".to_string());
        };
        let meta = std::str::from_utf8(&raw[..tab])
            .map_err(|_| "git ls-tree returned a non-UTF-8 entry".to_string())?;
        let mut parts = meta.split_whitespace();
        let (Some(mode), Some(kind), Some(oid), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err("git ls-tree returned a malformed entry".to_string());
        };
        if kind != "blob" || !matches!(mode, "100644" | "100755") || !valid_oid(oid) {
            return Err(format!(
                "unsupported tree entry (mode {mode}, type {kind}); only regular files are \
                 checked out"
            ));
        }
        let path = safe_tree_path(&raw[tab + 1..])?;
        entries.push((path, oid.to_string(), mode == "100755"));
    }
    let mut count = 0usize;
    for (path, oid, executable) in entries {
        let content = git_output(gitdir, &["cat-file", "blob", &oid], None)?;
        let destination = target.join(&path);
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("create {}: {error}", parent.display()))?;
        }
        if destination.exists() {
            std::fs::remove_file(&destination)
                .map_err(|error| format!("replace {}: {error}", destination.display()))?;
        }
        std::fs::write(&destination, &content)
            .map_err(|error| format!("write {}: {error}", destination.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = if executable { 0o755 } else { 0o644 };
            let _ = std::fs::set_permissions(
                &destination,
                std::fs::Permissions::from_mode(mode),
            );
        }
        count += 1;
    }
    Ok(count)
}

/// Install a validated clone package into `target` and return its local config.
pub fn install_clone(
    target: &Path,
    package_bytes: &[u8],
    expected_repo: &str,
    address: &str,
    user: &str,
    client: &str,
) -> Result<LocalConfig, String> {
    let (manifest, pack) = verify_package(package_bytes)?;
    if !manifest.repo.eq_ignore_ascii_case(expected_repo) {
        return Err(format!(
            "package is for repository '{}', not '{expected_repo}'",
            manifest.repo
        ));
    }
    let created_target = !target.exists();
    if target.exists() {
        if !target.is_dir() {
            return Err(format!("clone target '{}' is not a directory", target.display()));
        }
        let mut entries = std::fs::read_dir(target)
            .map_err(|error| format!("read clone target {}: {error}", target.display()))?;
        if entries.next().is_some() {
            return Err(format!("clone target '{}' is not empty", target.display()));
        }
    } else {
        std::fs::create_dir_all(target)
            .map_err(|error| format!("create clone target {}: {error}", target.display()))?;
    }
    let result = (|| -> Result<LocalConfig, String> {
        let gitdir = git_dir(target);
        install_objects(&gitdir, &manifest, &pack)?;
        let default_oid = manifest
            .default_branch
            .as_ref()
            .and_then(|name| {
                manifest
                    .refs
                    .iter()
                    .find(|entry| &entry.name == name)
                    .map(|entry| entry.oid.clone())
            })
            .or_else(|| {
                manifest
                    .refs
                    .iter()
                    .find(|entry| entry.name.starts_with("refs/heads/"))
                    .map(|entry| entry.oid.clone())
            });
        if let Some(oid) = default_oid {
            checkout_tree(&gitdir, target, &oid)?;
        }
        let config = LocalConfig {
            repo: manifest.repo.clone(),
            default_branch: manifest.default_branch.clone(),
            address: address.to_string(),
            user: user.to_string(),
            client: client.to_string(),
        };
        save_local(target, &config)?;
        let spec = client_spec_text(client, user, &manifest.repo, target);
        std::fs::write(client_spec_path(target), spec)
            .map_err(|error| format!("write local client specification: {error}"))?;
        Ok(config)
    })();
    if result.is_err() {
        if created_target {
            let _ = std::fs::remove_dir_all(target);
        } else {
            if let Ok(entries) = std::fs::read_dir(target) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        let _ = std::fs::remove_dir_all(path);
                    } else {
                        let _ = std::fs::remove_file(path);
                    }
                }
            }
        }
    }
    result
}

/// Compute the digest of a local pack file.
pub fn file_sha256(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|error| format!("read {}: {error}", path.display()))?;
    if bytes.len() > MAX_PACKAGE_BYTES {
        return Err(format!(
            "pack {} is {} bytes; the limit is {MAX_PACKAGE_BYTES} bytes",
            path.display(),
            bytes.len()
        ));
    }
    Ok(sha256_hex(&bytes))
}

/// Read a local config's refs for transfer summaries.
pub fn local_refs(gitdir: &Path) -> Result<Vec<PackageRef>, String> {
    let text = String::from_utf8(git_output(
        gitdir,
        &[
            "for-each-ref",
            "--format=%(objectname) %(refname)",
            "refs/heads",
            "refs/tags",
        ],
        None,
    )?)
    .map_err(|_| "git returned non-UTF-8 refs".to_string())?;
    let mut refs = Vec::new();
    for line in text.lines() {
        let Some((oid, name)) = line.trim().split_once(' ') else {
            continue;
        };
        if valid_oid(oid) && valid_ref_name(name) {
            refs.push(PackageRef {
                oid: oid.to_string(),
                name: name.to_string(),
            });
        }
    }
    refs.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(refs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dvcs::{encode_package, PackageManifest};

    fn scratch(tag: &str) -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "forcecraft-dvcs-client-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn run_git(cwd: &Path, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "tester@example.invalid")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "tester@example.invalid")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn sample_package(root: &Path) -> Vec<u8> {
        let bare = root.join("source.git");
        git_init_bare(&bare).unwrap();
        let work = root.join("work");
        std::fs::create_dir_all(&work).unwrap();
        run_git(&work, &["init", "-q", "-b", "main"]);
        std::fs::write(work.join("hello.txt"), b"hello\n").unwrap();
        std::fs::create_dir_all(work.join("sub")).unwrap();
        std::fs::write(work.join("sub/world.txt"), b"world\n").unwrap();
        run_git(&work, &["add", "."]);
        run_git(&work, &["commit", "-q", "-m", "first"]);
        run_git(&work, &["push", "-q", bare.to_str().unwrap(), "HEAD:refs/heads/main"]);
        let oid = String::from_utf8(
            git_output(&bare, &["rev-parse", "refs/heads/main"], None).unwrap(),
        )
        .unwrap()
        .trim()
        .to_string();
        let oids = [oid.as_str()];
        let mut input = String::new();
        for value in oids {
            input.push_str(value);
            input.push('\n');
        }
        let pack = git_output(
            &bare,
            &["pack-objects", "--stdout", "--revs"],
            Some(input.as_bytes()),
        )
        .unwrap();
        let count = String::from_utf8(
            git_output(
                &bare,
                &["rev-list", "--objects", "--stdin"],
                Some(input.as_bytes()),
            )
            .unwrap(),
        )
        .unwrap()
        .lines()
        .count() as u64;
        let manifest = PackageManifest {
            repo: "//depot/repo/alpha".to_string(),
            default_branch: Some("refs/heads/main".to_string()),
            refs: vec![PackageRef {
                oid,
                name: "refs/heads/main".to_string(),
            }],
            object_count: count,
            pack_bytes: pack.len() as u64,
            sha256: sha256_hex(&pack),
        };
        encode_package(&manifest, &pack).unwrap()
    }

    #[test]
    fn clone_package_produces_files_refs_config_and_client_spec() {
        let root = scratch("clone");
        let package = sample_package(&root);
        let target = root.join("checkout");
        let config = install_clone(
            &target,
            &package,
            "//depot/repo/alpha",
            "127.0.0.1:1666",
            "alice",
            "ws1",
        )
        .unwrap();
        assert_eq!(config.repo, "//depot/repo/alpha");
        assert_eq!(config.default_branch.as_deref(), Some("refs/heads/main"));
        assert_eq!(std::fs::read(target.join("hello.txt")).unwrap(), b"hello\n");
        assert_eq!(
            std::fs::read(target.join("sub/world.txt")).unwrap(),
            b"world\n"
        );
        assert!(client_spec_path(&target).is_file());
        let spec = std::fs::read_to_string(client_spec_path(&target)).unwrap();
        assert!(spec.contains("Client:\tws1"), "{spec}");
        assert!(spec.contains("//depot/repo/alpha/... //ws1/..."), "{spec}");
        let head = String::from_utf8(
            git_output(&git_dir(&target), &["rev-parse", "refs/heads/main"], None).unwrap(),
        )
        .unwrap();
        assert_eq!(head.trim().len(), 40);
        let remote = String::from_utf8(
            git_output(
                &git_dir(&target),
                &["rev-parse", "refs/remotes/origin/main"],
                None,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(remote, head);
        assert_eq!(load_local(&target).unwrap(), config);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn invalid_package_or_non_empty_target_leaves_no_partial_clone() {
        let root = scratch("refuse");
        let package = sample_package(&root);
        let mut bad = package.clone();
        let last = bad.len() - 1;
        bad[last] ^= 0xff;
        let target = root.join("bad-target");
        let error = install_clone(
            &target,
            &bad,
            "//depot/repo/alpha",
            "127.0.0.1:1666",
            "alice",
            "ws1",
        )
        .unwrap_err();
        assert!(error.contains("digest mismatch"), "{error}");
        assert!(!target.exists());

        let occupied = root.join("occupied");
        std::fs::create_dir_all(&occupied).unwrap();
        std::fs::write(occupied.join("keep.txt"), b"keep").unwrap();
        let error = install_clone(
            &occupied,
            &package,
            "//depot/repo/alpha",
            "127.0.0.1:1666",
            "alice",
            "ws1",
        )
        .unwrap_err();
        assert!(error.contains("not empty"), "{error}");
        assert_eq!(std::fs::read(occupied.join("keep.txt")).unwrap(), b"keep");
        let _ = std::fs::remove_dir_all(&root);
    }
}
