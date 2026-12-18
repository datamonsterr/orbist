#[cfg(unix)]
#[allow(clippy::unwrap_used, clippy::panic)]
#[path = "support/release.rs"]
mod release;

use orbist_engine::execution::{
    Drain, InstallError, InstallStep, Installation, Phase, ReleaseChannel, UpdateError, UpdateHost,
    cancel_update, check_updates, offer_release, recover_update, register_install, select_channel,
    update_now, update_state, whats_new,
};
use orbist_store::Store;
use sha2::{Digest, Sha256};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

struct Platform {
    os: &'static str,
    signed: bool,
    busy: bool,
    interrupt: bool,
    staged: Vec<u8>,
    swaps: usize,
}

impl UpdateHost for Platform {
    fn target(&self) -> (String, String) {
        (self.os.into(), "x86_64".into())
    }
    fn drain(&mut self) -> Drain {
        if self.busy { Drain::Busy } else { Drain::Quiet }
    }
    fn download(&mut self, url: &str) -> Option<Vec<u8>> {
        Some(url.as_bytes().to_vec())
    }
    fn metadata_signed(&self, _: &str) -> bool {
        true
    }
    fn platform_signed(&self, _: &[u8]) -> bool {
        self.signed
    }
    fn free_bytes(&self) -> u64 {
        u64::MAX
    }
    fn reads_current_data(&self, _: &str) -> bool {
        true
    }
    fn restore(&mut self, _: &str) -> bool {
        false
    }
    fn apply(&mut self, _: &str, step: InstallStep<'_>) -> std::result::Result<(), InstallError> {
        match step {
            InstallStep::Stage(bytes) => self.staged = bytes.to_vec(),
            InstallStep::Swap if std::mem::take(&mut self.interrupt) => {
                return Err(InstallError::Crashed);
            }
            InstallStep::Swap => self.swaps += 1,
            _ => {}
        }
        Ok(())
    }
}

fn setup(store: &mut Store, os: &'static str) -> Result<Platform> {
    register_install(
        store,
        "home",
        Installation {
            version: "1.0.0".into(),
            ..Installation::default()
        },
    )?;
    let artifacts = ["linux","macos","windows"].map(|target| serde_json::json!({
        "os":target,"arch":"x86_64","url":target,"sha256":orbist_fleet::hex(&Sha256::digest(target.as_bytes()))
    }));
    offer_release(store,"home",&serde_json::json!({
        "schemaVersion":1,"minSupportedVersion":"1.0.0","version":"1.1.0-alpha.1","channel":"alpha",
        "releaseNotesUrl":"https://example.invalid/notes","artifacts":artifacts
    }).to_string())?;
    select_channel(store, "home", ReleaseChannel::Alpha)?;
    Ok(Platform {
        os,
        signed: true,
        busy: false,
        interrupt: false,
        staged: vec![],
        swaps: 0,
    })
}

#[test]
fn validate_platform_packages() -> Result<()> {
    for os in ["linux", "macos", "windows"] {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(&dir.path().join("state"))?;
        let mut host = setup(&mut store, os)?;
        check_updates(&mut store, "home")?;
        assert_eq!(update_state(&store, "home")?.phase, Phase::Available);
        select_channel(&mut store, "home", ReleaseChannel::Stable)?;
        update_now(&mut store, "home", &mut host)?;
        assert_eq!(host.staged, [0_u8; 0]);
        select_channel(&mut store, "home", ReleaseChannel::Alpha)?;
        host.busy = true;
        update_now(&mut store, "home", &mut host)?;
        cancel_update(&mut store, "home")?;
        assert_eq!(update_state(&store, "home")?.status[0], "deferred");
        assert!(whats_new(&store, "home", "owner")?.is_none());
        host.busy = false;
        update_now(&mut store, "home", &mut host)?;
        assert_eq!(host.staged, os.as_bytes());
        assert_eq!(host.swaps, 1);
        let notes = whats_new(&store, "home", "owner")?.ok_or("missing notes")?;
        assert_eq!(notes.notes_url, "https://example.invalid/notes");
        assert_eq!(notes.version, "1.1.0-alpha.1");
    }
    #[cfg(unix)]
    {
        use orbist_engine::execution::ReleaseHost;
        use std::{fs, os::unix::fs::PermissionsExt};
        let dir = tempfile::tempdir()?;
        let program = dir.path().join("orbist");
        fs::write(&program, release::script("0.1.0", 0))?;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700))?;
        let release = release::publish(&release::script("0.2.0", 0), false, false)?;
        let mut host = ReleaseHost::new(&program, &release.key)?;
        let mut store = Store::open(&dir.path().join("updates"))?;
        register_install(
            &mut store,
            "local",
            Installation {
                version: "0.1.0".into(),
                ..Installation::default()
            },
        )?;
        let manifest = host.latest(&release.url).ok_or("missing local release")?;
        offer_release(&mut store, "local", &manifest)?;
        update_now(&mut store, "local", &mut host)?;
        assert_eq!(update_state(&store, "local")?.phase, Phase::Admitting);
        assert_eq!(fs::metadata(program)?.permissions().mode() & 0o777, 0o700);
    }
    Ok(())
}

#[test]
fn refuse_untrusted_package() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("state");
    let mut store = Store::open(&path)?;
    let mut host = setup(&mut store, "linux")?;
    for (signed, os, reason) in [
        (false, "linux", "invalid platform signature"),
        (true, "unsupported", "wrong OS"),
    ] {
        host.signed = signed;
        host.os = os;
        update_now(&mut store, "home", &mut host)?;
        assert_eq!(update_state(&store, "home")?.status, [reason]);
        assert_eq!(host.staged, [0_u8; 0]);
    }
    host.os = "linux";
    host.interrupt = true;
    assert!(matches!(
        update_now(&mut store, "home", &mut host),
        Err(UpdateError::Interrupted)
    ));
    drop(store);
    let mut store = Store::open(&path)?;
    assert_eq!(host.swaps, 0);
    assert_eq!(update_state(&store, "home")?.installation.version, "1.0.0");
    recover_update(&mut store, "home", &mut host)?;
    assert_eq!(host.swaps, 1);
    assert_eq!(
        update_state(&store, "home")?.installation.version,
        "1.1.0-alpha.1"
    );
    Ok(())
}
