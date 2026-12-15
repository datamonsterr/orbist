use orbist_engine::execution::{
    RouteJob, RouteOption, Selection, add_route_option, decide_route, keep_route_job, mark_stale,
    record_route_usage, reset_allowance, route_job, route_options, set_selection, usage_report,
};

use super::{Action, Record, Unsupported};
use crate::{Sim, world::FAILED};

impl Sim {
    pub(super) fn explain(&mut self, action: Action<'_>) -> Result<bool, Unsupported> {
        match action {
            Action::RouteOption(source, account, model) => {
                let mut journal = self.world.journal(&self.world.home)?;
                let option = RouteOption {
                    local: source == "local",
                    account: account.to_owned(),
                    model: model.to_owned(),
                };
                add_route_option(&mut journal, option).map_err(|_| FAILED)?;
            }
            Action::RouteJob(task, mode, level, stage) => {
                let mut journal = self.world.journal(&self.world.home)?;
                let job = RouteJob {
                    mode: mode.to_owned(),
                    level: level.to_owned(),
                    stage: stage.to_owned(),
                    budget: None,
                    estimate: 0,
                };
                keep_route_job(&mut journal, task, &job).map_err(|_| FAILED)?;
            }
            Action::Quota(account, _, sample @ ("unknown" | "stale")) => {
                if sample == "stale" {
                    let home = self.home.clone();
                    self.report_allowance(&home, account, "now", "1")?;
                    let mut journal = self.world.journal(&self.world.home)?;
                    mark_stale(&mut journal, account).map_err(|_| FAILED)?;
                }
            }
            Action::Quota(account, "reset", value) if self.has_route_options()? => {
                let remaining = value.parse().map_err(|_| FAILED)?;
                let mut journal = self.world.journal(&self.world.home)?;
                reset_allowance(&mut journal, account, remaining).map_err(|_| FAILED)?;
            }
            Action::Limit(task, "budget", value) if self.job(task)?.is_some() => {
                let budget = value.parse().map_err(|_| FAILED)?;
                self.revise(task, |job| job.budget = Some(budget))?;
            }
            Action::Estimate(task, value) => {
                let estimate = value.parse().map_err(|_| FAILED)?;
                self.revise(task, |job| job.estimate = estimate)?;
            }
            Action::Launch(task) if self.job(task)?.is_some() => self.launch_route(task)?,
            Action::Spend(_, charge, amount) if self.job(charge)?.is_some() => {
                let amount = amount.parse().map_err(|_| FAILED)?;
                let mut journal = self.world.journal(&self.world.home)?;
                record_route_usage(&mut journal, charge, amount).map_err(|_| FAILED)?;
                return Ok(false);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn has_route_options(&self) -> Result<bool, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        Ok(!route_options(&journal).map_err(|_| FAILED)?.is_empty())
    }

    fn job(&self, task: &str) -> Result<Option<RouteJob>, Unsupported> {
        let Ok(journal) = self.world.journal(&self.world.home) else {
            return Ok(None);
        };
        route_job(&journal, task).map_err(|_| FAILED)
    }

    fn revise(
        &mut self,
        task: &str,
        change: impl FnOnce(&mut RouteJob),
    ) -> Result<(), Unsupported> {
        let mut job = self.job(task)?.ok_or(FAILED)?;
        change(&mut job);
        let mut journal = self.world.journal(&self.world.home)?;
        keep_route_job(&mut journal, task, &job).map_err(|_| FAILED)
    }

    fn launch_route(&mut self, task: &str) -> Result<(), Unsupported> {
        let job = self.job(task)?.ok_or(FAILED)?;
        let journal = self.world.journal(&self.world.home)?;
        let Some(decision) = decide_route(&journal, task).map_err(|_| FAILED)? else {
            return Ok(());
        };
        if job.budget.is_some_and(|budget| job.estimate > budget) {
            let blocked = vec![
                "budget".to_owned(),
                job.estimate.to_string(),
                job.budget.unwrap_or_default().to_string(),
            ];
            self.world.over_budget.insert(task.to_owned(), blocked);
            return Ok(());
        }
        let machine = self
            .world
            .signed_in
            .iter()
            .find(|(_, account)| *account == decision.account)
            .map(|(machine, _)| machine.clone())
            .ok_or(FAILED)?;
        self.tune(&format!("model:{}", decision.account), &decision.model)?;
        let mut journal = self.world.journal(&self.world.home)?;
        let chosen = Selection {
            machine,
            account: decision.account,
            model: decision.model,
        };
        set_selection(&mut journal, task, &chosen).map_err(|_| FAILED)?;
        self.launch(task, None)
    }

    pub(super) fn route_record(&self, record: Record<'_>) -> Option<Vec<String>> {
        let journal = self.world.journal(&self.world.home).ok()?;
        match record {
            Record::RouteExplanation(task) => {
                let job = route_job(&journal, task).ok()??;
                Some(decide_route(&journal, task).ok()??.explanation(&job))
            }
            Record::UsageReport => usage_report(&journal).ok(),
            Record::Blocked(task) => self.world.over_budget.get(task).cloned(),
            _ => None,
        }
    }
}
