#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::{fs, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};

use common::{replica, scratch, topology};
use orbist_fleet::{
    Follower as _, HomeMove, Link, MoveError, MoveStatus, MoveStep, Project, Relay, Remote,
    ReplicaError, Replicated, Reply, Request,
};
use orbist_net::{MemoryNetwork, MemoryTransport};
use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};

struct Fleet {
    network: MemoryNetwork,
    desk: Link,
    server: Link,
    relay: Relay,
    transports: [Arc<MemoryTransport>; 2],
    source: PathBuf,
    staging: PathBuf,
}

const NAMES: [&str; 2] = ["desk", "server"];

fn address(index: usize) -> SocketAddr {
    SocketAddr::from(([100, 64, 3, u8::try_from(index).unwrap() + 1], 4101))
}

impl Fleet {
    fn new(label: &str) -> Self {
        let network = MemoryNetwork::new();
        let relay = Relay::start().unwrap();
        let topology = topology(&NAMES, None);
        let transports = [0, 1].map(|index| {
            let identity = PeerIdentity {
                node_key: NodeKey(NAMES[index].to_owned()),
                tailnet_id: TailnetId("team".to_owned()),
                device_name: NAMES[index].to_owned(),
            };
            Arc::new(network.bind(identity, address(index)))
        });
        let desk = Link::new(replica(NAMES[0], &topology));
        let server = Link::new(replica(NAMES[1], &topology));
        relay.serve(Arc::clone(&transports[0]), desk.clone(), |_| true);
        relay.serve(Arc::clone(&transports[1]), server.clone(), |_| true);
        let root = scratch(label);
        let source = root.join("app");
        fs::create_dir_all(source.join("src")).unwrap();
        fs::write(source.join("src/main"), "unsaved").unwrap();
        Self {
            network,
            desk,
            server,
            relay,
            transports,
            source,
            staging: root.join("staging"),
        }
    }

    fn remote(&self, from: usize, to: usize) -> Remote<MemoryTransport> {
        Remote::new(
            self.relay.clone(),
            Arc::clone(&self.transports[from]),
            NAMES[to],
            address(to),
            Duration::from_secs(2),
        )
    }

    fn home(&self) -> Replicated<Remote<MemoryTransport>> {
        Replicated::new(self.desk.clone(), vec![self.remote(0, 1)])
    }

    fn projects(&self) -> Vec<Project> {
        vec![Project {
            name: "app".to_owned(),
            root: self.source.clone(),
        }]
    }

    fn drive(&self, moving: &mut HomeMove) -> Result<(), MoveError> {
        moving.drive(
            &mut self.home(),
            &mut self.remote(0, 1),
            &self.projects(),
            1,
        )
    }

    fn accept(&self) {
        self.server.lock().accept_moves_into(self.staging.clone());
    }
}

#[test]
fn a_move_carries_the_project_files_and_reopens_at_every_step() {
    let fleet = Fleet::new("carry");
    fleet.accept();
    HomeMove::start(&mut fleet.home(), "m1", "desk", "server").unwrap();
    while fleet.desk.lock().authority().is_some() {
        let mut moving = HomeMove::load(&fleet.home(), "m1").unwrap().unwrap();
        fleet.drive(&mut moving).unwrap();
    }
    assert_eq!(
        fs::read_to_string(fleet.staging.join("m1/app/src/main")).unwrap(),
        "unsaved"
    );
    let mut receiving = Replicated::new(fleet.server.clone(), vec![fleet.remote(1, 0)]);
    let mut moved = HomeMove::load(&receiving, "m1").unwrap().unwrap();
    assert_eq!(moved.step, MoveStep::Startup);
    moved.finish(&mut receiving).unwrap();
    assert_eq!(moved.writer(), Some("server"));
    let seen = HomeMove::load(&fleet.home(), "m1").unwrap().unwrap();
    assert_eq!(seen.status, MoveStatus::Completed);
    assert!(matches!(
        HomeMove::start(&mut fleet.home(), "m2", "desk", "server"),
        Err(MoveError::Durability(ReplicaError::NotLeader))
    ));
}

