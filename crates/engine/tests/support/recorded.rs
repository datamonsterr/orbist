#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::{collections::BTreeMap, fs, path::PathBuf, sync::Mutex};

use orbist_engine::inventory::host::HostSource;

pub fn fixture(path: &str) -> String {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/inventory")
        .join(path);
    fs::read_to_string(root).unwrap()
}

#[derive(Default)]
pub struct Recorded {
    files: Mutex<BTreeMap<String, String>>,
    commands: Mutex<BTreeMap<String, String>>,
    pub log: Mutex<Vec<String>>,
}

impl Recorded {
    pub fn file(self, path: &str, text: String) -> Self {
        self.files.lock().unwrap().insert(path.to_owned(), text);
        self
    }

    pub fn command(self, key: &str, text: String) -> Self {
        self.commands.lock().unwrap().insert(key.to_owned(), text);
        self
    }

    pub fn replace_file(&self, path: &str, text: String) {
        self.files.lock().unwrap().insert(path.to_owned(), text);
    }

    pub fn replace_command(&self, key: &str, text: String) {
        self.commands.lock().unwrap().insert(key.to_owned(), text);
    }

    pub fn reads(&self) -> usize {
        self.log.lock().unwrap().len()
    }

    pub fn touched(&self, needle: &str) -> bool {
        self.log
            .lock()
            .unwrap()
            .iter()
            .any(|entry| entry.contains(needle))
    }

    pub fn linux() -> Self {
        Self::default()
            .file("/var/lib/dpkg/status", fixture("linux/dpkg-status"))
            .file("/proc/meminfo", fixture("linux/meminfo"))
            .file("/proc/cpuinfo", fixture("linux/cpuinfo"))
            .command("df", fixture("linux/df"))
    }

    pub fn macos() -> Self {
        Self::default()
            .command(
                "system_profiler SPApplicationsDataType",
                fixture("macos/applications.json"),
            )
            .command(
                "system_profiler SPHardwareDataType",
                fixture("macos/hardware.json"),
            )
            .command("df", fixture("macos/df"))
    }

    pub fn windows() -> Self {
        Self::default()
            .command("reg /s", fixture("windows/uninstall.txt"))
            .command("powershell", fixture("windows/resources.txt"))
    }
}

impl HostSource for Recorded {
    fn file(&self, path: &str) -> Option<String> {
        self.log.lock().unwrap().push(format!("file {path}"));
        self.files.lock().unwrap().get(path).cloned()
    }

    fn command(&self, program: &str, args: &[&str]) -> Result<String, String> {
        self.log
            .lock()
            .unwrap()
            .push(format!("run {program} {}", args.join(" ")));
        let last = args.last().copied().unwrap_or_default();
        let commands = self.commands.lock().unwrap();
        commands
            .get(&format!("{program} {last}"))
            .or_else(|| commands.get(program))
            .cloned()
            .ok_or_else(|| format!("{program} not installed"))
    }
}
