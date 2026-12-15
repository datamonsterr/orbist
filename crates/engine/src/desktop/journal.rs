use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_store::{Change, Record, Scope};

pub struct Journal<'a>(pub &'a mut Coordinator);

impl Durable for Journal<'_> {
    fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
        self.0.records(scope)
    }

    fn record(&mut self, changes: &[Change]) -> Result<(), ReplicaError> {
        self.0
            .commit_with(None, changes)
            .map_err(|_| ReplicaError::Unreplicated)
    }
}
