use std::{
    fs,
    io::{self, Write as _},
    path::Path,
};

use rcgen::KeyPair;
use tokio_rustls::TlsAcceptor;

fn keep(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = fs::File::options();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let next = path.with_extension("next");
    let mut file = options
        .write(true)
        .create(true)
        .truncate(true)
        .open(&next)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(next, path)
}

pub(super) fn load(directory: &Path) -> io::Result<(TlsAcceptor, String)> {
    let folder = directory.join("phone");
    fs::create_dir_all(&folder)?;
    let path = folder.join("home-p256.key");
    let key = match fs::read(&path) {
        Ok(bytes) => KeyPair::try_from(bytes.as_slice()).map_err(io::Error::other)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let key =
                KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).map_err(io::Error::other)?;
            keep(&path, &key.serialize_der())?;
            key
        }
        Err(error) => return Err(error),
    };
    orbist_mobile::tls::server(&key).map_err(io::Error::other)
}

#[test]
fn native_identity_survives_restart() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let (_, first) = load(dir.path())?;
    assert_eq!(load(dir.path())?.1, first);
    Ok(())
}
