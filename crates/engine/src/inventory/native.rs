use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
};

use super::{
    InventoryError, MachineAdapter, Platform, RawChange, RawPackage, RawResources, Scope,
    sanitize::ALLOWED_ENV_VARS,
};

pub struct NativeMachine<'a> {
    home: &'a Path,
    system: &'a mut dyn MachineAdapter,
}

impl<'a> NativeMachine<'a> {
    pub fn new(home: &'a Path, system: &'a mut dyn MachineAdapter) -> Self {
        Self { home, system }
    }
}

impl MachineAdapter for NativeMachine<'_> {
    fn platform(&self) -> Platform {
        if cfg!(windows) {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Linux
        }
    }
    fn read_variables(&mut self) -> Result<BTreeMap<String, String>, InventoryError> {
        Ok(ALLOWED_ENV_VARS
            .iter()
            .filter_map(|&name| {
                std::env::var(name)
                    .ok()
                    .map(|value| (name.to_owned(), value))
            })
            .collect())
    }
    fn read_dotfiles(&mut self) -> Result<BTreeMap<String, String>, InventoryError> {
        let settings = match self.platform() {
            Platform::Linux => ".config/Code/User/settings.json",
            Platform::MacOs => "Library/Application Support/Code/User/settings.json",
            Platform::Windows => "AppData/Roaming/Code/User/settings.json",
        };
        let mut files = BTreeMap::new();
        for (name, relative) in [(".gitconfig", ".gitconfig"), ("settings.json", settings)] {
            let Ok(path) = crate::setup::ensure_inside_workspace(self.home, Path::new(relative))
            else {
                continue;
            };
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) => return Err(InventoryError::Io(err.to_string())),
            };
            if metadata.is_file()
                && metadata.len() <= 1024 * 1024
                && let Ok(text) = fs::read_to_string(path)
            {
                files.insert(name.to_owned(), text);
            }
        }
        Ok(files)
    }
    fn read_packages(&mut self) -> Result<Vec<RawPackage>, InventoryError> {
        self.system.read_packages()
    }
    fn read_resources(&mut self) -> Result<RawResources, InventoryError> {
        self.system.read_resources()
    }
    fn poll_changes(&mut self, scopes: &BTreeSet<Scope>) -> Result<Vec<RawChange>, InventoryError> {
        self.system.poll_changes(scopes)
    }
}
