use std::net::{IpAddr, SocketAddr};

use mdns_sd::{IfKind, ServiceDaemon, ServiceInfo};
use orbist_mobile::VERSION;

use super::Door;

pub(crate) const SERVICE: &str = "_orbist._tcp.local.";
pub(crate) const HINT: usize = 16;

pub(crate) struct Announcement {
    daemon: ServiceDaemon,
    name: String,
}

impl Announcement {
    pub(crate) fn new(door: &Door) -> mdns_sd::Result<Self> {
        let hint = door.pin.get(..HINT).unwrap_or(&door.pin);
        let instance = format!("orbist-{hint}");
        let addresses: Vec<_> = door.advertised.iter().map(SocketAddr::ip).collect();
        let info = ServiceInfo::new(
            SERVICE,
            &instance,
            &format!("{instance}.local."),
            addresses.as_slice(),
            door.address.port(),
            &[("v", VERSION), ("id", hint)][..],
        )?;
        let daemon = ServiceDaemon::new()?;
        if addresses.iter().all(IpAddr::is_loopback) {
            daemon.enable_interface(IfKind::LoopbackV4)?;
        }
        let name = info.get_fullname().to_owned();
        daemon.register(info)?;
        Ok(Self { daemon, name })
    }
}

impl Drop for Announcement {
    fn drop(&mut self) {
        orbist_trace::skip!("Cleanup during teardown cannot report an outcome");
        let gone = self
            .daemon
            .unregister(&self.name)
            .and_then(|_| self.daemon.shutdown().map(drop));
        if let Err(error) = gone {
            orbist_trace::err!("phone: cannot stop the nearby announcement: {error}");
        }
    }
}
