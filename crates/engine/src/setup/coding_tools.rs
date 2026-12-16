use std::{
    collections::BTreeMap,
    process::{Command, Stdio},
};

use semver::Version;
use serde_json::{Value, json};

use crate::{
    execution::{Harness, NativeLaunch, Programs, probe_harness_version},
    inventory::home_directory,
};

mod agy;
#[cfg(test)]
mod tests;

fn adapter(tool: &str) -> Option<(Harness, &'static str)> {
    orbist_trace::skip!("Static allowlist maps declarations to trusted adapters");
    match tool {
        "codex" => Some((Harness::Codex, "@openai/codex")),
        "claude" => Some((Harness::Claude, "@anthropic-ai/claude-code")),
        "pi" => Some((Harness::Pi, "@earendil-works/pi-coding-agent")),
        "agy" => Some((Harness::Antigravity, "")),
        _ => None,
    }
}

fn npm(programs: &Programs, package: &str, version: &str) -> Result<(), String> {
    orbist_trace::skip!("The provisioning loop records the verified outcome only");
    let install_root = home_directory()
        .ok_or("cannot locate user home")?
        .join(".local");
    let mut command = if cfg!(windows) {
        let node = programs.resolve("node").ok_or("install Node.js with npm")?;
        let mut command = Command::new(&node);
        command.arg(
            node.with_file_name("node_modules")
                .join("npm/bin/npm-cli.js"),
        );
        command
    } else {
        Command::new(programs.resolve("npm").ok_or("install Node.js with npm")?)
    };
    let clean = tempfile::tempdir().map_err(|e| e.to_string())?;
    NativeLaunch::apply_base_env(&mut command, false);
    let status = command
        .current_dir(clean.path())
        .env("HOME", clean.path())
        .env(
            "PATH",
            programs
                .launch_path()
                .ok_or("missing executable search path")?,
        )
        .args([
            "install",
            "--global",
            "--ignore-scripts",
            "--no-audit",
            "--no-fund",
            "--prefix",
        ])
        .arg(install_root)
        .arg(format!("{package}@{version}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("npm could not install {package}"))
    }
}

fn observed(output: Option<String>) -> Option<Version> {
    orbist_trace::skip!("Version parsing discards arbitrary tool output");
    output?
        .split_ascii_whitespace()
        .find_map(|part| Version::parse(part.trim_start_matches('v')).ok())
}

pub(super) fn validate(tools: &BTreeMap<String, String>) -> Result<(), String> {
    orbist_trace::skip!("Validate every pin before running any adapter");
    for (tool, version) in tools {
        if adapter(tool).is_none() {
            return Err("unsupported coding tool".into());
        }
        if version != "latest" && Version::parse(version).is_err() {
            return Err(format!("expected exact version or latest for {tool}"));
        }
    }
    Ok(())
}

fn run(
    tools: &BTreeMap<String, String>,
    apply: bool,
    mut execute: impl FnMut(&str, Option<&str>) -> Result<Option<String>, String>,
) -> Result<Value, String> {
    orbist_trace::event!("home.provision", "apply":apply);
    validate(tools)?;
    let mut result = json!({});
    for (tool, version) in tools {
        let mut found = observed(execute(tool, None)?);
        let matches = |found: &Version| version == "latest" || *version == found.to_string();
        let status = if found.as_ref().is_some_and(matches) {
            "reused"
        } else if !apply {
            if found.is_some() { "update" } else { "install" }
        } else {
            execute(tool, Some(version))?;
            found = observed(execute(tool, None)?);
            if !found.as_ref().is_some_and(matches) {
                return Err(format!(
                    "{tool} verification failed; check the installed version and PATH"
                ));
            }
            orbist_trace::event!("home.provisioned","tool":tool);
            "installed"
        };
        result[tool] =
            json!({"desired":version,"installed":found.map(|v|v.to_string()),"status":status});
    }
    Ok(result)
}

pub fn provision(tools: &BTreeMap<String, String>, apply: bool) -> Result<Value, String> {
    orbist_trace::skip!("Run performs validation and traces installation outcomes");
    let programs = Programs::installed();
    run(tools, apply, |tool, version| {
        let (harness, package) = adapter(tool).ok_or("unsupported coding tool")?;
        let Some(pin) = version else {
            return Ok(probe_harness_version(&programs, harness));
        };
        if harness == Harness::Antigravity {
            agy::install(pin)?;
        } else {
            npm(&programs, package, pin)?;
        }
        Ok(None)
    })
}
