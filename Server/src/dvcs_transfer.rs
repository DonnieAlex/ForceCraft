//! Server-side repository package building and repository directory helpers.
//!
//! Repository storage stays the existing bare repository under
//! `<root>/graph/<relative>.git`. These helpers only read it to build a
//! versioned package or initialize a new bare directory; ref updates live in
//! the push handler.

use crate::dvcs::{
    encode_package, parse_package, sha256_hex, valid_oid, valid_ref_name, valid_repo_name,
    PackageManifest, PackageRef, MAX_PACKAGE_BYTES, MAX_PACKAGE_OBJECTS,
};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A complete package ready to send over the session.
#[derive(Debug)]
pub struct BuiltPackage {
    pub manifest: PackageManifest,
    pub bytes: Vec<u8>,
}

fn safe_rel_path(path: &str) -> Option<String> {
    let rel = path.trim_start_matches('/');
    if rel.is_empty() {
        return None;
    }
    for component in rel.split('/') {
        if component.is_empty()
            || component == "."
            || component == ".."
            || component.contains('\\')
            || component.contains(':')
            || component.contains('\0')
        {
            return None;
        }
    }
    Some(rel.to_string())
}

/// Absolute bare repository directory for a validated repository name.
pub fn gitdir_for(root: &str, repo: &str) -> Result<String, String> {
    if !valid_repo_name(repo) {
        return Err(format!(
            "invalid repository name '{repo}'; use a // depot path with at least two \
             components, such as //depot/repo/name"
        ));
    }
    let rel = safe_rel_path(repo.trim_start_matches("//"))
        .ok_or_else(|| format!("invalid repository name '{repo}'"))?;
    Ok(format!("{root}/graph/{rel}.git"))
}

/// Create a new bare repository directory. An existing directory is left as
/// is after confirming that it looks like a Git directory.
pub fn init_bare_repository(root: &str, repo: &str) -> Result<String, String> {
    let gitdir = gitdir_for(root, repo)?;
    let path = Path::new(&gitdir);
    if path.join("HEAD").is_file() {
        return Ok(gitdir);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("create repository parent: {error}"))?;
    }
    let existed = path.exists();
    let output = Command::new("git")
        .args(["init", "--bare", "--quiet", &gitdir])
        .output()
        .map_err(|error| format!("git is not available: {error}"))?;
    if !output.status.success() {
        if !existed {
            let _ = std::fs::remove_dir_all(path);
        }
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!(
            "git init --bare failed{}",
            if stderr.is_empty() {
                String::new()
            } else {
                format!(": {stderr}")
            }
        ));
    }
    if !path.join("HEAD").is_file() {
        return Err("git init --bare did not create a repository directory".to_string());
    }
    Ok(gitdir)
}

fn git_with_input(
    gitdir: &str,
    args: &[&str],
    input: Option<&[u8]>,
) -> Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>), String> {
    let mut command = Command::new("git");
    command.arg(format!("--git-dir={gitdir}")).args(args);
    command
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
            let _ = stdin.write_all(data);
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|error| format!("wait for git: {error}"))?;
    Ok((output.status, output.stdout, output.stderr))
}

