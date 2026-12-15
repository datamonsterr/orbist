use orbist_fleet::Coordinator;
use orbist_protocol::PeerIdentity;

use super::routing::identified;

pub const DEBUG_VIEW: &str = "debug-view";

pub fn identify_debug_viewer(
    home: &Coordinator,
    viewer: &PeerIdentity,
) -> Result<(), &'static str> {
    identified(home, viewer).map_err(super::Doubt::reason)
}

pub fn authorize_debug(home: &Coordinator, viewer: &PeerIdentity) -> Result<(), &'static str> {
    identify_debug_viewer(home, viewer)?;
    if home.capabilities(&viewer.node_key).contains(DEBUG_VIEW) {
        Ok(())
    } else {
        Err("unsupported")
    }
}
