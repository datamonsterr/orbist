use std::collections::{BTreeMap, BTreeSet};

use petgraph::{algo::is_cyclic_directed, graphmap::DiGraphMap};
use serde::{Deserialize, Serialize};

use crate::tasks::TaskId;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub id: TaskId,
    pub work: String,
    pub parents: BTreeSet<TaskId>,
    pub tags: BTreeSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    Waiting,
    Ready,
    Succeeded,
    Failed,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    Cycle,
    MissingParent(TaskId),
    Duplicate(TaskId),
    NotReady(TaskId),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Node {
    step: Step,
    state: StepState,
    changed_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    revision: u64,
    nodes: BTreeMap<TaskId, Node>,
}

impl Plan {
    pub fn new(steps: impl IntoIterator<Item = Step>) -> Result<Self, PlanError> {
        Ok(Self {
            revision: 1,
            nodes: checked(steps)?,
        })
    }

    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    #[must_use]
    pub fn state(&self, id: &TaskId) -> Option<StepState> {
        self.nodes.get(id).map(|node| node.state)
    }

    #[must_use]
    pub fn tags(&self, id: &TaskId) -> Option<&BTreeSet<String>> {
        self.nodes.get(id).map(|node| &node.step.tags)
    }

    #[must_use]
    pub fn changed_at(&self, id: &TaskId) -> Option<u64> {
        self.nodes.get(id).map(|node| node.changed_at)
    }

    #[must_use]
    pub fn step(&self, id: &TaskId) -> Option<&Step> {
        self.nodes.get(id).map(|node| &node.step)
    }

    pub fn ids(&self) -> impl Iterator<Item = &TaskId> {
        self.nodes.keys()
    }

    pub fn release(&mut self) -> Vec<TaskId> {
        let ready: Vec<TaskId> = self
            .nodes
            .iter()
            .filter(|(_, node)| {
                node.state == StepState::Waiting
                    && node
                        .step
                        .parents
                        .iter()
                        .all(|parent| self.state(parent) == Some(StepState::Succeeded))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in &ready {
            self.set(id, StepState::Ready);
        }
        ready
    }

    pub fn succeed(&mut self, id: &TaskId) -> Result<Vec<TaskId>, PlanError> {
        self.settle(id, StepState::Succeeded)?;
        Ok(self.release())
    }

    pub fn fail(&mut self, id: &TaskId) -> Result<(), PlanError> {
        self.settle(id, StepState::Failed)?;
        self.block_descendants();
        Ok(())
    }

    pub fn revise(
        &mut self,
        steps: impl IntoIterator<Item = Step>,
    ) -> Result<Vec<TaskId>, PlanError> {
        let mut nodes = checked(steps)?;
        for (id, node) in &mut nodes {
            if let Some(old) = self.nodes.get(id) {
                node.step.tags.extend(old.step.tags.iter().cloned());
                if old.step.work == node.step.work
                    && old.step.parents == node.step.parents
                    && old.state != StepState::Blocked
                {
                    node.state = old.state;
                    node.changed_at = old.changed_at;
                }
            }
        }
        self.revision += 1;
        invalidate_descendants(&self.nodes, &mut nodes, self.revision);
        self.nodes = nodes;
        self.block_descendants();
        Ok(self.release())
    }

    fn settle(&mut self, id: &TaskId, outcome: StepState) -> Result<(), PlanError> {
        if self.state(id) != Some(StepState::Ready) {
            return Err(PlanError::NotReady(id.clone()));
        }
        self.set(id, outcome);
        Ok(())
    }

    fn set(&mut self, id: &TaskId, state: StepState) {
        if let Some(node) = self.nodes.get_mut(id) {
            node.state = state;
        }
    }

    fn block_descendants(&mut self) {
        loop {
            let blocked: Vec<TaskId> = self
                .nodes
                .iter()
                .filter(|(_, node)| {
                    node.state != StepState::Blocked
                        && node.step.parents.iter().any(|parent| {
                            matches!(
                                self.state(parent),
                                Some(StepState::Failed | StepState::Blocked)
                            )
                        })
                })
                .map(|(id, _)| id.clone())
                .collect();
            if blocked.is_empty() {
                return;
            }
            for id in &blocked {
                self.set(id, StepState::Blocked);
            }
        }
    }
}

fn invalidate_descendants(
    old: &BTreeMap<TaskId, Node>,
    new: &mut BTreeMap<TaskId, Node>,
    revision: u64,
) {
    let mut stale: BTreeSet<TaskId> = new
        .iter()
        .filter(|(id, node)| {
            old.get(*id).is_none_or(|before| {
                before.step.work != node.step.work || before.step.parents != node.step.parents
            })
        })
        .map(|(id, _)| id.clone())
        .collect();
    loop {
        let children: Vec<TaskId> = new
            .iter()
            .filter(|(id, node)| {
                !stale.contains(*id)
                    && node
                        .step
                        .parents
                        .iter()
                        .any(|parent| stale.contains(parent))
            })
            .map(|(id, _)| id.clone())
            .collect();
        if children.is_empty() {
            break;
        }
        stale.extend(children);
    }
    for (id, node) in new {
        if stale.contains(id) {
            node.state = StepState::Waiting;
            node.changed_at = revision;
        } else if let Some(before) = old.get(id) {
            node.changed_at = before.changed_at;
        }
    }
}

fn checked(steps: impl IntoIterator<Item = Step>) -> Result<BTreeMap<TaskId, Node>, PlanError> {
    let mut nodes = BTreeMap::new();
    for step in steps {
        let id = step.id.clone();
        let node = Node {
            step,
            state: StepState::Waiting,
            changed_at: 1,
        };
        if nodes.insert(id.clone(), node).is_some() {
            return Err(PlanError::Duplicate(id));
        }
    }
    let mut graph = DiGraphMap::<&str, ()>::new();
    for (id, node) in &nodes {
        graph.add_node(id.0.as_str());
        for parent in &node.step.parents {
            if !nodes.contains_key(parent) {
                return Err(PlanError::MissingParent(parent.clone()));
            }
            graph.add_edge(parent.0.as_str(), id.0.as_str(), ());
        }
    }
    if is_cyclic_directed(&graph) {
        return Err(PlanError::Cycle);
    }
    Ok(nodes)
}
