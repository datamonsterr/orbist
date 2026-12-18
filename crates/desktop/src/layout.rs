use std::f32::consts::TAU;

use crate::model::{CrewState, Crewmate};

pub struct Ring {
    pub center_x: f32,
    pub center_y: f32,
    pub radius_x: f32,
    pub radius_y: f32,
}

pub const STAGE_WIDTH: f32 = 760.0;
pub const STAGE_HEIGHT: f32 = 620.0;
pub const RING: Ring = Ring {
    center_x: 380.0,
    center_y: 250.0,
    radius_x: 320.0,
    radius_y: 96.0,
};

const FIRST_DISTANCE: f32 = 0.06;
const ARC_SAMPLES: u16 = 720;
const ORBIT_SECONDS: f32 = 64.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Zone {
    Ring,
    TowardInput,
    Below,
    Shelf,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    pub key: String,
    pub state: CrewState,
    pub zone: Zone,
    pub x: f32,
    pub y: f32,
    pub diameter: f32,
    pub opacity: f32,
    pub behind: bool,
}

fn point_at(angle: f32) -> (f32, f32) {
    (
        RING.center_x + RING.radius_x * angle.cos(),
        RING.center_y + RING.radius_y * angle.sin(),
    )
}

fn angle_at_distance(distance: f32) -> f32 {
    let mut lengths = Vec::with_capacity(usize::from(ARC_SAMPLES) + 1);
    let mut total = 0.0;
    let mut previous = point_at(0.0);
    lengths.push(0.0);
    for sample in 1..=ARC_SAMPLES {
        let next = point_at(TAU * f32::from(sample) / f32::from(ARC_SAMPLES));
        total += (next.0 - previous.0).hypot(next.1 - previous.1);
        lengths.push(total);
        previous = next;
    }
    let target = distance.rem_euclid(1.0) * total;
    let sample = lengths.partition_point(|length| *length < target);
    let sample = u16::try_from(sample).unwrap_or(ARC_SAMPLES);
    TAU * f32::from(sample) / f32::from(ARC_SAMPLES)
}

fn depth(distance: f32) -> (f32, f32) {
    const STOPS: [(f32, f32, f32); 5] = [
        (0.0, 0.96, 1.0),
        (0.25, 1.06, 1.0),
        (0.5, 0.96, 0.85),
        (0.75, 0.8, 0.5),
        (1.0, 0.96, 1.0),
    ];
    let distance = distance.rem_euclid(1.0);
    for pair in STOPS.windows(2) {
        let [(start, scale, opacity), (end, next_scale, next_opacity)] = [pair[0], pair[1]];
        if distance <= end {
            let part = (distance - start) / (end - start);
            return (
                scale + (next_scale - scale) * part,
                opacity + (next_opacity - opacity) * part,
            );
        }
    }
    (0.96, 1.0)
}

fn offset(index: usize, spacing: f32) -> f32 {
    f32::from(u16::try_from(index).unwrap_or(0)) * spacing
}

fn resting(crew: &Crewmate, zone: Zone, index: usize) -> Placement {
    let (x, y, diameter) = match zone {
        Zone::TowardInput => (300.0 + offset(index, 56.0), 418.0, 40.0),
        Zone::Below => (652.0 - offset(index, 52.0), 426.0, 44.0),
        Zone::Shelf | Zone::Ring => (88.0 + offset(index, 44.0), 420.0, 26.0),
    };
    Placement {
        key: crew.key.clone(),
        state: crew.state,
        zone,
        x,
        y,
        diameter,
        opacity: 1.0,
        behind: false,
    }
}

#[must_use]
pub fn orbit(crew: &[Crewmate], elapsed: f32) -> Vec<Placement> {
    orbist_trace::skip!("Pure orbit layout geometry computed per frame");
    let drift = elapsed / ORBIT_SECONDS;
    let on_ring = crew
        .iter()
        .filter(|mate| {
            matches!(
                mate.state,
                CrewState::Queued | CrewState::Blocked | CrewState::Working
            )
        })
        .count();
    let spacing = 1.0 / f32::from(u16::try_from(on_ring.max(1)).unwrap_or(1));
    let mut ring = 0;
    let mut asking = 0;
    let mut failed = 0;
    let mut landed = 0;
    let take = |counter: &mut usize| {
        let index = *counter;
        *counter += 1;
        index
    };
    crew.iter()
        .map(|mate| match mate.state {
            CrewState::Asking => resting(mate, Zone::TowardInput, take(&mut asking)),
            CrewState::Failed => resting(mate, Zone::Below, take(&mut failed)),
            CrewState::Landed => resting(mate, Zone::Shelf, take(&mut landed)),
            CrewState::Queued | CrewState::Blocked | CrewState::Working => {
                let distance = FIRST_DISTANCE + drift + offset(take(&mut ring), spacing);
                let (x, y) = point_at(angle_at_distance(distance));
                let (scale, opacity) = depth(distance);
                Placement {
                    key: mate.key.clone(),
                    state: mate.state,
                    zone: Zone::Ring,
                    x,
                    y,
                    diameter: mate.size.diameter() * scale,
                    opacity,
                    behind: distance.rem_euclid(1.0) >= 0.5,
                }
            }
        })
        .collect()
}
