use orbist_engine::execution::{
    self, Window, assignment, cut_off, interrupted_point, next_turn, pool_account,
    record_pushed_limit, record_window, select_account, set_account_metric,
};

use super::{Action, Record, Unsupported};
use crate::{Sim, world::FAILED};

impl Sim {
    pub(super) fn pool(&mut self, action: Action<'_>) -> Result<bool, Unsupported> {
        if !matches!(
            action,
            Action::PoolWindow(..)
                | Action::RateHeader(..)
                | Action::AccountMetric(..)
                | Action::SelectAccount(..)
                | Action::RaceCrew(..)
                | Action::CutOff(..)
                | Action::NextTurn(..)
        ) {
            return Ok(false);
        }
        let mut journal = self.world.journal(&self.world.home)?;
        match action {
            Action::PoolWindow(account, pool, name, remaining, resets_at) => {
                let window = Window {
                    observed_at: None,
                    name: name.to_owned(),
                    remaining: u32::try_from(remaining).map_err(|_| FAILED)?,
                    resets_at,
                };
                record_window(&mut journal, account, pool, window, self.now / 1000)
                    .map_err(|_| FAILED)?;
            }
            Action::RateHeader(account, pool, remaining, resets_at) => {
                let remaining = u32::try_from(remaining).map_err(|_| FAILED)?;
                record_pushed_limit(&mut journal, account, pool, remaining, resets_at)
                    .map_err(|_| FAILED)?;
            }
            Action::AccountMetric(account, key, value) => {
                set_account_metric(&mut journal, account, key, value).map_err(|_| FAILED)?;
            }
            Action::SelectAccount(task, pool, mode) => {
                let held = select_account(&mut journal, task, pool, mode).map_err(|_| FAILED)?;
                if held.account.is_none() {
                    execution::queue(&mut journal, task).map_err(|_| FAILED)?;
                }
            }
            Action::RaceCrew(first, second, pool) => {
                for task in [first, second] {
                    self.pool(Action::SelectAccount(task, pool, "Auto"))?;
                }
            }
            Action::CutOff(task, _) => {
                cut_off(&mut journal, task, self.now / 1000).map_err(|_| FAILED)?;
            }
            Action::NextTurn(task) => {
                let point = interrupted_point(&journal, task).map_err(|_| FAILED)?;
                next_turn(&mut journal, task, &point).map_err(|_| FAILED)?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn pool_record(&self, record: Record<'_>) -> Option<Vec<String>> {
        let journal = self.world.journal(&self.world.home).ok()?;
        let held = |task: &str| assignment(&journal, task).ok().flatten();
        match record {
            Record::PoolWindows(account, pool) => Some(
                pool_account(&journal, account)
                    .ok()?
                    .pools
                    .get(pool)?
                    .iter()
                    .map(|window| {
                        format!("{}:{}@{}", window.name, window.remaining, window.resets_at)
                    })
                    .collect(),
            ),
            Record::AccountRank(task) => held(task).map(|held| held.ranked),
            Record::Account(task) => held(task).map(|held| held.account.into_iter().collect()),
            Record::TurnBindings(task) => held(task).map(|held| held.turns),
            Record::SwitchOffers(task) => held(task).map(|held| held.offers),
            Record::Blocked(task) => held(task).map(|held| held.blocked.into_iter().collect()),
            Record::Held => Some(
                execution::held_assignments(&journal)
                    .ok()
                    .filter(|held| !held.is_empty())?,
            ),
            Record::SelectionTokens => Some(vec!["0".to_owned()]),
            _ => None,
        }
    }
}
