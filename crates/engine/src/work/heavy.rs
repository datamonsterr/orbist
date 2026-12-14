use super::{Ran, Shell};
use crate::execution::{Hook, Scrubber};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Load {
    pub cpu_percent: u8,
    pub ram_mib: u64,
}

pub trait LoadProbe {
    fn sample(&mut self) -> Load;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeavyReport {
    pub ran: Option<Ran>,
    pub load: Load,
    pub hook_failure: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Linux,
    Windows,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceAction {
    RestartFsevents,
}

#[must_use]
pub fn service_actions(platform: Platform, authorized: bool) -> &'static [ServiceAction] {
    match (platform, authorized) {
        (Platform::MacOs, true) => &[ServiceAction::RestartFsevents],
        _ => &[],
    }
}

fn masked(scrubber: &Scrubber, text: &str) -> String {
    let masked = scrubber.text(text);
    masked.value().as_str().unwrap_or_default().to_owned()
}

pub fn run_heavy(
    hooks: &mut impl Hook,
    probe: &mut impl LoadProbe,
    scrubber: &Scrubber,
    shell: &mut impl Shell,
    command: &str,
) -> HeavyReport {
    if let Err(veto) = hooks.before(command) {
        return HeavyReport {
            ran: None,
            load: probe.sample(),
            hook_failure: Some(masked(scrubber, &veto)),
        };
    }
    let mut ran = shell.run(command);
    let load = probe.sample();
    ran.output = masked(scrubber, &ran.output);
    let failed = hooks.after(command, &ran.output).err();
    HeavyReport {
        ran: Some(ran),
        load,
        hook_failure: failed.map(|failure| masked(scrubber, &failure)),
    }
}
