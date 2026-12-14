use orbist_engine::execution::{
    self, InstallError, InstallOwner, InstallStep, Installation, ReleaseChannel, UpdateHost,
};
use serde_json::json;

use super::{Action, Record, Unsupported};
use crate::{Sim, world::FAILED};

const BASE: &str = "https://datamonsterr.github.io/orbist/";

#[derive(Default)]
pub(crate) struct Rig {
    offered: Option<(String, String)>,
}

impl UpdateHost for Rig {
    fn target(&self) -> (String, String) {
        ("linux".to_owned(), "x86_64".to_owned())
    }

    fn download(&mut self, url: &str) -> Option<Vec<u8>> {
        Some(url.as_bytes().to_vec())
    }

    fn apply(&mut self, _version: &str, _step: InstallStep<'_>) -> Result<(), InstallError> {
        Ok(())
    }
}

impl Rig {
    fn manifest(&self) -> Option<String> {
        let (version, channel) = self.offered.as_ref()?;
        let url = format!("https://releases.example/{version}/orbist.tar.gz");
        Some(
            json!({
                "schemaVersion": 1,
                "version": version,
                "channel": channel,
                "minSupportedVersion": "v0.0.0",
                "releaseNotesUrl": format!("{BASE}docs/whats-new/"),
                "artifacts": [{"os": "linux", "arch": "x86_64", "url": url, "sha256": ""}],
            })
            .to_string(),
        )
    }
}

fn channel(name: &str) -> ReleaseChannel {
    if name == "alpha" {
        ReleaseChannel::Alpha
    } else {
        ReleaseChannel::Stable
    }
}

fn owner(name: &str) -> InstallOwner {
    match name.split_once(':') {
        Some(("winget", id)) => InstallOwner::Winget(id.to_owned()),
        _ => match name {
            "direct" => InstallOwner::Direct,
            "brew" => InstallOwner::Brew,
            "ios" => InstallOwner::AppStore,
            "android" => InstallOwner::GooglePlay,
            _ => InstallOwner::Unknown,
        },
    }
}

impl Sim {
    pub(super) fn updating(
        &mut self,
        device: &str,
        action: Action<'_>,
    ) -> Result<bool, Unsupported> {
        if let Action::Installed(version, name, install_owner) = action {
            let mut journal = self.world.journal(&self.world.home)?;
            let installation = Installation {
                version: version.to_owned(),
                channel: channel(name),
                owner: owner(install_owner),
            };
            execution::register_install(&mut journal, device, installation).map_err(|_| FAILED)?;
            self.world.rigs.entry(device.to_owned()).or_default();
            return Ok(true);
        }
        if !self.world.rigs.contains_key(device) {
            return Ok(false);
        }
        let mut journal = self.world.journal(&self.world.home)?;
        let rig = self
            .world
            .rigs
            .get_mut(device)
            .ok_or(Unsupported("no machine"))?;
        match action {
            Action::OfferUpdate(version, feed) => {
                rig.offered = Some((version.to_owned(), feed.to_owned()));
                let manifest = rig.manifest().ok_or(FAILED)?;
                execution::offer_release(&mut journal, device, &manifest).map_err(|_| FAILED)?;
            }
            Action::Updater("check now") => {
                execution::check_updates(&mut journal, device).map_err(|_| FAILED)?;
            }
            Action::Updater("update now") => {
                execution::update_now(&mut journal, device, rig).map_err(|_| FAILED)?;
            }
            Action::Updater("scheduled check") => {
                execution::scheduled_check(&mut journal, device, rig).map_err(|_| FAILED)?;
            }
            Action::Updater("enable automatic installation") => {
                execution::set_automatic(&mut journal, device, true).map_err(|_| FAILED)?;
            }
            Action::Updater("disable automatic installation") => {
                execution::set_automatic(&mut journal, device, false).map_err(|_| FAILED)?;
            }
            Action::Configure("update channel", selection) => {
                execution::select_channel(&mut journal, device, channel(selection))
                    .map_err(|_| FAILED)?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn update_record(
        &self,
        device: &str,
        record: Record<'_>,
    ) -> Option<Result<Vec<String>, Unsupported>> {
        self.world.rigs.get(device)?;
        let field: fn(execution::UpdateState) -> Vec<String> = match record {
            Record::OrbistVersion => |machine| vec![machine.installation.version],
            Record::UpdateStatus => |machine| machine.status,
            Record::UpdateEvents => |machine| machine.events,
            _ => return None,
        };
        Some(self.world.journal(&self.world.home).and_then(|journal| {
            execution::update_state(&journal, device)
                .map(field)
                .map_err(|_| FAILED)
        }))
    }
}
