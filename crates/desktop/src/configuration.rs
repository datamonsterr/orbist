use std::path::PathBuf;

use orbist_engine::setup::{home::Target, inherited::inspect};
use serde::Deserialize;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    Apply,
    Repair,
    Rollback,
}

#[derive(Clone, Eq, PartialEq)]
pub struct Local {
    pub(crate) data: PathBuf,
    pub(crate) device: String,
    pub(crate) project: String,
    pub(crate) logins: Vec<(String, String)>,
}

#[derive(Deserialize)]
pub(crate) struct Report {
    pub desired_revision: String,
    pub applied_revision: String,
    pub drift: bool,
    pub can_rollback: bool,
    status: String,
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
        if self.status != "review" {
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
}

impl Local {
    pub(crate) fn check(&self, action: Option<(&str, Operation)>) -> Vec<Row> {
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
            if let Some((name, operation)) = action
                && name == account
            {
                let command = match operation {
                    Operation::Apply => "apply",
                    Operation::Repair => "repair",
                    Operation::Rollback => "rollback",
                };
                failed = !matches!(inspect(&self.data, &target, harness, command), Ok(Some(_)));
            }
            let report = match inspect(&self.data, &target, harness, "doctor") {
                Ok(Some(value)) => serde_json::from_value(value).ok(),
                Ok(None) if !failed => continue,
                _ => None,
            };
            rows.push(Row {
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
}
