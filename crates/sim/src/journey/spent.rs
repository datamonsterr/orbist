use orbist_domain::tasks::TaskId;
use orbist_engine::work;

use super::Unsupported;
use crate::{Sim, world::FAILED};

impl Sim {
    pub(super) fn race_answers(
        &mut self,
        task: &str,
        first: &str,
        second: &str,
    ) -> Result<(), Unsupported> {
        let lost = self
            .world
            .service
            .crashed_at([&self.home, &self.home], "before commit");
        for offered in [first, second] {
            let (device, answer) = offered.split_once(':').ok_or(Unsupported("answer"))?;
            self.world
                .answers
                .insert((device.to_owned(), task.to_owned()), answer.to_owned());
            if !lost {
                self.answer_again(device, task)?;
            }
        }
        Ok(())
    }

    pub(super) fn answer_again(&mut self, device: &str, task: &str) -> Result<bool, Unsupported> {
        let asked = (device.to_owned(), task.to_owned());
        let Some(answer) = self.world.answers.get(&asked).cloned() else {
            return Ok(false);
        };
        let peer = self.sender(device)?;
        let worker = self.worker()?;
        let key = self.node_key(&worker)?;
        let released = work::answer_spent(
            &mut self.coordinator,
            &peer,
            &TaskId(task.to_owned()),
            &answer,
            &key,
        )
        .map_err(|_| FAILED)?;
        if let Some(order) = released
            && !self.is_task(task)
        {
            self.world.orders.push((worker, order));
        }
        Ok(true)
    }
}
