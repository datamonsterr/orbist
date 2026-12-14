use std::{fs, io, path::Path};

#[derive(Debug, Clone, Copy)]
pub struct Sources<'a> {
    pub spec: &'a str,
    pub documentation: &'a str,
    pub code: &'a str,
    pub tests: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    pub location: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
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
    let files = [
        sources.spec,
        sources.documentation,
        sources.code,
        sources.tests,
    ];
    let mut drift = Vec::new();
    for setting in settings {
        let mut readings = Vec::new();
        for file in files {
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
