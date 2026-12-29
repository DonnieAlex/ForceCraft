//! Server-side repository package building and repository directory helpers.
//!
//! Repository storage stays the existing bare repository under
//! `<root>/graph/<relative>.git`. These helpers only read it to build a
//! versioned package or initialize a new bare directory; ref updates live in
//! the push handler.

use crate::dvcs::{
    encode_package, sha256_hex, valid_oid, valid_ref_name, valid_repo_name, PackageManifest,
    PackageRef, MAX_PACKAGE_BYTES, MAX_PACKAGE_OBJECTS,
};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dvcs::{parse_package, PACKAGE_MARKER};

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
}
