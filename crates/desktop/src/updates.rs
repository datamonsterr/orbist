use std::{
    env,
    path::{Path, PathBuf},
};

use anyhow::ensure;
use orbist_engine::execution::{
    FeedError, Installation, Phase, ReleaseChannel, ReleaseHost, ReleaseManifest, Upgrade,
    cancel_update, dismiss_whats_new, offer_release, recover_update, register_install,
    release_version, update_now, update_state, whats_new,
};
use orbist_store::Store;
use serde::{Deserialize, Serialize};

const DESKTOP: &str = "desktop";
const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Channel(ReleaseChannel),
    Automatic,
    Check,
    Install,
    Later,
    Notes,
    History,
    Docs(usize, usize),
    Restart,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Preferences {
    pub channel: ReleaseChannel,
    pub automatic: bool,
    pub dismissed: Option<String>,
}

impl Preferences {
    fn visible(&self, version: &str) -> bool {
        orbist_trace::skip!("Pure comparison against a previously dismissed version");
        self.dismissed
            .as_deref()
            .and_then(release_version)
            .is_none_or(|previous| {
                release_version(version).is_some_and(|next| next.cmp_precedence(&previous).is_gt())
            })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    Verification,
    Restart,
    RolledBack,
    Recovery,
    Install,
}

pub(crate) enum Banner {
    Failed(Failure),
    Available(Upgrade, bool),
    Installed(PathBuf),
    Changed(Upgrade),
}

pub(crate) struct Offer {
    version: String,
    raw: String,
    program: PathBuf,
    host: ReleaseHost,
}

impl Preferences {
    pub fn banner(
        &self,
        manifest: &ReleaseManifest,
        packaged: bool,
        keyed: bool,
    ) -> Option<Banner> {
        orbist_trace::skip!("Pure channel, dismissal and install policy for a fetched release");
        (manifest.eligible(VERSION, self.channel) && self.visible(&manifest.version))
            .then(|| Banner::Available(Upgrade::from_manifest(manifest), !packaged && keyed))
    }
}

fn journal() -> anyhow::Result<Store> {
    orbist_trace::skip!("The update operation records its outcome without local paths");
    Ok(Store::open(
        &crate::live::data_dir()?.join("desktop-updates.redb"),
    )?)
}

pub(crate) fn changed() -> anyhow::Result<(Option<Banner>, Option<Upgrade>)> {
    orbist_trace::event!("desktop.upgrade_notice");
    let mut store = journal()?;
    match update_state(&store, DESKTOP)?.phase {
        Phase::Draining => {
            cancel_update(&mut store, DESKTOP)?;
            let history = update_state(&store, DESKTOP)?.history.pop();
            return Ok((Some(Banner::Failed(Failure::Restart)), history));
        }
        Phase::Staged | Phase::Restarting => {
            let program = env::current_exe()?;
            let key = ReleaseHost::configured_key();
            if let Some(key) = key.filter(|_| !ReleaseHost::packaged(&program)) {
                recover_update(&mut store, DESKTOP, &mut ReleaseHost::new(&program, &key)?)?;
                let state = update_state(&store, DESKTOP)?;
                if state.phase == Phase::Admitting
                    && release_version(&state.installation.version) != release_version(VERSION)
                {
                    return Ok((
                        Some(Banner::Installed(program)),
                        state.history.into_iter().rev().nth(1),
                    ));
                }
            }
        }
        _ => {}
    }
    startup(&store, VERSION)
}

fn startup(store: &Store, running: &str) -> anyhow::Result<(Option<Banner>, Option<Upgrade>)> {
    orbist_trace::skip!("Reads the last confirmed upgrade without marking it seen");
    let mut state = update_state(store, DESKTOP)?;
    let mut history = state.history.pop();
    let banner = if !state.admits() {
        Some(Banner::Failed(Failure::Recovery))
    } else if state
        .status
        .first()
        .is_some_and(|status| status == "rolled back")
    {
        Some(Banner::Failed(Failure::RolledBack))
    } else if state.phase == Phase::Admitting
        && release_version(&state.installation.version)
            .zip(release_version(running))
            .is_some_and(|(expected, current)| expected > current)
    {
        history = state.history.pop();
        Some(Banner::Failed(Failure::Restart))
    } else {
        whats_new(store, DESKTOP, DESKTOP)?
            .filter(|upgrade| release_version(&upgrade.version) == release_version(running))
            .map(Banner::Changed)
    };
    Ok((banner, history))
}

fn dismiss(store: &mut Store) -> anyhow::Result<()> {
    orbist_trace::skip!("Only an explicit dismissal marks the current notice seen");
    Ok(dismiss_whats_new(store, DESKTOP, DESKTOP)?)
}

pub(crate) fn dismiss_notice() -> anyhow::Result<()> {
    orbist_trace::event!("desktop.upgrade_notice_dismissed");
    dismiss(&mut journal()?)
}

pub(crate) fn verification_failed(error: &anyhow::Error) -> bool {
    orbist_trace::skip!("Classifies feed errors without exposing URLs or response data");
    matches!(
        error.downcast_ref::<FeedError>(),
        Some(
            FeedError::InvalidSignature
                | FeedError::MissingSignature(_)
                | FeedError::Contract
                | FeedError::Manifest(_)
                | FeedError::InsecureUrl
        )
    )
}

pub(crate) fn check(prefs: &Preferences) -> anyhow::Result<Option<(Banner, Offer)>> {
    orbist_trace::skip!("Delegates to check_url with optional manifest override");
    let override_url = env::var("ORBIST_MANIFEST_URL")
        .ok()
        .map(|url| url.trim().to_owned())
        .filter(|url| !url.is_empty());
    check_url(prefs, override_url.as_deref())
}

pub(crate) fn check_url(
    prefs: &Preferences,
    override_url: Option<&str>,
) -> anyhow::Result<Option<(Banner, Offer)>> {
    orbist_trace::event!("desktop.update_check", "channel": prefs.channel.name());
    let program = env::current_exe()?;
    let key = ReleaseHost::configured_key();
    check_with(prefs, &program, key.as_deref(), override_url)
}

fn check_with(
    prefs: &Preferences,
    program: &Path,
    key: Option<&str>,
    override_url: Option<&str>,
) -> anyhow::Result<Option<(Banner, Offer)>> {
    orbist_trace::skip!("Executes the release check after desktop.update_check records it");
    let mut host = ReleaseHost::for_updates(program, key)?;
    let raw = host.fetch_channel(prefs.channel, override_url)?;
    let manifest: ReleaseManifest = serde_json::from_str(&raw)?;
    Ok(prefs
        .banner(&manifest, ReleaseHost::packaged(program), key.is_some())
        .map(|banner| {
            (
                banner,
                Offer {
                    version: manifest.version,
                    raw,
                    program: program.to_path_buf(),
                    host,
                },
            )
        }))
}

pub(crate) fn install(offer: Offer, channel: ReleaseChannel) -> anyhow::Result<Banner> {
    orbist_trace::skip!("Install outcomes are reported without verification key data");
    ensure!(ReleaseHost::configured_key().is_some(), "Notification only");
    install_with(offer, channel, &mut journal()?)
}

fn install_with(
    offer: Offer,
    channel: ReleaseChannel,
    store: &mut Store,
) -> anyhow::Result<Banner> {
    orbist_trace::skip!("The desktop reports installation outcomes without paths or feed contents");
    let Offer {
        version,
        raw,
        program,
        mut host,
    } = offer;
    ensure!(!ReleaseHost::packaged(&program), "Notification only");
    register_install(
        store,
        DESKTOP,
        Installation {
            version: VERSION.into(),
            channel,
            ..Installation::default()
        },
    )?;
    offer_release(store, DESKTOP, &raw)?;
    if let Err(error) = update_now(store, DESKTOP, &mut host) {
        cancel_update(store, DESKTOP)?;
        return Err(error.into());
    }
    let state = update_state(store, DESKTOP)?;
    if state.phase != Phase::Admitting || state.installation.version != version {
        let failure = if !state.admits() {
            Failure::Recovery
        } else if state
            .status
            .first()
            .is_some_and(|status| status == "rolled back")
        {
            Failure::RolledBack
        } else {
            Failure::Verification
        };
        return Ok(Banner::Failed(failure));
    }
    orbist_trace::event!("desktop.update_installed");
    Ok(Banner::Installed(program))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(version: &str) -> anyhow::Result<ReleaseManifest> {
        Ok(serde_json::from_value(serde_json::json!({
            "version":version,"channel":"nightly","schemaVersion":1,"minSupportedVersion":"0.0.0",
            "releaseNotesUrl":"https://orbister.github.io/orbist/docs/whats-new/"
        }))?)
    }

    #[test]
    fn dismissed_release_stays_hidden_until_newer() -> anyhow::Result<()> {
        let mut prefs: Preferences = serde_json::from_str("{}")?;
        assert_eq!(prefs.channel, ReleaseChannel::Stable);
        assert!(!prefs.automatic);
        prefs.channel = ReleaseChannel::Nightly;
        let version = "v999.2.0-nightly.20261217.2";
        assert!(matches!(
            prefs.banner(&manifest(version)?, false, true),
            Some(Banner::Available(_, true))
        ));
        prefs.dismissed = Some(version.into());
        let saved: Preferences = serde_json::from_str(&serde_json::to_string(&prefs)?)?;
        assert!(saved.banner(&manifest(version)?, false, true).is_none());
        assert!(!saved.visible("999.2.0-nightly.20261217.1"));
        assert!(matches!(
            saved.banner(&manifest("999.2.0-nightly.20261217.10")?, false, true),
            Some(Banner::Available(_, true))
        ));
        assert!(saved.visible("999.2.0"));
        Ok(())
    }

    #[test]
    fn packaged_or_missing_key_only_notifies() -> anyhow::Result<()> {
        let prefs = Preferences {
            channel: ReleaseChannel::Nightly,
            automatic: true,
            dismissed: None,
        };
        let next = manifest("999.0.0-nightly.20261217.1")?;
        for (packaged, keyed) in [(true, true), (false, false), (true, false)] {
            assert!(matches!(
                prefs.banner(&next, packaged, keyed),
                Some(Banner::Available(_, false))
            ));
        }
        Ok(())
    }

    fn mock_server(status: &str, body: &str) -> anyhow::Result<String> {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            thread,
        };
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/update-manifest.json", listener.local_addr()?);
        let status = status.to_owned();
        let body = body.to_owned();
        thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                if let Ok(reader_stream) = stream.try_clone() {
                    let mut reader = BufReader::new(reader_stream);
                    let mut line = String::new();
                    while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                        line.clear();
                    }
                }
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                drop(stream.write_all(head.as_bytes()));
                drop(stream.write_all(body.as_bytes()));
            }
        });
        Ok(url)
    }

    #[test]
    fn check_succeeds_against_mock_manifest_and_reports_specific_failures() -> anyhow::Result<()> {
        let prefs = Preferences::default();
        let program = PathBuf::from("/tmp/orbist-test");

        let body = serde_json::json!({
            "schemaVersion": 1,
            "version": "v0.1.1",
            "channel": "stable",
            "minSupportedVersion": "v0.0.0",
            "releaseNotesUrl": "https://orbister.github.io/orbist/docs/whats-new/",
            "artifacts": [],
            "changes": []
        })
        .to_string();
        let ok_url = mock_server("200 OK", &body)?;
        let offer = check_with(&prefs, &program, None, Some(&ok_url))?;
        assert!(matches!(
            offer,
            Some((Banner::Available(ref upgrade, false), _)) if upgrade.version == "v0.1.1"
        ));

        let missing_url = mock_server("404 Not Found", "")?;
        let missing = check_with(&prefs, &program, None, Some(&missing_url))
            .err()
            .ok_or_else(|| anyhow::anyhow!("expected 404 failure"))?;
        assert!(
            missing.to_string().contains("HTTP 404"),
            "unexpected 404 error: {missing}"
        );

        let closed = std::net::TcpListener::bind("127.0.0.1:0")?;
        let closed_url = format!("http://{}/update-manifest.json", closed.local_addr()?);
        drop(closed);
        let offline = check_with(&prefs, &program, None, Some(&closed_url))
            .err()
            .ok_or_else(|| anyhow::anyhow!("expected connection failure"))?;
        assert!(
            offline
                .to_string()
                .contains("could not reach the update server"),
            "unexpected offline error: {offline}"
        );
        Ok(())
    }
}

#[cfg(all(test, unix))]
#[path = "../../engine/tests/support/release.rs"]
mod release;

#[cfg(all(test, unix))]
mod journey;
