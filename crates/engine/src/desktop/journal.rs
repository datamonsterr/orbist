use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_store::{Change, Record, Scope};

pub struct Journal<'a>(pub &'a mut Coordinator);

impl Durable for Journal<'_> {
    fn lookup(&self, scope: Scope, key: &str) -> Result<Option<Record>, ReplicaError> {
        orbist_trace::skip!("Read-only desktop journal lookup");
        self.0.lookup(scope, key)
    }

    fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
        self.0.records(scope)
    }

    fn records_with_prefix(&self, scope: Scope, prefix: &str) -> Result<Vec<Record>, ReplicaError> {
        orbist_trace::skip!("Read-only desktop journal prefix scan");
        self.0.records_with_prefix(scope, prefix)
    }

    fn record(&mut self, changes: &[Change]) -> Result<(), ReplicaError> {
        self.0
            .commit_with(None, changes)
            .map_err(|_| ReplicaError::Unreplicated)
    }
}
