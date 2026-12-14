use crate::Sim;
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_net::Transport;
use orbist_store::Store;
use std::path::Path;

impl Sim {
    pub fn reopen_home(&mut self, path: &Path) -> Result<(), ReplicaError> {
        let home = &self.nodes[&self.home].transport;
        let identity = home.local_identity().clone();
        let address = home.local_address();
        self.coordinator = Coordinator::new(identity.clone(), address);
        self.coordinator = Coordinator::restore(identity, address, Store::open(path)?)?;
        self.external_home = true;
        Ok(())
    }
}
