use std::{collections::BTreeMap, fs};

use orbist_domain::{projects::NavigationTarget, tasks::TaskId};
use orbist_engine::{
    execution,
    work::{self, Resume},
};

use super::Unsupported;
use crate::{
    Sim,
    world::{FAILED, Scratch},
};

#[derive(Default)]
pub(crate) struct Fixes {
    pub(crate) sources: BTreeMap<String, Scratch>,
    folders: BTreeMap<String, Scratch>,
    edits: BTreeMap<String, (String, String)>,
    pub(crate) changed: Vec<String>,
}

fn task_id(task: &str) -> TaskId {
    TaskId(task.to_owned())
}

impl Sim {
    pub(super) fn assigned_task(&self, device: &str) -> Option<String> {
        self.world
            .orders
            .iter()
            .rev()
            .find(|(worker, _)| worker == device)
            .map(|(_, order)| order.attempt.task_id.0.clone())
    }

    pub(super) fn source(&self, device: &str, name: &str) -> Option<Vec<String>> {
        let directory = self.world.fixes.sources.get(device)?;
        Some(
            fs::read_to_string(directory.path().join(name))
                .into_iter()
                .collect(),
        )
    }

    fn crashed_before_checks(&self, device: &str) -> bool {
        self.world
            .service
            .crashed_at([device, device], "before checks")
    }

    fn write_fix(&mut self, device: &str, name: &str, content: &str) -> Result<(), Unsupported> {
        if !self.world.fixes.sources.contains_key(device) {
            let directory = Scratch::new()?;
            self.world
                .fixes
                .sources
                .insert(device.to_owned(), directory);
        }
        let path = self.world.fixes.sources[device].path().join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|_| FAILED)?;
        }
        fs::write(path, content).map_err(|_| FAILED)?;
        let covered = match self.assigned_task(device) {
            Some(task) => work::allows(&self.coordinator, &task, "edit").map_err(|_| FAILED)?,
            None => false,
        };
        if !covered {
            self.world.service.apply(device, &format!("edit:{name}"));
        }
        Ok(())
    }

    pub(super) fn edit_source(
        &mut self,
        device: &str,
        task: &str,
        name: &str,
        content: &str,
    ) -> Result<(), Unsupported> {
        work::intend_edit(
            &mut self.coordinator,
            &task_id(task),
            &work::spec_digest(content),
        )
        .map_err(|_| FAILED)?;
        self.world
            .fixes
            .edits
            .insert(task.to_owned(), (name.to_owned(), content.to_owned()));
        self.write_fix(device, name, content)
    }

    pub(super) fn require(&mut self, task: &str, criterion: &str) -> Result<(), Unsupported> {
        work::require(&mut self.coordinator, &task_id(task), criterion).map_err(|_| FAILED)
    }

    pub(super) fn check_task(
        &mut self,
        device: &str,
        task: &str,
        result: &str,
    ) -> Result<(), Unsupported> {
        if self.crashed_before_checks(device) {
            return Ok(());
        }
        work::record_check(&mut self.coordinator, &task_id(task), result).map_err(|_| FAILED)
    }

    pub(super) fn finish(&mut self, device: &str, task: &str) -> Result<(), Unsupported> {
        if self.crashed_before_checks(device) {
            return Ok(());
        }
        let journal = self.world.journal(&self.world.home)?;
        let spec = execution::setting(&journal, "spec")
            .map_err(|_| FAILED)?
            .value;
        if let Some(spec) = &spec {
            self.maintain_spec(task, spec)?;
        }
        work::finish_task(&mut self.coordinator, &task_id(task), spec.as_deref())
            .map_err(|_| FAILED)
    }

    fn maintain_spec(&mut self, task: &str, spec: &str) -> Result<(), Unsupported> {
        let project = self
            .world
            .orders
            .iter()
            .find(|(_, order)| order.attempt.task_id.0 == task)
            .map(|(_, order)| order.target);
        let Some(NavigationTarget::Project(project)) = project else {
            return Err(Unsupported("task outside a project"));
        };
        let name = self.world.name(NavigationTarget::Project(project));
        if !self.world.fixes.folders.contains_key(&name) {
            let directory = Scratch::new()?;
            self.world.fixes.folders.insert(name.clone(), directory);
        }
        let file = self.world.fixes.folders[&name].path().join(spec);
        work::publish_spec(
            &mut self.coordinator,
            task,
            &file,
            &work::spec_digest(""),
            &format!("{task} verified\n"),
        )
        .map_err(|_| FAILED)?;
        self.world.fixes.changed.push(spec.to_owned());
        Ok(())
    }

    pub(super) fn resume_fix(&mut self, task: &str) -> Result<bool, Unsupported> {
        let Some((name, content)) = self.world.fixes.edits.get(task).cloned() else {
            return Ok(false);
        };
        let worker = self
            .world
            .orders
            .iter()
            .find(|(_, order)| order.attempt.task_id.0 == task)
            .map(|(worker, _)| worker.clone())
            .ok_or(Unsupported("unassigned task"))?;
        loop {
            let present = self
                .source(&worker, &name)
                .and_then(|found| found.first().map(|text| work::spec_digest(text)));
            let next = work::resume_point(&self.coordinator, &task_id(task), present.as_deref())
                .map_err(|_| FAILED)?;
            match next {
                Resume::Edit => self.write_fix(&worker, &name, &content)?,
                Resume::Verify => self.check_task(&worker, task, "passed")?,
                Resume::Finish => self.finish(&worker, task)?,
                Resume::Nothing => return Ok(true),
            }
        }
    }

    pub(super) fn evidence(&self, task: &str) -> Result<Vec<String>, Unsupported> {
        let summary = work::task_summary(&self.coordinator, &task_id(task)).map_err(|_| FAILED)?;
        let trail = work::evidence(&self.coordinator, &task_id(task)).map_err(|_| FAILED)?;
        Ok(summary.into_iter().chain(trail).collect())
    }
}
