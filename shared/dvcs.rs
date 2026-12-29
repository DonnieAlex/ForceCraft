//! Versioned repository package and shared validation rules.
//!
//! A package is a small text manifest followed by a blank line and a Git pack.
//! The marker names the format version explicitly so an unknown marker is
//! refused instead of guessed. The manifest records the repository, refs,
//! default branch, object count, pack byte count and a SHA-256 digest over the
//! pack bytes. The package carries no credentials, paths or server settings.

use sha2::{Digest, Sha256};

/// First line of every repository package. A different marker or version is
/// refused explicitly by [`parse_package`].
pub const PACKAGE_MARKER: &str = "forcecraft-repo-package 1";

/// Upper bounds checked before a package is accepted.
pub const MAX_PACKAGE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
pub const MAX_PACKAGE_OBJECTS: u64 = 100_000;
pub const MAX_PACKAGE_REFS: usize = 4096;

/// One advertised ref in a package manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageRef {
    pub oid: String,
    pub name: String,
}

/// Parsed package manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageManifest {
    pub repo: String,
    pub default_branch: Option<String>,
    pub refs: Vec<PackageRef>,
    pub object_count: u64,
    pub pack_bytes: u64,
    pub sha256: String,
}

/// Parse result carrying the manifest and the exact pack bytes.
#[derive(Debug)]
pub struct ParsedPackage<'a> {
    pub manifest: PackageManifest,
    pub pack: &'a [u8],
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(data);
    hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A repository name is a `//` depot path with at least two safe components.
pub fn valid_repo_name(name: &str) -> bool {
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

/// A transferable ref is a branch or tag with a safe full name.
pub fn valid_ref_name(name: &str) -> bool {
    if name.len() > 1024 || !(name.starts_with("refs/heads/") || name.starts_with("refs/tags/")) {
        return false;
    }
    if name.contains("..")
        || name.contains("@{")
        || name.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\' | '\0')
        })
    {
        return false;
    }
    name.split('/').all(|component| {
        !component.is_empty()
            && component != "."
            && component != ".."
            && !component.starts_with('.')
            && !component.ends_with(".lock")
    })
}

pub fn valid_oid(oid: &str) -> bool {
    (oid.len() == 40 || oid.len() == 64) && oid.chars().all(|c| c.is_ascii_hexdigit())
}

/// Render the manifest header, including the blank separator line.
pub fn encode_header(manifest: &PackageManifest) -> Result<String, String> {
    validate_manifest(manifest)?;
    let mut out = String::new();
    out.push_str(PACKAGE_MARKER);
    out.push('\n');
    out.push_str(&format!("repo {}\n", manifest.repo));
    out.push_str(&format!(
        "default-branch {}\n",
        manifest.default_branch.as_deref().unwrap_or("-")
    ));
    for entry in &manifest.refs {
        out.push_str(&format!("ref {} {}\n", entry.oid, entry.name));
    }
    out.push_str(&format!("objects {}\n", manifest.object_count));
    out.push_str(&format!("pack-bytes {}\n", manifest.pack_bytes));
    out.push_str(&format!("sha256 {}\n", manifest.sha256));
    out.push('\n');
    Ok(out)
}

/// Build a complete package from a manifest and pack bytes.
pub fn encode_package(manifest: &PackageManifest, pack: &[u8]) -> Result<Vec<u8>, String> {
    if manifest.pack_bytes != pack.len() as u64 {
        return Err(format!(
            "package manifest declares {} pack bytes but the pack has {}",
            manifest.pack_bytes,
            pack.len()
        ));
    }
    let digest = sha256_hex(pack);
    if manifest.sha256 != digest {
        return Err("package manifest digest does not match the pack".to_string());
    }
    let header = encode_header(manifest)?;
    if header.len() > MAX_MANIFEST_BYTES {
        return Err(format!(
            "package manifest is {} bytes; the limit is {} bytes",
            header.len(),
            MAX_MANIFEST_BYTES
        ));
    }
    if pack.len() > MAX_PACKAGE_BYTES {
        return Err(format!(
            "package pack is {} bytes; the limit is {} bytes",
            pack.len(),
            MAX_PACKAGE_BYTES
        ));
    }
    let mut out = Vec::with_capacity(header.len() + pack.len());
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(pack);
    Ok(out)
}

