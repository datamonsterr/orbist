use std::{fs, io, path::Path};

use orbist_domain::projects::ProjectId;
use orbist_fleet::{Coordinator, ReplicaError};
use serde::{Deserialize, Serialize};

use crate::journal;

#[derive(Debug, Clone, Copy)]
pub struct Sources<'a> {
    pub spec: &'a str,
    pub documentation: &'a str,
    pub code: &'a str,
    pub tests: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    pub location: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Drift {
    pub setting: String,
    pub readings: Vec<Reading>,
}

fn value_after(rest: &str) -> String {
    rest.trim_start_matches(|next: char| !next.is_alphanumeric())
        .chars()
        .take_while(|next| next.is_alphanumeric() || *next == '.')
        .collect()
}

fn reading(repository: &Path, file: &str, setting: &str) -> io::Result<Option<Reading>> {
    let content = match fs::read_to_string(repository.join(file)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    Ok(content.lines().zip(1..).find_map(|(line, number)| {
        let (_, rest) = line.split_once(setting)?;
        Some(Reading {
            location: format!("{file}:{number}"),
            value: value_after(rest),
        })
    }))
}

pub fn spec_drift(
    repository: &Path,
    sources: &Sources<'_>,
    settings: &[&str],
) -> io::Result<Vec<Drift>> {
    orbist_trace::skip!("Read-only drift scan; callers record the resulting drift cards");
    let files = [
        sources.spec,
        sources.documentation,
        sources.code,
        sources.tests,
    ];
    let mut drift = Vec::new();
    for setting in settings {
        let mut readings = Vec::new();
        for file in files.into_iter().filter(|file| !file.is_empty()) {
            readings.extend(reading(repository, file, setting)?);
        }
        let agreed = readings.len() > 1
            && readings
                .iter()
                .all(|found| found.value == readings[0].value);
        if !agreed {
            drift.push(Drift {
                setting: (*setting).to_owned(),
                readings,
            });
        }
    }
    Ok(drift)
}

fn drift_prefix(project: ProjectId) -> String {
    orbist_trace::skip!("Pure key helper for stored drift cards");
    format!("drift/{}/", project.0)
}

pub fn store_drift(
    home: &mut Coordinator,
    project: ProjectId,
    drifts: &[Drift],
) -> Result<(), ReplicaError> {
    let prefix = drift_prefix(project);
    let mut changes: Vec<_> = journal::keys(home, &prefix)?
        .into_iter()
        .map(journal::delete)
        .collect();
    for item in drifts {
        changes.push(journal::put(format!("{prefix}{}", item.setting), item)?);
    }
    if !changes.is_empty() {
        home.commit_with(None, &changes)
            .map_err(|_| ReplicaError::Unreplicated)?;
    }
    orbist_trace::event!("spec.drift_checked", "project": project.0, "count": drifts.len());
    Ok(())
}

pub fn drifts(home: &Coordinator, project: ProjectId) -> Result<Vec<Drift>, ReplicaError> {
    orbist_trace::skip!("Read-only listing of stored spec drift findings");
    journal::list(home, &drift_prefix(project))
}

pub fn clear_drift(
    home: &mut Coordinator,
    project: ProjectId,
    setting: &str,
) -> Result<(), ReplicaError> {
    let key = format!("{}{setting}", drift_prefix(project));
    home.commit_with(None, &[journal::delete(key)])
        .map_err(|_| ReplicaError::Unreplicated)?;
    orbist_trace::event!("spec.drift_cleared", "project": project.0, "setting": setting);
    Ok(())
}
