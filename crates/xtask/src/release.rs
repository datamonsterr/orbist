use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const DEVELOPER_TOOLS: &str = "orbist-developer-tools";

fn holds(binary: &[u8]) -> bool {
    binary
        .windows(DEVELOPER_TOOLS.len())
        .any(|window| window == DEVELOPER_TOOLS.as_bytes())
}

fn built(root: &Path, profile: &str) -> Result<PathBuf, String> {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let status = Command::new(cargo)
        .args([
            "build",
            "--locked",
            "-p",
            "orbist-desktop",
            "--bin",
            "orbist",
        ])
        .args(["--profile", profile])
        .current_dir(root)
        .status()
        .map_err(|error| format!("Cannot run cargo: {error}"))?;
    if !status.success() {
        return Err(format!("the {profile} build failed"));
    }
    let target = env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from);
    let folder = if profile == "dev" { "debug" } else { profile };
    Ok(target
        .join(folder)
        .join(format!("orbist{}", env::consts::EXE_SUFFIX)))
}

fn read(binary: &Path) -> Result<Vec<u8>, String> {
    fs::read(binary).map_err(|error| format!("Cannot read {}: {error}", binary.display()))
}

pub(super) fn check(root: &Path, release: Option<&Path>) -> Result<bool, String> {
    if !holds(&read(&built(root, "dev")?)?) {
        return Err(
            "the development build lost its marker, so the check proves nothing".to_owned(),
        );
    }
    let binary = match release {
        Some(path) => path.to_owned(),
        None => built(root, "release")?,
    };
    let clean = !holds(&read(&binary)?);
    println!(
        "release binary {} developer tools",
        if clean { "has no" } else { "still has" }
    );
    Ok(clean)
}

#[cfg(test)]
mod tests {
    use super::holds;

    #[test]
    fn finds_the_marker_among_other_bytes() {
        assert!(holds(b"\x00orbist-developer-tools\x00"));
        assert!(!holds(b"orbist-developer"));
    }
}