fn git_text(gitdir: &str, args: &[&str], input: Option<&[u8]>) -> Result<String, String> {
    let (status, stdout, stderr) = git_with_input(gitdir, args, input)?;
    if !status.success() {
        let message = String::from_utf8_lossy(&stderr).trim().to_string();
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
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

/// Advertised refs under `refs/heads/` and `refs/tags/`.
pub fn list_refs(gitdir: &str) -> Result<Vec<PackageRef>, String> {
    let text = git_text(
        gitdir,
        &[
            "for-each-ref",
            "--format=%(objectname) %(refname)",
            "refs/heads",
            "refs/tags",
        ],
        None,
    )?;
    let mut refs = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((oid, name)) = line.split_once(' ') else {
            return Err(format!("git returned a malformed ref line '{line}'"));
        };
        if !valid_oid(oid) || !valid_ref_name(name) {
            return Err(format!("git returned an invalid ref line '{line}'"));
        }
        refs.push(PackageRef {
            oid: oid.to_string(),
            name: name.to_string(),
        });
    }
    refs.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(refs)
}

fn resolve_default_branch(
    gitdir: &str,
    hint: &str,
    refs: &[PackageRef],
) -> Result<Option<String>, String> {
    let exists = |name: &str| refs.iter().any(|entry| entry.name == name);
    let hint = hint.trim();
    if !hint.is_empty() {
        let candidate = if hint.starts_with("refs/") {
            hint.to_string()
        } else {
            format!("refs/heads/{hint}")
        };
        if exists(&candidate) {
            return Ok(Some(candidate));
        }
    }
    if let Ok(head) = git_text(gitdir, &["symbolic-ref", "HEAD"], None) {
        let head = head.trim();
        if exists(head) {
            return Ok(Some(head.to_string()));
        }
    }
    for candidate in ["refs/heads/master", "refs/heads/main"] {
        if exists(candidate) {
            return Ok(Some(candidate.to_string()));
        }
    }
    Ok(refs
        .iter()
        .find(|entry| entry.name.starts_with("refs/heads/"))
        .map(|entry| entry.name.clone()))
}

fn count_objects(gitdir: &str, oids: &[&str]) -> Result<u64, String> {
    if oids.is_empty() {
        return Ok(0);
    }
    let mut input = String::new();
    for oid in oids {
        input.push_str(oid);
        input.push('\n');
    }
    let mut child = Command::new("git")
        .arg(format!("--git-dir={gitdir}"))
        .args(["rev-list", "--objects", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("git is not available: {error}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "git rev-list produced no stdout".to_string())?;
    let mut reader = BufReader::new(stdout);
    let mut count = 0u64;
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|error| format!("read git rev-list output: {error}"))?;
        if read == 0 {
            break;
        }
        count += 1;
        if count > MAX_PACKAGE_OBJECTS {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "repository has more than {MAX_PACKAGE_OBJECTS} objects; the package limit is \
                 {MAX_PACKAGE_OBJECTS}"
            ));
        }
    }
    drop(reader);
    let status = child
        .wait()
        .map_err(|error| format!("wait for git rev-list: {error}"))?;
    if !status.success() {
        let mut stderr = String::new();
        if let Some(mut pipe) = child.stderr.take() {
            let _ = pipe.read_to_string(&mut stderr);
        }
        return Err(format!(
            "git rev-list failed{}",
            if stderr.trim().is_empty() {
                String::new()
            } else {
                format!(": {}", stderr.trim())
            }
        ));
    }
    Ok(count)
}

