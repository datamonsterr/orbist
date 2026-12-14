use orbist_fleet::{Coordinator, Durable};
use orbist_protocol::Refusal;

use super::{Ran, Shell, ToolError, run_command};
use crate::execution::{Hook, Request, Scrubber};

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
    home: &mut Coordinator,
    journal: &mut impl Durable,
    hooks: &mut impl Hook,
    probe: &mut impl LoadProbe,
    scrubber: &Scrubber,
    shell: &mut impl Shell,
    request: &Request<'_>,
) -> Result<HeavyReport, ToolError> {
    let command = request
        .operation
        .inputs
        .get("command")
        .ok_or(Refusal::OutOfScope)?;
    if let Err(veto) = hooks.before(command) {
        return Ok(HeavyReport {
            ran: None,
            load: probe.sample(),
            hook_failure: Some(masked(scrubber, &veto)),
        });
    }
    let ran = run_command(home, journal, scrubber, shell, request)?;
    let load = probe.sample();
    let failed = hooks.after(command, &ran.output).err();
    Ok(HeavyReport {
        ran: Some(ran),
        load,
        hook_failure: failed.map(|failure| masked(scrubber, &failure)),
    })
}
