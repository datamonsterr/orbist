use orbist_domain::tasks::TaskId;
use orbist_engine::work::{self, Attached, Binding};

use super::Unsupported;
use crate::{Sim, world::FAILED};

fn binding(actor: &str) -> Binding {
    Binding {
        nonce: format!("nonce-{actor}"),
        account: "personal".to_owned(),
        session: format!("session-{actor}"),
        workspace: actor.to_owned(),
        generation: 1,
    }
}

impl Sim {
    pub(super) fn turn(&mut self, actor: &str, task: &str, text: &str) -> Result<(), Unsupported> {
        let store = self.world.worker_store(actor)?;
        work::checkpoint_turn(store, &TaskId(task.to_owned()), &binding(actor), text)
            .map_err(|_| FAILED)?;
        self.world.turns.insert(task.to_owned(), actor.to_owned());
        Ok(())
    }

    pub(super) fn expire_session(&mut self, actor: &str) -> Result<(), Unsupported> {
        let tasks: Vec<String> = self
            .world
            .turns
            .iter()
            .filter(|(_, holder)| *holder == actor)
            .map(|(task, _)| task.clone())
            .collect();
        for task in tasks {
            let store = self.world.worker_store(actor)?;
            work::expire_session(store, &TaskId(task)).map_err(|_| FAILED)?;
        }
        Ok(())
    }

    pub(super) fn attached(&self, task: &str) -> Result<Option<Attached>, Unsupported> {
        let Some(actor) = self.world.turns.get(task) else {
            return Ok(None);
        };
        let store = self.world.stored(actor).ok_or(FAILED)?;
        work::attach(store, &TaskId(task.to_owned()), &binding(actor))
            .map(Some)
            .map_err(|_| FAILED)
    }

    pub(super) fn completed(&self) -> Result<Vec<String>, Unsupported> {
        let mut completed = Vec::new();
        for (task, actor) in &self.world.turns {
            let store = self.world.stored(actor).ok_or(FAILED)?;
            if work::turn_completed(store, &TaskId(task.clone())).map_err(|_| FAILED)? {
                completed.push(task.clone());
            }
        }
        Ok(completed)
    }
}
