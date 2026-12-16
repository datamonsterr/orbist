use std::{
    fmt::Write as _,
    fs::{self, File},
    io::{self, ErrorKind, Write},
    path::{Component, Path, PathBuf},
};

use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

pub(super) fn digest(bytes: &[u8]) -> String {
    orbist_trace::skip!("File hashes are private to the local deployment receipt");
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            let _infallible = write!(hex, "{byte:02x}").is_ok();
            hex
        })
}

pub(in crate::setup) fn validate(name: &str) -> io::Result<()> {
    orbist_trace::skip!("Do not log user-controlled destination names");
    if name.contains(['\\', ':', '<', '>', '|', '"', '?', '*'])
        || name.chars().any(char::is_control)
        || name.split('/').any(|part| {
            let lower = part.to_ascii_lowercase();
            let stem = lower.split_once('.').map_or(lower.as_str(), |(s, _)| s);
            part.is_empty()
                || matches!(
                    stem,
                    "con" | "prn" | "aux" | "nul" | "conin$" | "conout$" | "credentials"
                )
                || matches!(
                    stem.as_bytes(),
                    [b'c', b'o', b'm', b'0'..=b'9'] | [b'l', b'p', b't', b'0'..=b'9']
                )
                || part.ends_with(['.', ' '])
                || matches!(
                    lower.as_str(),
                    ".git"
                        | ".ssh"
                        | ".gnupg"
                        | ".aws"
                        | ".env"
                        | "auth.json"
                        | "tokens.json"
                        | "oauth_creds.json"
                        | ".credentials.json"
                        | ".netrc"
                        | ".npmrc"
                        | "id_rsa"
                        | "id_ed25519"
                )
                || lower.starts_with(".env.")
                || matches!(lower.rsplit_once('.'), Some((_, "env" | "pem" | "key")))
        })
    {
        return Err(io::Error::other("invalid or private account path"));
    }
    Ok(())
}

pub(super) fn metadata(path: &Path) -> io::Result<Option<fs::Metadata>> {
    orbist_trace::skip!("Filesystem check is part of the deployment preflight");
    match path.symlink_metadata() {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub(super) fn directory(path: &Path, create: bool) -> io::Result<PathBuf> {
    orbist_trace::skip!("Account directory names may contain private identifiers");
    let mut folder = PathBuf::new();
    for part in std::path::absolute(path)?.components() {
        if part == Component::ParentDir {
            return Err(io::Error::other("parent path in deployment root"));
        }
        folder.push(part);
        if matches!(part, Component::Prefix(_)) {
            continue;
        }
        #[cfg(target_os = "macos")]
        if matches!(folder.to_str(), Some("/var" | "/tmp"))
            && fs::read_link(&folder).is_ok_and(|link| {
                link == Path::new("private").join(folder.file_name().unwrap_or_default())
            })
        {
            folder = folder.canonicalize()?;
        }
        match metadata(&folder)? {
            Some(m) if !m.is_dir() => {
                return Err(io::Error::other("expected an unlinked directory"));
            }
            None if create => {
                #[cfg(unix)]
                let mut builder = fs::DirBuilder::new();
                #[cfg(not(unix))]
                let builder = fs::DirBuilder::new();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    builder.mode(0o700);
                }
                builder.create(&folder)?;
            }
            _ => {}
        }
    }
    Ok(folder)
}

pub(super) fn regular(path: &Path) -> io::Result<bool> {
    orbist_trace::skip!("Receipts and assets must be regular files");
    match metadata(path)? {
        None => Ok(false),
        Some(m) if m.is_file() => Ok(true),
        _ => Err(io::Error::other("unsafe deployment state file")),
    }
}

pub(super) fn lock(state: &Path) -> io::Result<File> {
    orbist_trace::skip!("Serializes changes within the local deployment store");
    let path = state.join("lock");
    regular(&path)?;
    let file = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    file.lock()?;
    Ok(file)
}

pub(super) fn parent(path: &Path) -> io::Result<&Path> {
    orbist_trace::skip!("Path splitting on a validated deployment destination");
    path.parent()
        .ok_or_else(|| io::Error::other("missing deployment directory"))
}

pub(super) fn write(path: &Path, bytes: &[u8], immutable: bool) -> io::Result<()> {
    orbist_trace::skip!("Atomic write within a checked deployment directory");
    let mut tmp = NamedTempFile::new_in(parent(path)?)?;
    tmp.write_all(bytes)?;
    if immutable {
        let mut mode = tmp.as_file().metadata()?.permissions();
        mode.set_readonly(true);
        tmp.as_file().set_permissions(mode)?;
    }
    tmp.as_file().sync_all()?;
    if immutable {
        tmp.persist_noclobber(path)?;
    } else {
        tmp.persist(path)?;
    }
    Ok(())
}

pub(super) fn object(objects: &Path, hash: &str) -> io::Result<PathBuf> {
    orbist_trace::skip!("Never interpolate unchecked receipt paths");
    if hash.len() != 64 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(io::Error::other("invalid asset digest"));
    }
    Ok(objects.join(hash))
}

pub(super) fn verified(path: &Path, hash: &str) -> io::Result<Vec<u8>> {
    orbist_trace::skip!("Verification never records file contents or hashes");
    if regular(path)? {
        let data = fs::read(path)?;
        if digest(&data) == hash {
            return Ok(data);
        }
    }
    Err(io::Error::other("missing or corrupt deployment snapshot"))
}

pub(super) fn shareable(name: &str) -> bool {
    orbist_trace::skip!("Only static skill documentation can be linked across accounts");
    name.starts_with("skills/") && name.ends_with("/SKILL.md")
}

pub(super) fn install(path: &Path, name: &str, objects: &Path, hash: &str) -> io::Result<()> {
    orbist_trace::skip!("Deployment commit reports the number of changed paths");
    let file = object(objects, hash)?;
    let bytes = verified(&file, hash)?;
    let folder = directory(parent(path)?, true)?;
    if shareable(name) {
        let tmp = tempfile::tempdir_in(folder)?;
        let link = tmp.path().join("skill");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&file, &link).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&file, &link).is_ok();
        #[cfg(not(any(unix, windows)))]
        let linked = false;
        if linked && fs::rename(link, path).is_ok() {
            return Ok(());
        }
    }
    write(path, &bytes, false)
}
