use orbist_engine::work::{self, TurnKind};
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
    device: &str,
    tab: &str,
    text: &str,
) -> Result<(), Unsupported> {
    let target = world.open_project(tab);
    let command = Command::SaveDraft {
        target,
        text: text.to_owned(),
    };
    work::submit(home, "", &command).map_err(|_| FAILED)?;
    work::compose(home, device, target).map_err(|_| FAILED)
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

pub(super) fn tasks(
    world: &World,
    home: &Coordinator,
    tab: &str,
) -> Result<Vec<String>, Unsupported> {
    Ok(work::tasks(home, world.target(tab))
        .map_err(|_| FAILED)?
        .into_iter()
        .map(|task| task.id.0)
        .collect())
}

pub(super) fn conversation(
    world: &World,
    home: &Coordinator,
    tab: &str,
) -> Result<Vec<String>, Unsupported> {
    Ok(work::history(home, world.target(tab))
        .map_err(|_| FAILED)?
        .into_iter()
        .flat_map(|turn| {
            let kind = match turn.kind {
                TurnKind::Typed => "typed",
                TurnKind::Recorded => "recorded",
            };
            [kind.to_owned(), turn.text]
        })
        .collect())
}

pub(super) fn instruct(
    world: &mut World,
    home: &mut Coordinator,
    tab: &str,
    reference: &str,
) -> Result<(), Unsupported> {
    let target = world.open_project(tab);
    work::instruct(home, target, reference).map_err(|_| FAILED)
}

pub(super) fn select(
    world: &mut World,
    home: &mut Coordinator,
    device: &str,
    tab: &str,
) -> Result<(), Unsupported> {
    let target = world.open_project(tab);
    work::choose(home, device, target).map_err(|_| FAILED)
}

pub(super) fn replace_session(
    world: &mut World,
    home: &mut Coordinator,
    tab: &str,
) -> Result<(), Unsupported> {
    let target = world.open_project(tab);
    work::replace_session(home, target)
        .map(drop)
        .map_err(|_| FAILED)
}

pub(super) fn instructions(
    world: &World,
    home: &Coordinator,
    tab: &str,
) -> Result<Vec<String>, Unsupported> {
    work::instructions(home, world.target(tab)).map_err(|_| FAILED)
}

pub(super) fn session(
    world: &World,
    home: &Coordinator,
    tab: &str,
) -> Result<Vec<String>, Unsupported> {
    let session = work::session(home, world.target(tab)).map_err(|_| FAILED)?;
    Ok(vec![session.reference])
}

pub(super) fn focus(
    world: &World,
    home: &Coordinator,
    device: &str,
) -> Result<Vec<String>, Unsupported> {
    let Some(target) = work::selected(home, device).map_err(|_| FAILED)? else {
        return Ok(Vec::new());
    };
    let mut focus = vec![world.name(target)];
    focus.extend(work::path(home, device).map_err(|_| FAILED)?);
    Ok(focus)
}
