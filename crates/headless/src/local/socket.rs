use std::{
    fs, io,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt},
    },
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};

const NAME: &str = "local.sock";

#[cfg(any(target_os = "linux", target_os = "android"))]
const LIMIT: usize = 108;
#[cfg(not(any(target_os = "linux", target_os = "android")))]
const LIMIT: usize = 104;

pub fn local_socket(directory: &Path) -> io::Result<PathBuf> {
    orbist_trace::skip!("Pure path resolution; callers record service and connection outcomes");
    resolve(
        directory,
        Path::new("/tmp"),
        rustix::process::getuid().as_raw(),
        LIMIT,
    )
}

fn resolve(directory: &Path, base: &Path, uid: u32, limit: usize) -> io::Result<PathBuf> {
    orbist_trace::skip!("Pure path resolution; callers record service and connection outcomes");
    let direct = directory.join(NAME);
    if direct.as_os_str().len() < limit {
        return Ok(direct);
    }
    let digest = Sha256::digest(directory.as_os_str().as_bytes());
    let fallback = base.join(format!("orbist-{uid}")).join(format!(
        "{}.sock",
        base16ct::lower::encode_string(&digest[..8])
    ));
    if fallback.as_os_str().len() >= limit {
        return Err(too_long(
            &direct,
            limit,
            "the fallback location is also too long",
        ));
    }
    let parent = fallback.parent().unwrap_or(base);
    secure(parent, uid).map_err(|error| {
        too_long(
            &direct,
            limit,
            &format!("the fallback directory is unusable ({error})"),
        )
    })?;
    Ok(fallback)
}

fn secure(parent: &Path, uid: u32) -> io::Result<()> {
    orbist_trace::skip!("Directory preparation failures surface through the resolver error");
    match fs::DirBuilder::new().mode(0o700).create(parent) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let meta = fs::symlink_metadata(parent)?;
    if !meta.file_type().is_dir() {
        return Err(io::Error::other("not a real directory"));
    }
    if meta.uid() != uid {
        return Err(io::Error::other("not owned by the current user"));
    }
    if meta.mode() & 0o777 != 0o700 {
        return Err(io::Error::other("mode is not 0700"));
    }
    Ok(())
}

fn too_long(path: &Path, limit: usize, reason: &str) -> io::Error {
    orbist_trace::skip!("Builds the error text returned to callers");
    io::Error::other(format!(
        "the local socket path {} is {} bytes, over the {} byte limit, and {reason}; set ORBIST_DATA_DIR to a shorter path or use a shorter home directory",
        path.display(),
        path.as_os_str().len(),
        limit - 1,
    ))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    fn uid() -> u32 {
        rustix::process::getuid().as_raw()
    }

    fn long(root: &Path) -> PathBuf {
        let mut path = root.to_owned();
        while path.as_os_str().len() < 150 {
            path.push("a".repeat(40));
        }
        path
    }

    #[test]
    fn a_short_directory_keeps_its_socket() {
        let socket = resolve(Path::new("/var/orbist"), Path::new("/tmp"), 1, 108).unwrap();
        assert_eq!(socket, Path::new("/var/orbist/local.sock"));
    }

    #[test]
    fn a_long_directory_falls_back_deterministically() {
        let base = tempfile::tempdir().unwrap();
        let directory = long(Path::new("/data"));
        let first = resolve(&directory, base.path(), uid(), 108).unwrap();
        let second = resolve(&directory, base.path(), uid(), 108).unwrap();
        assert_eq!(first, second);
        assert!(first.starts_with(base.path().join(format!("orbist-{}", uid()))));
        assert!(first.as_os_str().len() < 108);
        let mode = fs::metadata(first.parent().unwrap()).unwrap().mode();
        assert_eq!(mode & 0o777, 0o700);
        let other = resolve(&long(Path::new("/other")), base.path(), uid(), 108).unwrap();
        assert_ne!(first, other);
    }

    #[test]
    fn a_fallback_directory_with_a_wrong_mode_is_refused() {
        let base = tempfile::tempdir().unwrap();
        let parent = base.path().join(format!("orbist-{}", uid()));
        fs::create_dir(&parent).unwrap();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
        let error = resolve(&long(Path::new("/data")), base.path(), uid(), 108).unwrap_err();
        assert!(error.to_string().contains("0700"), "{error}");
    }

    #[test]
    fn a_fallback_symlink_is_refused() {
        let base = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        fs::set_permissions(target.path(), fs::Permissions::from_mode(0o700)).unwrap();
        symlink(target.path(), base.path().join(format!("orbist-{}", uid()))).unwrap();
        let error = resolve(&long(Path::new("/data")), base.path(), uid(), 108).unwrap_err();
        assert!(error.to_string().contains("real directory"), "{error}");
    }

    #[test]
    fn a_fallback_owned_by_someone_else_is_refused() {
        let base = tempfile::tempdir().unwrap();
        let owner = rustix::process::getuid().as_raw();
        let error = resolve(&long(Path::new("/data")), base.path(), owner + 1, 108).unwrap_err();
        assert!(error.to_string().contains("owned"), "{error}");
    }

    #[test]
    fn the_failure_names_the_path_length_limit_and_fix() {
        let base = tempfile::tempdir().unwrap();
        let blocker = base.path().join(format!("orbist-{}", uid()));
        fs::write(&blocker, b"").unwrap();
        let directory = long(Path::new("/data"));
        let error = resolve(&directory, base.path(), uid(), 108)
            .unwrap_err()
            .to_string();
        assert!(error.contains(directory.join("local.sock").to_str().unwrap()));
        assert!(error.contains(&directory.join("local.sock").as_os_str().len().to_string()));
        assert!(error.contains("107"));
        assert!(error.contains("ORBIST_DATA_DIR"));
    }

    #[test]
    fn an_oversized_fallback_base_fails() {
        let base = long(Path::new("/base"));
        let error = resolve(&long(Path::new("/data")), &base, uid(), 108).unwrap_err();
        assert!(error.to_string().contains("also too long"));
    }
}
