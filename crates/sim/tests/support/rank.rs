use orbist_routing::*;

pub fn worker() -> Worker<'static> {
    let slots = Slots {
        active: 0,
        capacity: 2,
        interactive_reserve: 0,
    };
    Worker {
        permissions: &["build"],
        config: Some("app"),
        trusted: true,
        connection: Connection::Remote {
            online: true,
            tailscale_connected: true,
        },
        agent_slots: slots,
        build_slots: slots,
        admission: Admission::UNRESTRICTED,
        quality: 0,
    }
}

pub fn task() -> Task<'static> {
    Task {
        required_permissions: &["build"],
        config: "app",
        pinned_machine: None,
        kind: WorkKind::Build,
        priority: Priority::Interactive,
        demand: Resources {
            ram_mib: 1024,
            ..Resources::default()
        },
    }
}
