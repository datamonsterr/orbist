#![cfg(feature = "snapshot")]
#![allow(clippy::expect_used)]

use std::path::{Path, PathBuf};

use image::RgbaImage;

const WALK: [(&str, &str, f32, f32); 3] = [
    ("main", "main-rest", 1440.0, 900.0),
    ("cards", "stack-open", 1440.0, 900.0),
    ("devices", "settings-devices", 1440.0, 900.0),
];
const CHANNEL_SLACK: u8 = 24;
const MAX_CHANGED_PERMILLE: usize = 10;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/j12")
}

fn captures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/j12")
}

fn changed_permille(stored: &RgbaImage, captured: &RgbaImage) -> usize {
    let changed = stored
        .pixels()
        .zip(captured.pixels())
        .filter(|(a, b)| {
            a.0.iter()
                .zip(b.0)
                .any(|(x, y)| x.abs_diff(y) > CHANNEL_SLACK)
        })
        .count();
    changed * 1000 / stored.pixels().len().max(1)
}

#[test]
#[ignore = "renders GPUI frames; CI runs it under xvfb with a software Vulkan driver"]
fn desktop_walk_matches_stored_fixtures() {
    let update = std::env::var_os("ORBIST_UPDATE_J12").is_some();
    let mut drifted = Vec::new();
    for (name, state, width, height) in WALK {
        let captured_path = captures().join(format!("j12-{name}.png"));
        orbist_desktop::snapshot::capture(state, &captured_path, width, height)
            .expect("capture walk state");
        let captured = image::open(&captured_path)
            .expect("read capture")
            .to_rgba8();
        let stored_path = fixtures().join(format!("j12-{name}.png"));
        if update {
            std::fs::create_dir_all(fixtures()).expect("create fixture directory");
            std::fs::copy(&captured_path, &stored_path).expect("store fixture");
            continue;
        }
        let stored = match image::open(&stored_path) {
            Ok(stored) => stored.to_rgba8(),
            Err(error) => {
                drifted.push(format!(
                    "{name}: {error}; set ORBIST_UPDATE_J12=1 to record it"
                ));
                continue;
            }
        };
        if stored.dimensions() != captured.dimensions() {
            drifted.push(format!(
                "{name}: {:?} != {:?}",
                captured.dimensions(),
                stored.dimensions()
            ));
            continue;
        }
        let changed = changed_permille(&stored, &captured);
        if changed > MAX_CHANGED_PERMILLE {
            drifted.push(format!("{name}: {changed}‰ of pixels changed"));
        }
    }
    assert!(
        drifted.is_empty(),
        "desktop walk drifted from tests/fixtures/j12 (captures in target/j12): {}",
        drifted.join("; ")
    );
}
