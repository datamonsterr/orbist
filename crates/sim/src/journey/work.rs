use orbist_engine::work;
use orbist_fleet::Coordinator;
use orbist_protocol::{Capture, Command, RequestId};

use super::Unsupported;
use crate::world::{FAILED, World};

pub(super) fn ask(
    world: &mut World,
    home: &mut Coordinator,
    device: &str,
    tab: &str,
    kind: &str,
    text: &str,
) -> Result<(), Unsupported> {
    let capture = match kind {
        "typed" => Capture::Typed(text.to_owned()),
        "recorded" => Capture::Spoken(text.to_owned()),
        _ => return Err(Unsupported("capture kind")),
    };
    let command = Command::Ask {
        request: RequestId(format!("{tab}/{text}")),
        target: world.open_project(tab),
        capture,
    };
    work::submit(home, device, &command)
        .map(drop)
        .map_err(|_| FAILED)
}

pub(super) fn save_draft(
    world: &mut World,
    home: &mut Coordinator,
    tab: &str,
    text: &str,
) -> Result<(), Unsupported> {
    let command = Command::SaveDraft {
        target: world.open_project(tab),
        text: text.to_owned(),
    };
    work::submit(home, "", &command)
        .map(drop)
        .map_err(|_| FAILED)
}

pub(super) fn draft(
    world: &World,
    home: &Coordinator,
    tab: &str,
) -> Result<Vec<String>, Unsupported> {
    let target = world.target(tab);
    Ok(work::draft(home, target)
        .map_err(|_| FAILED)?
        .into_iter()
        .collect())
}
