use orbist_fleet::Coordinator;
use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};
use orbist_store::Store;

pub fn home(dir: &std::path::Path, name: &str) -> anyhow::Result<Coordinator> {
    Ok(Coordinator::restore(
        PeerIdentity {
            node_key: NodeKey(format!("node-{name}")),
            device_name: name.into(),
            tailnet_id: TailnetId(name.into()),
        },
        ([127, 0, 0, 1], 0).into(),
        Store::open(&dir.join(name))?,
    )?)
}
