use std::f32::consts::TAU;

pub const COMET_SECONDS: f32 = 1.4;
pub const THRUM_SECONDS: f32 = 1.1;
pub const BEACON_SECONDS: f32 = 3.2;
pub const FLICKER_SECONDS: f32 = 5.0;
pub const STEP_FORWARD: f32 = 6.0;
pub const FOLD_MILLIS: u64 = 720;
pub const GROW_MILLIS: u64 = 360;

#[must_use]
pub fn comet_angle(elapsed: f32) -> f32 {
    TAU * (elapsed / COMET_SECONDS).fract()
}

fn breathe(elapsed: f32, period: f32) -> f32 {
    0.5 - 0.5 * (TAU * elapsed / period).cos()
}

#[must_use]
pub fn thrum(elapsed: f32) -> f32 {
    1.0 + 0.08 * breathe(elapsed, THRUM_SECONDS)
}

#[must_use]
pub fn beacon(elapsed: f32) -> f32 {
    breathe(elapsed, BEACON_SECONDS)
}

#[must_use]
pub fn step_forward(elapsed: f32) -> f32 {
    STEP_FORWARD * beacon(elapsed)
}

#[must_use]
pub fn flicker(elapsed: f32) -> f32 {
    match (elapsed / FLICKER_SECONDS).fract() {
        phase if (0.92..0.94).contains(&phase) => 0.35,
        phase if (0.96..0.98).contains(&phase) => 0.5,
        _ => 1.0,
    }
}

#[must_use]
pub fn ease_out(progress: f32) -> f32 {
    let rest = 1.0 - progress.clamp(0.0, 1.0);
    1.0 - rest * rest * rest
}

#[must_use]
pub fn between(from: f32, to: f32, progress: f32) -> f32 {
    from + (to - from) * ease_out(progress)
}
