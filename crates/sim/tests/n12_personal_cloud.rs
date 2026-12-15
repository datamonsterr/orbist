#[path = "support/rank.rs"]
mod rank;

use orbist_engine::health::*;
use orbist_protocol::NodeKey;
use orbist_routing::{Pressure, rank};
use orbist_store::Store;
use std::cell::Cell;

type Test = Result<(), Box<dyn std::error::Error>>;
fn sample(boot: u64, sequence: u64) -> Sample {
    Sample {
        boot,
        sequence,
        observed: sequence,
        revision: 1,
        session: Some(5),
        pressure: Pressure {
            free_mib: 4096,
            agent_limit: 2,
            build_limit: 2,
            agents: 0,
            builds: 0,
            battery_percent: Some(90),
            min_battery: 20,
            celsius: 45,
            max_celsius: 75,
        },
    }
}

fn device(node: &NodeKey) -> Result<Device<'_>, &'static str> {
    Device::authorized(node, std::slice::from_ref(node)).ok_or("unauthorized")
}

fn placement(laptop: &History, desktop: &History) -> Vec<&'static str> {
    let mut a = rank::worker();
    let mut b = rank::worker();
    a.quality = 1;
    laptop.constrain(&mut a);
    desktop.constrain(&mut b);
    rank(&rank::task(), &[("laptop", a), ("desktop", b)].into()).unwrap_or_default()
}

#[test]
fn stale_history() -> Test {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("home");
    let mut db = Store::open(&path)?;
    let a = NodeKey("a".into());
    let b = NodeKey("b".into());
    let (a, b) = (device(&a)?, device(&b)?);
    let cached = sample(1, 4);
    a.receive(&mut db, cached, 10)?;
    b.receive(&mut db, sample(1, 1), 10)?;
    a.disconnect(&mut db)?;
    drop(db);
    let mut db = Store::open(&path)?;
    assert!(!a.receive(&mut db, cached, 12)?);
    let old = a.history(&db, 12)?;
    assert_eq!(old.recommendation(), Some(Reason::Stale));
    assert_eq!(old.last_contact(), Some(10));
    assert_eq!(placement(&old, &b.history(&db, 12)?), ["desktop"]);
    assert!(a.receive(&mut db, sample(2, 1), 13)?);
    assert!(!a.receive(&mut db, sample(1, 99), 14)?);
    let current = a.history(&db, 14)?;
    assert_eq!(
        current
            .samples
            .iter()
            .map(|s| s.received)
            .collect::<Vec<_>>(),
        [10, 13]
    );
    assert!(placement(&current, &b.history(&db, 14)?).contains(&"laptop"));
    assert!(a.history(&db, 1000)?.stale);
    Ok(())
}

#[test]
fn pressure_dispatch() -> Test {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(&dir.path().join("home"))?;
    let laptop = NodeKey("a".into());
    let desktop = NodeKey("b".into());
    let (a, b) = (device(&laptop)?, device(&desktop)?);
    let mut other = sample(1, 1);
    other.pressure.agents = 1;
    b.receive(&mut db, other, 1)?;
    for (seq, battery, temp) in [(1, 12, 50), (2, 90, 92), (3, 90, 50)] {
        let mut reading = sample(1, seq);
        reading.pressure.builds = 1;
        reading.pressure.battery_percent = Some(battery);
        reading.pressure.celsius = temp;
        a.receive(&mut db, reading, seq)?;
        let state = a.history(&db, seq)?;
        let order = placement(&state, &b.history(&db, seq)?);
        if seq < 3 {
            assert_eq!(order, ["desktop"]);
            assert_eq!(state.recommendation(), Some(Reason::Pressure));
            assert_eq!(
                a.maintain(
                    &mut db,
                    command(seq, Action::Update, 0).attempt,
                    seq,
                    || Activity::Idle,
                    || Outcome::Applied
                )?,
                Outcome::Deferred(Reason::Pressure)
            );
        } else {
            assert!(order.contains(&"laptop"));
            assert_eq!(state.recommendation(), Some(Reason::Busy));
        }
    }
    Ok(())
}