fn pack_objects(gitdir: &str, oids: &[&str]) -> Result<Vec<u8>, String> {
    let mut input = String::new();
    for oid in oids {
        input.push_str(oid);
        input.push('\n');
    }
    let mut child = Command::new("git")
        .arg(format!("--git-dir={gitdir}"))
        .args(["pack-objects", "--stdout", "--revs"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("git is not available: {error}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "git pack-objects produced no stdout".to_string())?;
    let mut pack = Vec::new();
    stdout
        .take(MAX_PACKAGE_BYTES as u64 + 1)
        .read_to_end(&mut pack)
        .map_err(|error| format!("read git pack-objects output: {error}"))?;
    if pack.len() > MAX_PACKAGE_BYTES {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!(
            "repository pack is larger than the {MAX_PACKAGE_BYTES}-byte package limit"
        ));
    }
    let mut stderr = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        let _ = pipe.read_to_string(&mut stderr);
    }
    let status = child
        .wait()
        .map_err(|error| format!("wait for git pack-objects: {error}"))?;
    if !status.success() {
        return Err(format!(
            "git pack-objects failed{}",
            if stderr.trim().is_empty() {
                String::new()
            } else {
                format!(": {}", stderr.trim())
            }
        ));
    }
    Ok(pack)
}

/// Build a package containing every branch and tag reachable in `repo`.
pub fn build_package(
    root: &str,
    repo: &str,
    default_branch_hint: &str,
) -> Result<BuiltPackage, String> {
    let gitdir = gitdir_for(root, repo)?;
    if !Path::new(&gitdir).join("HEAD").is_file() {
        return Err(format!(
            "repository directory for {repo} is missing; the bare repository was not created"
        ));
    }
    let refs = list_refs(&gitdir)?;
    let default_branch = resolve_default_branch(&gitdir, default_branch_hint, &refs)?;
    let oids: Vec<&str> = refs.iter().map(|entry| entry.oid.as_str()).collect();
    let object_count = count_objects(&gitdir, &oids)?;
    let pack = pack_objects(&gitdir, &oids)?;
    let manifest = PackageManifest {
        repo: repo.to_string(),
        default_branch,
        refs,
        object_count,
        pack_bytes: pack.len() as u64,
        sha256: sha256_hex(&pack),
    };
    let bytes = encode_package(&manifest, &pack)?;
    Ok(BuiltPackage { manifest, bytes })
}

/// One ref moved by an accepted push.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushUpdate {
    pub name: String,
    pub old: Option<String>,
    pub new: String,
}

/// Result of an accepted push transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushSummary {
    pub updated: Vec<PushUpdate>,
    pub unchanged: usize,
}

struct TempWork {
    path: PathBuf,
}

impl Drop for TempWork {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn temp_work(root: &str, tag: &str) -> Result<TempWork, String> {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let base = Path::new(root).join("tmp");
    std::fs::create_dir_all(&base).map_err(|error| format!("create temp directory: {error}"))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = base.join(format!("dvcs-{tag}-{}-{stamp}-{n}", std::process::id()));
    std::fs::create_dir_all(&path).map_err(|error| format!("create temp directory: {error}"))?;
    Ok(TempWork { path })
}

struct PushLock {
    path: PathBuf,
}

impl Drop for PushLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn acquire_push_lock(gitdir: &str) -> Result<PushLock, String> {
    let path = Path::new(gitdir).join("dvcs-push.lock");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                let _ = writeln!(file, "{}", std::process::id());
                return Ok(PushLock { path });
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                if let Ok(meta) = std::fs::metadata(&path) {
                    if let Ok(modified) = meta.modified() {
                        if modified.elapsed().map(|age| age.as_secs() > 600).unwrap_or(false) {
                            let _ = std::fs::remove_file(&path);
                            continue;
                        }
                    }
                }
                if Instant::now() >= deadline {
                    return Err(
                        "repository is busy with another transfer; retry when it finishes"
                            .to_string(),
                    );
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => return Err(format!("lock repository for push: {error}")),
        }
    }
}

fn count_pack_objects(gitdir: &str) -> Result<u64, String> {
    let pack_dir = Path::new(gitdir).join("objects").join("pack");
    let idx = std::fs::read_dir(&pack_dir)
        .ok()
        .and_then(|entries| {
            entries.flatten().find_map(|entry| {
                let path = entry.path();
                (path.extension().and_then(|ext| ext.to_str()) == Some("idx")).then_some(path)
            })
        });
    let Some(idx) = idx else {
        return Ok(0);
    };
    let idx_s = idx.to_string_lossy().into_owned();
    let text = git_text(gitdir, &["verify-pack", "-v", &idx_s], None)?;
    Ok(text
        .lines()
        .filter(|line| {
            line.split_whitespace()
                .next()
                .map(valid_oid)
                .unwrap_or(false)
        })
        .count() as u64)
}

