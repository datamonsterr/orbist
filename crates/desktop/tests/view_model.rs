use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::keys::Command;
use orbist_desktop::layout::{RING, Zone, orbit};
use orbist_desktop::model::{CrewState, PodSize, Provider, RingStyle, Workspace};
use orbist_desktop::search::search;

#[test]
fn fixture_carries_the_reference_sample() {
    let workspace = FixtureWorkspace::sample();
    let names: Vec<_> = workspace
        .first_mates()
        .iter()
        .map(|mate| mate.name.as_str())
        .collect();
    assert_eq!(names, ["Global", "Orbist", "Fieldnotes"]);
    let keys: Vec<_> = workspace
        .first_mate("orbist")
        .map_or_else(Vec::new, |mate| {
            mate.crew.iter().map(|crew| crew.key.as_str()).collect()
        });
    assert_eq!(keys, ["ORB-24", "ORB-26", "ORB-27", "ORB-22"]);
    assert!(!workspace.needs_first_run());
    assert!(FixtureWorkspace::first_run().needs_first_run());
}

#[test]
fn every_state_workspace_shows_all_five_states_on_the_active_orbit() {
    let workspace = FixtureWorkspace::every_state();
    let crew = &workspace
        .first_mate("orbist")
        .map_or_else(Vec::new, |mate| mate.crew.clone());
    for state in CrewState::ALL {
        assert!(crew.iter().any(|mate| mate.state == state), "{state:?}");
    }
}

#[test]
fn size_is_complexity() {
    let diameters: Vec<_> = (1..=4)
        .map(|complexity| PodSize::from_complexity(complexity).diameter())
        .collect();
    assert_eq!(diameters, [24.0, 32.0, 44.0, 58.0]);
    assert_eq!(PodSize::from_complexity(0), PodSize::Small);
    assert_eq!(PodSize::from_complexity(9), PodSize::ExtraLarge);
}

#[test]
fn every_agent_has_its_own_mark() {
    let mut marks: Vec<_> = Provider::ALL
        .iter()
        .map(|agent| agent.mark_path())
        .collect();
    marks.sort_unstable();
    marks.dedup();
    assert_eq!(marks.len(), 6);
}

#[test]
fn still_frames_tell_states_apart_by_place_and_shape() {
    let workspace = FixtureWorkspace::every_state();
    let crew = workspace
        .first_mate("orbist")
        .map_or_else(Vec::new, |mate| mate.crew.clone());
    let mut signatures: Vec<_> = orbit(&crew, 0.0)
        .iter()
        .map(|placed| (placed.zone, placed.state.ring()))
        .collect();
    signatures.sort_unstable();
    signatures.dedup();
    assert_eq!(signatures.len(), CrewState::ALL.len());
    assert_eq!(CrewState::Queued.ring(), RingStyle::Dashed);
    assert_eq!(CrewState::Failed.ring(), RingStyle::Broken);
}

#[test]
fn asking_leaves_the_ring_failed_drops_and_landed_rests_on_the_shelf() {
    let workspace = FixtureWorkspace::every_state();
    let crew = workspace
        .first_mate("orbist")
        .map_or_else(Vec::new, |mate| mate.crew.clone());
    let ring_bottom = RING.center_y + RING.radius_y;
    for placed in orbit(&crew, 0.0) {
        let dx = (placed.x - RING.center_x) / RING.radius_x;
        let dy = (placed.y - RING.center_y) / RING.radius_y;
        match placed.state {
            CrewState::Working | CrewState::Queued | CrewState::Blocked => {
                assert_eq!(placed.zone, Zone::Ring);
                assert!((dx * dx + dy * dy - 1.0).abs() < 0.01, "{}", placed.key);
            }
            CrewState::Asking => {
                assert_eq!(placed.zone, Zone::TowardInput);
                assert!(placed.y > ring_bottom);
            }
            CrewState::Failed => {
                assert_eq!(placed.zone, Zone::Below);
                assert!(placed.y > ring_bottom && placed.x > RING.center_x);
            }
            CrewState::Landed => {
                assert_eq!(placed.zone, Zone::Shelf);
                assert!(placed.y > ring_bottom && placed.x < RING.center_x);
            }
        }
    }
}

#[test]
fn every_crewmate_is_named_with_agent_state_size_and_key() {
    let workspace = FixtureWorkspace::sample();
    let label = workspace
        .first_mate("orbist")
        .and_then(|mate| mate.crew.first())
        .map_or_else(
            String::new,
            orbist_desktop::model::Crewmate::accessible_label,
        );
    for part in [
        "ORB-24",
        "Choose pairing scope",
        "Antigravity",
        "asking you",
        "size M",
    ] {
        assert!(label.contains(part), "{part} missing from {label}");
    }
}

#[test]
fn command_labels_carry_their_visible_keycap() {
    for command in Command::ALL {
        let label = command.accessible_label();
        assert!(label.contains(command.name()));
        assert!(label.contains(&command.keycap()), "{label}");
    }
}

#[test]
fn search_groups_commands_cards_settings_and_tasks() {
    let workspace = FixtureWorkspace::sample();
    let titles: Vec<_> = search(&workspace, "orbist", "")
        .iter()
        .map(|group| group.title)
        .collect();
    assert_eq!(titles, ["Commands", "Cards", "Settings", "Tasks"]);
    let narrowed = search(&workspace, "orbist", "pairing");
    assert!(
        narrowed
            .iter()
            .flat_map(|group| &group.entries)
            .all(|entry| { entry.title.to_lowercase().contains("pairing") })
    );
    assert_ne!(narrowed, Vec::new());
}

#[test]
fn a_refused_command_stays_visible_with_its_reason() {
    let workspace = FixtureWorkspace::sample();
    let refused = search(&workspace, "global", "stop")
        .into_iter()
        .flat_map(|group| group.entries)
        .find_map(|entry| entry.refused);
    assert_eq!(refused.as_deref(), Some("Nothing is running"));
}