fn command(id: u64, action: Action, revision: u64) -> PowerCommand {
    PowerCommand {
        attempt: Attempt {
            id,
            action,
            session: Some(5),
        },
        revision,
        now: id + 1,
    }
}
fn check(hour: u8, queued: bool) -> PowerCheck {
    PowerCheck {
        hour,
        supported: true,
        queued,
        activity: Activity::Idle,
        safe_disconnect: true,
    }
}
const POWER: Power = Power {
    wake: true,
    sleep: true,
    hours: Some((8, 18)),
};

#[test]
fn wake_windows() -> Test {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("home");
    let a = NodeKey("a".into());
    let b = NodeKey("b".into());
    let mut effects = Vec::new();
    for (node, supported) in [(&a, true), (&b, false)] {
        let host = device(node)?;
        assert!(host.set_power(&mut Store::open(&path)?, 0, POWER)?);
        for (id, hour) in [(1, 7), (2, 8), (2, 8), (3, 18), (4, 17)] {
            let mut tick = hour;
            let outcome = host.power_action(
                &mut Store::open(&path)?,
                command(id, Action::Wake, 1),
                || {
                    let snapshot = PowerCheck {
                        supported,
                        ..check(tick, true)
                    };
                    if id == 4 {
                        tick = 18;
                    }
                    snapshot
                },
                || true,
                || {
                    effects.push(id);
                    Outcome::Applied
                },
            )?;
            assert_eq!(
                outcome,
                if !supported {
                    Outcome::Deferred(Reason::Unsupported)
                } else if id == 2 {
                    Outcome::Applied
                } else {
                    Outcome::Deferred(Reason::OutsideHours)
                }
            );
        }
    }
    assert_eq!(effects, [2]);
    Ok(())
}

#[test]
fn sleep_guard() -> Test {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(&dir.path().join("home"))?;
    let node = NodeKey("laptop".into());
    let host = device(&node)?;
    host.set_power(&mut db, 0, POWER)?;
    let mut active = sample(1, 1);
    active.pressure.builds = 1;
    host.receive(&mut db, active, 1)?;
    let mut effects = Vec::new();
    let checkpoint = Cell::new(false);
    for (id, expected) in [
        (1, Outcome::Deferred(Reason::Busy)),
        (2, Outcome::Deferred(Reason::Checkpoint)),
        (3, Outcome::Deferred(Reason::Busy)),
        (4, Outcome::Applied),
    ] {
        if id == 2 {
            host.receive(&mut db, sample(1, 2), 3)?;
        }
        checkpoint.set(false);
        let out = host.power_action(
            &mut db,
            command(id, Action::Sleep, 1),
            || {
                let mut state = check(10, false);
                if id == 3 && checkpoint.get() {
                    state.activity = Activity::Busy;
                }
                state
            },
            || {
                checkpoint.set(true);
                id != 2
            },
            || {
                assert!(checkpoint.get());
                effects.push(id);
                Outcome::Applied
            },
        )?;
        assert_eq!(out, expected);
    }
    assert_eq!(effects, [4]);
    Ok(())
}

#[test]
fn disable_power() -> Test {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("home");
    let mut db = Store::open(&path)?;
    let node = NodeKey("laptop".into());
    let first = device(&node)?;
    let second = device(&node)?;
    first.receive(&mut db, sample(1, 1), 1)?;
    let mut calls = 0;
    let mut deliver = |db: &mut Store, cmd: PowerCommand| {
        first.power_action(
            db,
            cmd,
            || check(10, cmd.attempt.action == Action::Wake),
            || true,
            || {
                calls += 1;
                Outcome::Applied
            },
        )
    };
    for (id, action) in [(1, Action::Wake), (2, Action::Sleep)] {
        assert_eq!(
            deliver(&mut db, command(id, action, 0))?,
            Outcome::Deferred(Reason::Disabled)
        );
    }
    first.set_power(&mut db, 0, POWER)?;
    first.disconnect(&mut db)?;
    let pending = [command(3, Action::Wake, 1), command(4, Action::Sleep, 1)];
    assert!(second.set_power(&mut db, 1, Power::default())?);
    assert!(!first.set_power(&mut db, 1, POWER)?);
    drop(db);
    let mut db = Store::open(&path)?;
    first.receive(&mut db, sample(1, 2), 4)?;
    for cmd in pending {
        assert_eq!(deliver(&mut db, cmd)?, Outcome::Deferred(Reason::Conflict));
    }
    assert_eq!(calls, 0);
    assert_eq!(second.history(&db, 6)?.outcomes.len(), 4);
    Ok(())
}
