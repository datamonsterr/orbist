mod support;

use orbist_cloud::*;
use orbist_engine::{execution::Scrubber, personal_cloud::Sync};
use orbist_protocol::{AttemptState, NodeKey, PairingOffer, Role};
use orbist_sim::attempt;
use serde_json::json;

type Test = Result<(), Box<dyn std::error::Error>>;

#[tokio::test(start_paused = true)]
async fn enroll_without_vpn() -> Test {
    let mut sim = support::fleet(&[("busy", Role::Worker)]).await?;
    let old = attempt("existing", "1");
    sim.assign("busy", &old)?;
    sim.sync("busy").await?;
    sim.add("remote", Role::Worker, "team")?;
    sim.add("copy", Role::Worker, "team")?;
    let pin = NodeKey("node-remote".into());
    let wrong = sim.offer_to("remote", Role::Standby, Some(pin.clone()))?;
    assert!(sim.enroll("remote", &wrong).await.is_err());
    let task = attempt("new", "1");
    assert!(sim.assign("remote", &task).is_err());
    let token = sim
        .offer_to("remote", Role::Worker, Some(pin))?
        .to_token()?;
    let offer: PairingOffer = token.parse()?;
    assert!(sim.enroll("copy", &offer).await.is_err());
    sim.enroll("remote", &offer).await?;
    assert!(sim.enroll("copy", &offer).await.is_err());
    assert_eq!(sim.role("remote"), Some(Role::Worker));
    assert!(sim.capabilities("remote")?.contains("progress-steps"));
    sim.assign("remote", &task)?;
    sim.sync("remote").await?;
    sim.sync("remote").await?;
    assert_eq!(sim.executions("remote"), 1);
    assert_eq!(sim.executions("copy"), 0);
    assert_eq!(sim.state(&old), Some(AttemptState::Running));
    Ok(())
}

fn pending(peer: &PrivateKey) -> Result<(Custody, Sync), Box<dyn std::error::Error>> {
    let mut keys = Custody::new(Id::default(), PrivateKey::generate().public());
    keys.authorize(peer.public())?;
    let mut sync = Sync::new(Destination::default(), Id::default());
    sync.stage(
        &keys,
        Id::default(),
        &[(
            Category::Checkpoints,
            json!({"objective":"private attempt"}),
        )],
        &Scrubber::new([])?,
    )?;
    Ok((keys, sync))
}

struct PlatformStub;
impl Platform for PlatformStub {
    fn ensure(&mut self, _: Destination, _: Binding) -> Result<Id, Reason> {
        Ok(Id::default())
    }
}

#[tokio::test(start_paused = true)]
async fn direct_relay_direct() -> Test {
    let mut sim = support::fleet(&[("remote", Role::Worker)]).await?;
    sim.add("lan", Role::Worker, "team")?;
    let task = attempt("compile", "1");
    assert!(sim.assign("lan", &task).is_err());
    sim.pair("lan").await?;
    sim.assign("lan", &task)?;
    sim.sync("lan").await?;
    let mut relay = Docker::new(Id::new(2)?);
    relay.provision(&Plan::free(), &mut PlatformStub)?;
    let peer = PrivateKey::generate();
    let (keys, sync) = pending(&peer)?;
    let mut routes = Vec::new();
    let dir = tempfile::tempdir()?;
    let mut receiver = HighWater::open(&dir.path().join("peer"))?;
    for direct in [true, false, true] {
        if direct {
            sim.heal("home", "lan");
            sim.sync("lan").await?;
        } else {
            sim.partition("home", "lan");
            assert!(sim.sync("lan").await.is_err());
        }
        sim.sync("remote").await?;
        sync.send_peer(
            &keys,
            peer.public(),
            peer.public(),
            direct,
            Some(&relay),
            |route, bytes| {
                routes.push(route);
                assert!(!bytes.windows(15).any(|w| w == b"private attempt"));
                let data = receiver.accept(keys.pin(), &peer, bytes)?;
                assert!(data.windows(15).any(|w| w == b"private attempt"));
                Ok(())
            },
        )?;
        assert_eq!(sim.state(&task), Some(AttemptState::Running));
    }
    assert_eq!(routes, [None, Some(relay.destination()), None]);
    assert_eq!(sim.executions("lan"), 1);
    sim.complete("lan", &task, "done")?;
    sim.sync("lan").await?;
    assert_eq!(
        sim.state(&task),
        Some(AttemptState::Completed {
            output: "done".into()
        })
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn relay_disabled() -> Test {
    let mut sim = support::fleet(&[("worker", Role::Worker), ("local", Role::Worker)]).await?;
    sim.partition("home", "worker");
    let peer = PrivateKey::generate();
    let (keys, sync) = pending(&peer)?;
    let mut sends = 0;
    let mut send = |observed, direct, relay: Option<&dyn Provider>| {
        sync.send_peer(&keys, peer.public(), observed, direct, relay, |_, bytes| {
            sends += 1;
            keys.pin().open(&peer, 1, bytes)?;
            Ok(())
        })
    };
    assert_eq!(send(peer.public(), false, None), Err(Reason::Offline));
    assert_eq!(
        send(
            PrivateKey::generate().public(),
            false,
            Some(&Local::default())
        ),
        Err(Reason::Denied)
    );
    assert_eq!(sync.status().pending, 1);
    let task = attempt("local", "1");
    sim.assign("local", &task)?;
    sim.sync("local").await?;
    sim.complete("local", &task, "done")?;
    sim.sync("local").await?;
    assert!(matches!(
        sim.state(&task),
        Some(AttemptState::Completed { .. })
    ));
    sim.heal("home", "worker");
    sim.sync("worker").await?;
    send(peer.public(), true, None)?;
    assert_eq!(sends, 1);
    Ok(())
}
