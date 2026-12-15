use std::collections::BTreeMap;

use super::{HostPackageManager, SetupError, TargetOs};
use crate::inventory::{
    MachineAdapter,
    host::{Host, HostSource, Linux, MacOs, Windows},
};

pub struct SystemPackages<S> {
    source: S,
    os: TargetOs,
}

fn plain(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with('-')
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._+:~@/-".contains(c))
}

impl<S: HostSource> SystemPackages<S> {
    pub fn new(source: S, os: TargetOs) -> Self {
        Self { source, os }
    }

    fn catalog(&self) -> Vec<crate::inventory::RawPackage> {
        let mut adapter: Box<dyn MachineAdapter + '_> = match self.os {
            TargetOs::Linux => Box::new(Host::new(Linux, &self.source)),
            TargetOs::MacOs => Box::new(Host::new(MacOs, &self.source)),
            TargetOs::Windows => Box::new(Host::new(Windows, &self.source)),
        };
        adapter.read_packages().unwrap_or_default()
    }

    pub fn versions<'a>(
        &self,
        names: impl IntoIterator<Item = &'a str>,
    ) -> BTreeMap<String, String> {
        let catalog = self.catalog();
        names
            .into_iter()
            .filter_map(|name| {
                catalog
                    .iter()
                    .find(|p| p.name == name)
                    .map(|p| (name.to_owned(), p.version.clone()))
            })
            .collect()
    }

    fn install_command(&self, name: &str, version: &str) -> (&'static str, Vec<String>) {
        match self.os {
            TargetOs::Linux => {
                if self.source.file("/var/lib/dpkg/status").is_some() {
                    (
                        "apt-get",
                        vec!["install".into(), "-y".into(), format!("{name}={version}")],
                    )
                } else if self.source.file("/lib/apk/db/installed").is_some() {
                    ("apk", vec!["add".into(), format!("{name}={version}")])
                } else {
                    (
                        "dnf",
                        vec!["install".into(), "-y".into(), format!("{name}-{version}")],
                    )
                }
            }
            TargetOs::MacOs => ("brew", vec!["install".into(), name.to_owned()]),
            TargetOs::Windows => (
                "winget",
                vec![
                    "install".into(),
                    "--id".into(),
                    name.to_owned(),
                    "--exact".into(),
                    "--version".into(),
                    version.to_owned(),
                    "--accept-package-agreements".into(),
                    "--accept-source-agreements".into(),
                ],
            ),
        }
    }
}

impl<S: HostSource> HostPackageManager for SystemPackages<S> {
    fn installed(&self, name: &str) -> Option<String> {
        self.versions([name]).remove(name)
    }

    fn install(&mut self, name: &str, version: &str) -> Result<(), SetupError> {
        if !plain(name) || !plain(version) {
            return Err(SetupError::HostPackage("Package name is not valid".into()));
        }
        let (program, args) = self.install_command(name, version);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        self.source
            .command(program, &args)
            .map_err(SetupError::HostPackage)?;
        match self.installed(name).as_deref() {
            Some(found) if found == version => Ok(()),
            _ => Err(SetupError::HostPackage(format!(
                "{name} {version} is not installed after the package manager finished"
            ))),
        }
    }
}