#[test]
fn a_computer_that_does_not_accept_moves_leaves_the_home_in_place() {
    let fleet = Fleet::new("rejected");
    let mut moving = HomeMove::start(&mut fleet.home(), "m1", "desk", "server").unwrap();
    assert!(matches!(
        fleet.drive(&mut moving),
        Err(MoveError::Refused(_))
    ));
    assert_eq!(moving.status, MoveStatus::Cancelled);
    assert_eq!(fleet.desk.lock().authority(), Some(1));
}

#[test]
fn a_move_cannot_replace_a_staged_checkout_in_use() {
    let fleet = Fleet::new("busy");
    fleet.accept();
    let mut moving = HomeMove::start(&mut fleet.home(), "m1", "desk", "server").unwrap();
    while moving.step < MoveStep::LiveCopy {
        fleet.drive(&mut moving).unwrap();
    }
    let app = fleet.staging.join("m1/app");
    fs::create_dir_all(&app).unwrap();
    fs::write(app.join("local"), "unsaved").unwrap();
    let _turn = orbist_fleet::checkpoint::checkout::Reservation::turn(&app, "task-1").unwrap();
    assert!(matches!(
        fleet.drive(&mut moving),
        Err(MoveError::Refused(reason)) if reason.contains("task-1")
    ));
    assert_eq!(fs::read_to_string(app.join("local")).unwrap(), "unsaved");
    assert_eq!(moving.writer(), Some("desk"));
}

#[test]
fn a_copy_that_cannot_be_written_cancels_the_move() {
    let fleet = Fleet::new("full");
    fleet.accept();
    let mut moving = HomeMove::start(&mut fleet.home(), "m1", "desk", "server").unwrap();
    while moving.step < MoveStep::LiveCopy {
        fleet.drive(&mut moving).unwrap();
    }
    fs::remove_dir_all(&fleet.staging).unwrap();
    fs::write(&fleet.staging, "no room").unwrap();
    assert!(matches!(
        fleet.drive(&mut moving),
        Err(MoveError::Refused(_))
    ));
    assert_eq!(moving.status, MoveStatus::Cancelled);
    assert_eq!(moving.writer(), Some("desk"));
    assert_eq!(fleet.desk.lock().authority(), Some(1));
}

#[test]
fn a_lost_peer_stops_the_move_without_moving_authority() {
    let fleet = Fleet::new("lost");
    fleet.accept();
    let mut moving = HomeMove::start(&mut fleet.home(), "m1", "desk", "server").unwrap();
    fleet.drive(&mut moving).unwrap();
    fleet
        .network
        .set_running(&NodeKey("server".to_owned()), false);
    assert!(fleet.drive(&mut moving).is_err());
    assert_eq!(moving.step, MoveStep::Projects);
    assert_eq!(fleet.desk.lock().authority(), Some(1));
    assert_eq!(
        fs::read_to_string(fleet.source.join("src/main")).unwrap(),
        "unsaved"
    );
    fleet
        .network
        .set_running(&NodeKey("server".to_owned()), true);
    while fleet.desk.lock().authority().is_some() {
        fleet.drive(&mut moving).unwrap();
    }
}

#[test]
fn a_move_carries_a_file_larger_than_a_frame() {
    let fleet = Fleet::new("large");
    fleet.accept();
    let content: Vec<u8> = (0..3 * orbist_net::MAX_FRAME_BYTES)
        .map(|index| u8::try_from(index % 251).unwrap())
        .collect();
    fs::write(fleet.source.join("src/large"), &content).unwrap();
    HomeMove::start(&mut fleet.home(), "m1", "desk", "server").unwrap();
    while fleet.desk.lock().authority().is_some() {
        let mut moving = HomeMove::load(&fleet.home(), "m1").unwrap().unwrap();
        fleet.drive(&mut moving).unwrap();
    }
    assert!(fs::read(fleet.staging.join("m1/app/src/large")).unwrap() == content);
}

#[test]
fn staging_is_not_bound_by_the_request_deadline() {
    let fleet = Fleet::new("patient-stage");
    let hurried = Remote::new(
        fleet.relay.clone(),
        Arc::clone(&fleet.transports[0]),
        NAMES[1],
        address(1),
        Duration::ZERO,
    );
    let reply = hurried.call(Request::Stage {
        moving: "m1".to_owned(),
        projects: Vec::new(),
    });
    assert!(matches!(reply, Some(Reply::Staged(_))), "{reply:?}");
}