fn validate_package_in_temp(
    temp_gitdir: &str,
    manifest: &PackageManifest,
    pack: &[u8],
) -> Result<(), String> {
    if !pack.is_empty() {
        let (status, _stdout, stderr) =
            git_with_input(temp_gitdir, &["index-pack", "--stdin", "--strict"], Some(pack))?;
        if !status.success() {
            let message = String::from_utf8_lossy(&stderr).trim().to_string();
            return Err(format!(
                "repository pack failed validation{}",
                if message.is_empty() {
                    String::new()
                } else {
                    format!(": {message}")
                }
            ));
        }
    }
    let pack_objects = count_pack_objects(temp_gitdir)?;
    if pack_objects != manifest.object_count {
        return Err(format!(
            "package manifest declares {} objects but the pack contains {}",
            manifest.object_count, pack_objects
        ));
    }
    for entry in &manifest.refs {
        let kind = git_text(temp_gitdir, &["cat-file", "-t", &entry.oid], None)?
            .trim()
            .to_string();
        if entry.name.starts_with("refs/heads/") && kind != "commit" {
            return Err(format!(
                "ref '{}' must point to a commit, not a {kind}",
                entry.name
            ));
        }
    }
    if !manifest.refs.is_empty() {
        let oids: Vec<&str> = manifest.refs.iter().map(|entry| entry.oid.as_str()).collect();
        count_objects(temp_gitdir, &oids)?;
    }
    Ok(())
}