fn validate_manifest(manifest: &PackageManifest) -> Result<(), String> {
    if !valid_repo_name(&manifest.repo) {
        return Err(format!("invalid repository name '{}'", manifest.repo));
    }
    if manifest.refs.len() > MAX_PACKAGE_REFS {
        return Err(format!(
            "package has {} refs; the limit is {}",
            manifest.refs.len(),
            MAX_PACKAGE_REFS
        ));
    }
    if manifest.object_count > MAX_PACKAGE_OBJECTS {
        return Err(format!(
            "package declares {} objects; the limit is {}",
            manifest.object_count, MAX_PACKAGE_OBJECTS
        ));
    }
    if manifest.pack_bytes > MAX_PACKAGE_BYTES as u64 {
        return Err(format!(
            "package pack is {} bytes; the limit is {} bytes",
            manifest.pack_bytes, MAX_PACKAGE_BYTES
        ));
    }
    let mut seen = std::collections::HashSet::new();
    for entry in &manifest.refs {
        if !valid_oid(&entry.oid) {
            return Err(format!("invalid object id '{}' for {}", entry.oid, entry.name));
        }
        if !valid_ref_name(&entry.name) {
            return Err(format!("invalid ref name '{}'", entry.name));
        }
        if !seen.insert(entry.name.as_str()) {
            return Err(format!("ref '{}' appears more than once", entry.name));
        }
    }
    if let Some(branch) = &manifest.default_branch {
        if !valid_ref_name(branch) {
            return Err(format!("invalid default branch '{branch}'"));
        }
        if !manifest.refs.iter().any(|entry| &entry.name == branch) {
            return Err(format!(
                "default branch '{branch}' is not present in the package refs"
            ));
        }
    }
    if manifest.sha256.len() != 64
        || !manifest.sha256.chars().all(|c| c.is_ascii_hexdigit())
    {
        return Err("package sha256 is not a 64-digit hex digest".to_string());
    }
    Ok(())
}

