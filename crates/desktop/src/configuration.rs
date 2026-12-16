use std::path::PathBuf;

use orbist_engine::setup::{
    home::{self, Target},
    inherited::inspect,
};
use serde::Deserialize;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    Apply,
    Repair,
    Rollback,
}

impl Operation {
    pub(crate) fn label(self) -> &'static str {
        orbist_trace::skip!("Rendering an action label does not perform a deployment");
        match self {
            Self::Apply => tr!("Apply"),
            Self::Repair => tr!("Repair"),
            Self::Rollback => tr!("Roll back"),
        }
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct Local {
    pub(crate) data: PathBuf,
    pub(crate) device: String,
    pub(crate) project: String,
    pub(crate) logins: Vec<(String, String)>,
}

#[derive(Clone, Deserialize, Eq, PartialEq)]
pub(crate) struct Report {
    pub desired_revision: String,
    pub applied_revision: String,
    pub drift: bool,
    pub can_rollback: bool,
    status: String,
    changes: Vec<String>,
    conflicts: Vec<String>,
}

impl Report {
    pub fn status(&self) -> &'static str {
        orbist_trace::skip!("Presentation of already recorded deployment health");
        match self.status.as_str() {
            "review" => tr!("Review local edits"),
            "interrupted" => tr!("Deployment interrupted"),
            _ if self.desired_revision != self.applied_revision => tr!("Update pending"),
            _ if self.drift => tr!("Drift detected"),
            _ => tr!("Up to date"),
        }
    }

    pub fn actions(&self) -> Vec<Operation> {
        orbist_trace::skip!("A local edit blocks automated replacement");
        let mut actions = vec![];
        if self.status != "review" && self.conflicts.is_empty() {
            if self.drift {
                actions.push(if self.applied_revision == self.desired_revision {
                    Operation::Repair
                } else {
                    Operation::Apply
                });
            }
            if self.can_rollback {
                actions.push(Operation::Rollback);
            }
        }
        actions
    }
}

pub(crate) struct Row {
    pub account: String,
    pub report: Option<Report>,
    pub failed: bool,
    pub settings: Option<Vec<(String, String)>>,
}

impl Local {
    pub(crate) fn check(&self, action: Option<(&str, Operation, &Report)>) -> Vec<Row> {
        orbist_trace::event!("desktop.home_check", "change":action.is_some());
        let mut rows = Vec::new();
        for (account, harness) in &self.logins {
            let target = Target {
                account: account.clone(),
                device: self.device.clone(),
                platform: std::env::consts::OS.to_owned(),
                project: self.project.clone(),
                profile: harness.clone(),
            };
            let mut failed = false;
            if let Some((name, operation, reviewed)) = action
                && name == account
            {
                let command = match operation {
                    Operation::Apply => "apply",
                    Operation::Repair => "repair",
                    Operation::Rollback => "rollback",
                };
                let current = inspect(&self.data, &target, harness, "doctor")
                    .ok()
                    .flatten()
                    .and_then(|value| serde_json::from_value::<Report>(value).ok());
                failed = current.as_ref() != Some(reviewed)
                    || !reviewed.actions().contains(&operation)
                    || !matches!(inspect(&self.data, &target, harness, command), Ok(Some(_)));
            }
            let report = match inspect(&self.data, &target, harness, "doctor") {
                Ok(Some(value)) => serde_json::from_value(value).ok(),
                Ok(None) if !failed => continue,
                _ => None,
            };
            let settings = report.as_ref().and_then(|report: &Report| {
                let plan = home::load(&self.data.join("approved-home"), &target).ok()?;
                if plan.revision != report.desired_revision {
                    return None;
                }
                let values = serde_json::to_value(&plan).ok()?;
                plan.sources
                    .into_iter()
                    .map(|(key, source)| {
                        let value = match key.split_once('.') {
                            Some((group, name)) => values.get(group)?.get(name)?,
                            None => values.get(&key)?,
                        };
                        let value = value
                            .as_str()
                            .map_or_else(|| value.to_string(), str::to_owned);
                        Some((format!("{key} = {value}"), source))
                    })
                    .collect()
            });
            rows.push(Row {
                settings,
                account: account.clone(),
                report,
                failed,
            });
        }
        rows
    }
}

#[derive(Default)]
pub(crate) struct State {
    pub local: Option<Local>,
    pub rows: Vec<Row>,
    pub busy: bool,
    pub review: Option<(String, Operation)>,
}