/// Validate a pushed package and atomically advance the target repository refs.
///
/// The pack is first validated in a temporary repository. Ref updates are
/// fast-forward only and compare-and-swap against the advertised old ids; one
/// transaction moves every accepted ref or none.
pub fn push_package(root: &str, repo: &str, package_bytes: &[u8]) -> Result<PushSummary, String> {
    let parsed = parse_package(package_bytes)?;
    let manifest = &parsed.manifest;
    if !manifest.repo.eq_ignore_ascii_case(repo) {
        return Err(format!(
            "package is for repository '{}', not '{repo}'",
            manifest.repo
        ));
    }
    let gitdir = gitdir_for(root, repo)?;
    if !Path::new(&gitdir).join("HEAD").is_file() {
        return Err(format!(
            "repository directory for {repo} is missing; the bare repository was not created"
        ));
    }
    let work = temp_work(root, "push")?;
    let temp_gitdir = work.path.join("git").to_string_lossy().into_owned();
    let init = Command::new("git")
        .args(["init", "--bare", "--quiet", &temp_gitdir])
        .output()
        .map_err(|error| format!("git is not available: {error}"))?;
    if !init.status.success() {
        return Err(format!(
            "could not create validation repository: {}",
            String::from_utf8_lossy(&init.stderr).trim()
        ));
    }
    validate_package_in_temp(&temp_gitdir, manifest, parsed.pack)?;

    let _lock = acquire_push_lock(&gitdir)?;
    let current = list_refs(&gitdir)?;
    let current_map: HashMap<&str, &str> = current
        .iter()
        .map(|entry| (entry.name.as_str(), entry.oid.as_str()))
        .collect();
    let mut updates: Vec<PushUpdate> = Vec::new();
    let mut unchanged = 0usize;
    for entry in &manifest.refs {
        let old = current_map.get(entry.name.as_str()).map(|oid| (*oid).to_string());
        if old.as_deref() == Some(entry.oid.as_str()) {
            unchanged += 1;
            continue;
        }
        if old.is_some() && entry.name.starts_with("refs/tags/") {
            return Err(format!(
                "tag '{}' would be rewritten from {} to {}; tag updates and deletes are not \
                 supported and no ref was moved",
                entry.name,
                old.as_deref().unwrap_or(""),
                entry.oid
            ));
        }
        updates.push(PushUpdate {
            name: entry.name.clone(),
            old,
            new: entry.oid.clone(),
        });
    }
    if updates.is_empty() {
        return Ok(PushSummary { updated: updates, unchanged });
    }
    if !parsed.pack.is_empty() {
        let (status, _stdout, stderr) =
            git_with_input(&gitdir, &["index-pack", "--stdin", "--strict"], Some(parsed.pack))?;
        if !status.success() {
            return Err(format!(
                "could not install the repository pack: {}; no ref was moved",
                String::from_utf8_lossy(&stderr).trim()
            ));
        }
    }
    for update in &updates {
        if let Some(old) = &update.old {
            if update.name.starts_with("refs/heads/") {
                let (status, _stdout, stderr) = git_with_input(
                    &gitdir,
                    &["merge-base", "--is-ancestor", old, &update.new],
                    None,
                )?;
                if !status.success() {
                    if status.code() == Some(1) {
                        return Err(format!(
                            "non-fast-forward update for {}: old {}, new {}; no ref was moved",
                            update.name, old, update.new
                        ));
                    }
                    return Err(format!(
                        "ancestry check failed for {}: {}; no ref was moved",
                        update.name,
                        String::from_utf8_lossy(&stderr).trim()
                    ));
                }
            }
        }
    }
    let mut input = String::from("start\n");
    for update in &updates {
        let old = update
            .old
            .clone()
            .unwrap_or_else(|| "0".repeat(update.new.len()));
        input.push_str(&format!("update {} {} {}\n", update.name, update.new, old));
    }
    input.push_str("prepare\ncommit\n");
    let (status, _stdout, stderr) =
        git_with_input(&gitdir, &["update-ref", "--stdin"], Some(input.as_bytes()))?;
    if !status.success() {
        let message = String::from_utf8_lossy(&stderr).trim().to_string();
        return Err(format!(
            "ref transaction failed; no ref was moved{}",
            if message.is_empty() {
                String::new()
            } else {
                format!(": {message}")
            }
        ));
    }
    if current.is_empty() {
        if let Some(branch) = manifest.default_branch.as_deref() {
            if updates.iter().any(|update| update.name == branch) {
                let _ = git_with_input(&gitdir, &["symbolic-ref", "HEAD", branch], None);
            }
        }
    }
    Ok(PushSummary { updated: updates, unchanged })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dvcs::{encode_package, parse_package, PackageManifest, PackageRef, PACKAGE_MARKER};

    fn scratch(tag: &str) -> std::path::PathBuf {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "forcecraft-dvcs-server-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn seed_repo(root: &str, repo: &str, branch: &str) -> String {
        let gitdir = init_bare_repository(root, repo).unwrap();
        let work = std::path::Path::new(root).join("seed-work");
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(&work).unwrap();
        let run = |args: &[&str]| {
            let output = Command::new("git")
                .args(args)
                .current_dir(&work)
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
        };
        run(&["init", "-q", "-b", branch]);
        std::fs::write(work.join("alpha.txt"), b"alpha\n").unwrap();
        std::fs::create_dir_all(work.join("dir")).unwrap();
        std::fs::write(work.join("dir/beta.txt"), b"beta\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "first"]);
        std::fs::write(work.join("alpha.txt"), b"alpha two\n").unwrap();
        run(&["add", "alpha.txt"]);
        run(&["commit", "-q", "-m", "second"]);
        run(&["tag", "-a", "v1", "-m", "tag one"]);
        run(&["push", "-q", &gitdir, &format!("HEAD:refs/heads/{branch}")]);
        run(&["push", "-q", &gitdir, "refs/tags/v1:refs/tags/v1"]);
        gitdir
    }

    #[test]
    fn build_package_contains_branches_tags_and_valid_pack() {
        let root = scratch("build");
        let root_s = root.to_string_lossy().into_owned();
        let gitdir = seed_repo(&root_s, "//depot/repo/alpha", "main");
        let built = build_package(&root_s, "//depot/repo/alpha", "").unwrap();
        assert_eq!(built.manifest.repo, "//depot/repo/alpha");
        assert_eq!(built.manifest.default_branch.as_deref(), Some("refs/heads/main"));
        let names: Vec<&str> = built.manifest.refs.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["refs/heads/main", "refs/tags/v1"]);
        assert!(built.manifest.object_count >= 5);
        assert!(built.bytes.starts_with(PACKAGE_MARKER.as_bytes()));
        let parsed = parse_package(&built.bytes).unwrap();
        assert_eq!(parsed.manifest, built.manifest);
        assert_eq!(parsed.pack.len() as u64, built.manifest.pack_bytes);

        let output = Command::new("git")
            .args(["--git-dir", &gitdir, "cat-file", "-t", &built.manifest.refs[0].oid])
            .output()
            .unwrap();
        assert!(output.status.success());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn empty_repository_builds_a_valid_package() {
        let root = scratch("empty");
        let root_s = root.to_string_lossy().into_owned();
        init_bare_repository(&root_s, "//depot/repo/empty").unwrap();
        let built = build_package(&root_s, "//depot/repo/empty", "main").unwrap();
        assert!(built.manifest.refs.is_empty());
        assert_eq!(built.manifest.default_branch, None);
        assert_eq!(built.manifest.object_count, 0);
        let parsed = parse_package(&built.bytes).unwrap();
        assert!(parsed.manifest.refs.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_directory_and_unsafe_name_refuse_explicitly() {
        let root = scratch("missing");
        let root_s = root.to_string_lossy().into_owned();
        let error = build_package(&root_s, "//depot/repo/missing", "").unwrap_err();
        assert!(error.contains("missing"), "{error}");
        assert!(gitdir_for(&root_s, "//depot/../escape").is_err());
        assert!(gitdir_for(&root_s, "depot/repo").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    fn repackage(bytes: &[u8], repo: &str) -> Vec<u8> {
        let parsed = parse_package(bytes).unwrap();
        let mut manifest = parsed.manifest.clone();
        manifest.repo = repo.to_string();
        encode_package(&manifest, parsed.pack).unwrap()
    }

    fn independent_package(tag: &str, body: &[u8]) -> (std::path::PathBuf, Vec<u8>) {
        let src_root = scratch(tag);
        let root_s = src_root.to_string_lossy().into_owned();
        let gitdir = init_bare_repository(&root_s, "//depot/repo/src").unwrap();
        let work = src_root.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let run = |args: &[&str]| {
            let output = Command::new("git")
                .args(args)
                .current_dir(&work)
                .env("GIT_AUTHOR_NAME", "Tester")
                .env("GIT_AUTHOR_EMAIL", "tester@example.invalid")
                .env("GIT_COMMITTER_NAME", "Tester")
                .env("GIT_COMMITTER_EMAIL", "tester@example.invalid")
                .output()
                .unwrap();
            assert!(output.status.success(), "git {args:?}");
        };
        run(&["init", "-q", "-b", "main"]);
        std::fs::write(work.join("file.txt"), body).unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "commit"]);
        run(&["push", "-q", &gitdir, "HEAD:refs/heads/main"]);
        let built = build_package(&root_s, "//depot/repo/src", "main").unwrap();
        (src_root, repackage(&built.bytes, "//depot/repo/dst"))
    }

    #[test]
    fn push_creates_refs_then_fast_forwards_and_rejects_rewrites() {
        let root = scratch("push");
        let root_s = root.to_string_lossy().into_owned();
        init_bare_repository(&root_s, "//depot/repo/dst").unwrap();
        let gitdir = seed_repo(&root_s, "//depot/repo/src", "main");
        let first = build_package(&root_s, "//depot/repo/src", "main").unwrap();
        let first_pkg = repackage(&first.bytes, "//depot/repo/dst");
        let created = push_package(&root_s, "//depot/repo/dst", &first_pkg).unwrap();
        assert_eq!(created.updated.len(), 2);
        assert!(created.updated.iter().all(|update| update.old.is_none()));

        let again = push_package(&root_s, "//depot/repo/dst", &first_pkg).unwrap();
        assert!(again.updated.is_empty());
        assert_eq!(again.unchanged, 2);

        let work = root.join("seed-work");
        let run = |args: &[&str]| {
            let output = Command::new("git")
                .args(args)
                .current_dir(&work)
                .env("GIT_AUTHOR_NAME", "Tester")
                .env("GIT_AUTHOR_EMAIL", "tester@example.invalid")
                .env("GIT_COMMITTER_NAME", "Tester")
                .env("GIT_COMMITTER_EMAIL", "tester@example.invalid")
                .output()
                .unwrap();
            assert!(output.status.success(), "git {args:?}");
        };
        std::fs::write(work.join("alpha.txt"), b"third\n").unwrap();
        run(&["add", "alpha.txt"]);
        run(&["commit", "-q", "-m", "third"]);
        run(&["push", "-q", &gitdir, "HEAD:refs/heads/main"]);
        let second = build_package(&root_s, "//depot/repo/src", "main").unwrap();
        let second_pkg = repackage(&second.bytes, "//depot/repo/dst");
        let advanced = push_package(&root_s, "//depot/repo/dst", &second_pkg).unwrap();
        assert_eq!(advanced.updated.len(), 1);
        assert_eq!(advanced.updated[0].name, "refs/heads/main");
        assert!(advanced.updated[0].old.is_some());
        assert_eq!(advanced.updated[0].new, second.manifest.refs[0].oid);
        assert_eq!(advanced.unchanged, 1);

        let (other_root, other_pkg) = independent_package("push-other", b"other\n");
        let error = push_package(&root_s, "//depot/repo/dst", &other_pkg).unwrap_err();
        assert!(error.contains("rewritten") || error.contains("non-fast-forward"), "{error}");
        let current = list_refs(&gitdir_for(&root_s, "//depot/repo/dst").unwrap()).unwrap();
        let main = current
            .iter()
            .find(|entry| entry.name == "refs/heads/main")
            .unwrap();
        assert_eq!(main.oid, second.manifest.refs[0].oid);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&other_root);
    }

    #[test]
    fn concurrent_push_serializes_and_moves_refs_once() {
        let root = scratch("push-concurrent");
        let root_s = root.to_string_lossy().into_owned();
        init_bare_repository(&root_s, "//depot/repo/dst").unwrap();
        let (root_a, package_a) = independent_package("push-a", b"a\n");
        let (root_b, package_b) = independent_package("push-b", b"b\n");
        let parsed_a = parse_package(&package_a).unwrap().manifest.clone();
        let parsed_b = parse_package(&package_b).unwrap().manifest.clone();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let mut handles = Vec::new();
        for package in [package_a, package_b] {
            let barrier = std::sync::Arc::clone(&barrier);
            let root_s = root_s.clone();
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                push_package(&root_s, "//depot/repo/dst", &package)
            }));
        }
        let results: Vec<Result<PushSummary, String>> =
            handles.into_iter().map(|handle| handle.join().unwrap()).collect();
        let successes = results.iter().filter(|result| result.is_ok()).count();
        let failures = results.iter().filter(|result| result.is_err()).count();
        assert_eq!(successes, 1, "{results:?}");
        assert_eq!(failures, 1, "{results:?}");
        let error = results
            .iter()
            .find_map(|result| result.as_ref().err())
            .unwrap();
        assert!(error.contains("no ref was moved"), "{error}");
        let current = list_refs(&gitdir_for(&root_s, "//depot/repo/dst").unwrap()).unwrap();
        let main = current
            .iter()
            .find(|entry| entry.name == "refs/heads/main")
            .unwrap();
        assert!(
            main.oid == parsed_a.refs[0].oid || main.oid == parsed_b.refs[0].oid,
            "{main:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&root_a);
        let _ = std::fs::remove_dir_all(&root_b);
    }
}
