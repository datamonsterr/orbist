#![allow(clippy::expect_used)]

use std::process::Command;

#[test]
fn version_runs_without_a_display() {
    let ran = Command::new(env!("CARGO_BIN_EXE_orbist"))
        .arg("--version")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .expect("the binary runs");
    assert!(ran.status.success(), "{ran:?}");
    assert_eq!(
        ran.stdout,
        concat!("orbist ", env!("CARGO_PKG_VERSION"), "\n").as_bytes()
    );
}

#[test]
fn the_installed_binary_runs_headless_as_installers_say() {
    let ran = Command::new(env!("CARGO_BIN_EXE_orbist"))
        .args(["--headless", "--help"])
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .expect("the binary runs");
    let text = String::from_utf8_lossy(&ran.stdout);
    assert!(ran.status.success(), "{ran:?}");
    assert!(text.contains("coordinator"), "{text}");
}

#[test]
fn a_service_unit_from_the_installed_binary_restarts_it_headless() {
    let ran = Command::new(env!("CARGO_BIN_EXE_orbist"))
        .args([
            "--headless",
            "service-unit",
            "--platform",
            "linux",
            "coordinator",
        ])
        .output()
        .expect("the binary runs");
    let unit = String::from_utf8_lossy(&ran.stdout);
    assert!(
        unit.contains("\" \"--headless\" \"coordinator\""),
        "{unit}{ran:?}"
    );
}