/// Parse and validate a complete package, including the pack digest and size.
pub fn parse_package(bytes: &[u8]) -> Result<ParsedPackage<'_>, String> {
    if bytes.len() > MAX_PACKAGE_BYTES + MAX_MANIFEST_BYTES {
        return Err(format!(
            "package is {} bytes; the limit is {} bytes",
            bytes.len(),
            MAX_PACKAGE_BYTES + MAX_MANIFEST_BYTES
        ));
    }
    let split = bytes
        .windows(2)
        .position(|window| window == b"\n\n")
        .ok_or_else(|| "package is missing the blank line after its manifest".to_string())?;
    if split > MAX_MANIFEST_BYTES {
        return Err(format!(
            "package manifest is {} bytes; the limit is {} bytes",
            split,
            MAX_MANIFEST_BYTES
        ));
    }
    let header = std::str::from_utf8(&bytes[..split])
        .map_err(|_| "package manifest is not valid UTF-8".to_string())?;
    let pack = &bytes[split + 2..];
    if pack.len() > MAX_PACKAGE_BYTES {
        return Err(format!(
            "package pack is {} bytes; the limit is {} bytes",
            pack.len(),
            MAX_PACKAGE_BYTES
        ));
    }
    let mut lines = header.lines();
    let marker = lines
        .next()
        .ok_or_else(|| "package manifest is empty".to_string())?;
    if marker != PACKAGE_MARKER {
        return Err(format!(
            "unsupported repository package marker '{marker}'; expected '{PACKAGE_MARKER}'"
        ));
    }
    let mut repo: Option<String> = None;
    let mut default_branch: Option<Option<String>> = None;
    let mut refs: Vec<PackageRef> = Vec::new();
    let mut object_count: Option<u64> = None;
    let mut pack_bytes: Option<u64> = None;
    let mut sha256: Option<String> = None;
    for line in lines {
        if line.is_empty() {
            return Err("package manifest contains an unexpected blank line".to_string());
        }
        let (field, value) = line
            .split_once(' ')
            .ok_or_else(|| format!("malformed package manifest line '{line}'"))?;
        match field {
            "repo" => {
                if repo.replace(value.to_string()).is_some() {
                    return Err("package manifest repeats the repo field".to_string());
                }
            }
            "default-branch" => {
                if default_branch.is_some() {
                    return Err("package manifest repeats the default-branch field".to_string());
                }
                default_branch = Some(if value == "-" {
                    None
                } else {
                    Some(value.to_string())
                });
            }
            "ref" => {
                let mut parts = value.split_whitespace();
                let (Some(oid), Some(name), None) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    return Err(format!("malformed package ref line '{line}'"));
                };
                if refs.len() >= MAX_PACKAGE_REFS {
                    return Err(format!(
                        "package has more than {} refs",
                        MAX_PACKAGE_REFS
                    ));
                }
                refs.push(PackageRef {
                    oid: oid.to_string(),
                    name: name.to_string(),
                });
            }
            "objects" => {
                if object_count.is_some() {
                    return Err("package manifest repeats the objects field".to_string());
                }
                let parsed = value
                    .parse::<u64>()
                    .map_err(|_| format!("invalid object count '{value}'"))?;
                if parsed > MAX_PACKAGE_OBJECTS {
                    return Err(format!(
                        "package declares {parsed} objects; the limit is {MAX_PACKAGE_OBJECTS}"
                    ));
                }
                object_count = Some(parsed);
            }
            "pack-bytes" => {
                if pack_bytes.is_some() {
                    return Err("package manifest repeats the pack-bytes field".to_string());
                }
                pack_bytes = Some(
                    value
                        .parse::<u64>()
                        .map_err(|_| format!("invalid pack byte count '{value}'"))?,
                );
            }
            "sha256" => {
                if sha256.replace(value.to_string()).is_some() {
                    return Err("package manifest repeats the sha256 field".to_string());
                }
            }
            other => {
                return Err(format!("unknown package manifest field '{other}'"));
            }
        }
    }
    let manifest = PackageManifest {
        repo: repo.ok_or_else(|| "package manifest is missing the repo field".to_string())?,
        default_branch: default_branch
            .ok_or_else(|| "package manifest is missing the default-branch field".to_string())?,
        refs,
        object_count: object_count
            .ok_or_else(|| "package manifest is missing the objects field".to_string())?,
        pack_bytes: pack_bytes
            .ok_or_else(|| "package manifest is missing the pack-bytes field".to_string())?,
        sha256: sha256.ok_or_else(|| "package manifest is missing the sha256 field".to_string())?,
    };
    validate_manifest(&manifest)?;
    if manifest.pack_bytes != pack.len() as u64 {
        return Err(format!(
            "package manifest declares {} pack bytes but the package carries {}",
            manifest.pack_bytes,
            pack.len()
        ));
    }
    let actual = sha256_hex(pack);
    if actual != manifest.sha256.to_ascii_lowercase() {
        return Err(format!(
            "package pack digest mismatch: manifest {} but pack is {}",
            manifest.sha256, actual
        ));
    }
    Ok(ParsedPackage { manifest, pack })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_pack() -> Vec<u8> {
        b"PACK".to_vec()
    }

    fn sample_manifest(pack: &[u8]) -> PackageManifest {
        PackageManifest {
            repo: "//depot/repo/alpha".to_string(),
            default_branch: Some("refs/heads/main".to_string()),
            refs: vec![PackageRef {
                oid: "a".repeat(40),
                name: "refs/heads/main".to_string(),
            }],
            object_count: 1,
            pack_bytes: pack.len() as u64,
            sha256: sha256_hex(pack),
        }
    }

    #[test]
    fn package_round_trips_and_checks_digest_and_size() {
        let pack = sample_pack();
        let manifest = sample_manifest(&pack);
        let bytes = encode_package(&manifest, &pack).unwrap();
        let parsed = parse_package(&bytes).unwrap();
        assert_eq!(parsed.manifest, manifest);
        assert_eq!(parsed.pack, pack.as_slice());

        let mut bad = bytes.clone();
        let last = bad.len() - 1;
        bad[last] ^= 0xff;
        assert!(parse_package(&bad).unwrap_err().contains("digest mismatch"));
    }

    #[test]
    fn unknown_marker_and_bad_fields_are_refused_explicitly() {
        let pack = sample_pack();
        let manifest = sample_manifest(&pack);
        let bytes = encode_package(&manifest, &pack).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        let unknown = text.replacen(PACKAGE_MARKER, "forcecraft-repo-package 99", 1);
        let error = parse_package(unknown.as_bytes()).err().unwrap();
        assert!(error.contains("unsupported repository package marker"), "{error}");

        let missing = text.replace("objects 1\n", "");
        let error = parse_package(missing.as_bytes()).err().unwrap();
        assert!(error.contains("missing the objects field"), "{error}");

        let bad_ref = text.replace("refs/heads/main", "refs/notes/main");
        let error = parse_package(bad_ref.as_bytes()).err().unwrap();
        assert!(error.contains("invalid ref name"), "{error}");
    }

    #[test]
    fn manifest_validation_rejects_unsafe_names_and_duplicate_refs() {
        let pack = sample_pack();
        let mut manifest = sample_manifest(&pack);
        manifest.repo = "//depot/../alpha".to_string();
        assert!(encode_package(&manifest, &pack).is_err());

        let mut manifest = sample_manifest(&pack);
        manifest.refs.push(manifest.refs[0].clone());
        assert!(encode_package(&manifest, &pack).is_err());

        let mut manifest = sample_manifest(&pack);
        manifest.default_branch = Some("refs/heads/missing".to_string());
        assert!(encode_package(&manifest, &pack).is_err());
    }

    #[test]
    fn empty_package_with_no_refs_is_valid() {
        let pack: Vec<u8> = Vec::new();
        let manifest = PackageManifest {
            repo: "//depot/repo/empty".to_string(),
            default_branch: None,
            refs: Vec::new(),
            object_count: 0,
            pack_bytes: 0,
            sha256: sha256_hex(&[]),
        };
        let bytes = encode_package(&manifest, &pack).unwrap();
        let parsed = parse_package(&bytes).unwrap();
        assert!(parsed.manifest.refs.is_empty());
        assert!(parsed.pack.is_empty());
    }
}
