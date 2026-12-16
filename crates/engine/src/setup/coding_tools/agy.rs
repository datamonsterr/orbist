use std::{
    fs,
    io::{self, Read, Write},
    time::Duration,
};

use serde::Deserialize;
use sha2::{Digest, Sha512};

use crate::inventory::home_directory;

const MANIFEST: &str =
    "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests";
const LIMIT: u64 = 256 * 1024 * 1024;

#[derive(Deserialize)]
pub(super) struct Release {
    pub version: String,
    pub url: String,
    pub sha512: String,
}

impl Release {
    fn check(&self, pin: &str) -> Result<(), String> {
        orbist_trace::skip!("Vendor release checks precede any artifact request");
        if !self
            .url
            .strip_prefix("https://storage.googleapis.com/antigravity-public/antigravity-cli/")
            .is_some_and(|path| {
                path.split('/').all(|part| {
                    !matches!(part, "" | "." | "..")
                        && part
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"._+-".contains(&c))
                })
            })
            || semver::Version::parse(&self.version).is_err()
            || (pin != "latest" && pin != self.version)
        {
            return Err("no verified agy release for this platform and pin".into());
        }
        Ok(())
    }

    pub(super) fn verify(&self, pin: &str, data: &[u8]) -> Result<(), String> {
        orbist_trace::skip!("Artifact verification exposes no payload bytes");
        self.check(pin)?;
        if self.sha512.len() != 128
            || !self.sha512.is_ascii()
            || Sha512::digest(data)
                .iter()
                .enumerate()
                .any(|(i, b)| u8::from_str_radix(&self.sha512[2 * i..2 * i + 2], 16) != Ok(*b))
        {
            return Err("agy checksum mismatch".into());
        }
        Ok(())
    }
}

fn extract(bytes: &[u8], file: &mut fs::File) -> io::Result<()> {
    orbist_trace::skip!("Unpack only the verified tool executable into a temporary file");
    if !bytes.starts_with(&[0x1f, 0x8b]) {
        return file.write_all(bytes);
    }
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(bytes).take(LIMIT));
    for entry in archive.entries()? {
        let mut entry = entry?;
        if entry.path()?.as_ref() == std::path::Path::new("antigravity")
            && entry.header().entry_type().is_file()
        {
            io::copy(&mut entry, file)?;
            return Ok(());
        }
    }
    Err(io::Error::other("missing agy executable"))
}

pub(super) fn install(pin: &str) -> Result<(), String> {
    orbist_trace::event!("home.agy_download");
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        "linux" => "linux",
        "windows" => "windows",
        _ => return Err("unsupported agy platform".into()),
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        _ => return Err("unsupported agy architecture".into()),
    };
    let suffix = if cfg!(target_env = "musl") {
        "_musl"
    } else {
        ""
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .max_redirects(0)
        .build()
        .into();
    let fetch = |url: &str, limit| {
        agent
            .get(url)
            .call()
            .and_then(|mut r| r.body_mut().with_config().limit(limit).read_to_vec())
            .map_err(|_| "agy download failed")
    };
    let metadata = fetch(&format!("{MANIFEST}/{os}_{arch}{suffix}.json"), 16 * 1024)?;
    let release: Release =
        serde_json::from_slice(&metadata).map_err(|_| "invalid agy release manifest")?;
    release.check(pin)?;
    let bytes = fetch(&release.url, LIMIT)?;
    release.verify(pin, &bytes)?;
    let dir = home_directory()
        .ok_or("cannot locate user home")?
        .join(".local/bin");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut temp = tempfile::NamedTempFile::new_in(&dir).map_err(|e| e.to_string())?;
    extract(&bytes, temp.as_file_mut()).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())?;
    }
    temp.persist(dir.join(format!("agy{}", std::env::consts::EXE_SUFFIX)))
        .map_err(|e| e.to_string())?;
    Ok(())
}
