#[path = "support/home.rs"]
mod home;
#[path = "support/identity.rs"]
mod identity;
use orbist_cloud::{Issuer, Ledger, Profile, Reason, Resource, SignIn};
use orbist_engine::{
    execution::{Allowance, admit_shared_run, allowance, charges, login, reset_allowance},
    work,
};
use orbist_store::Store;

#[test]
fn separate_signin() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut a = home::home(dir.path(), "a")?;
    let mut b = home::home(dir.path(), "b")?;
    let view = Profile::default()
        .sign_in(
            SignIn::Provider(Issuer::Google),
            &identity::Identity,
            "orbist",
            1,
        )?
        .ok_or(Reason::Denied)?;
    assert_eq!(view.locked.len(), 2);
    let email = "owner@example.invalid";
    for workspace in [&mut a, &mut b] {
        assert!(login(&orbist_engine::desktop::Journal(workspace), email)?.is_none());
        for capability in ["harness", "integration"] {
            assert!(!work::allows(workspace, email, capability)?);
        }
    }
    work::grant(&mut a, email, "harness").map_err(|e| anyhow::anyhow!("{e:?}"))?;
    assert!(!work::allows(&a, email, "integration")?);
    work::grant(&mut a, email, "integration").map_err(|e| anyhow::anyhow!("{e:?}"))?;
    for capability in ["harness", "integration"] {
        assert!(work::allows(&a, email, capability)?);
        assert!(!work::allows(&b, email, capability)?);
    }
    assert!(login(&orbist_engine::desktop::Journal(&mut a), email)?.is_none());
    Ok(())
}

#[test]
fn shared_allowance() -> anyhow::Result<()> {
    for order in [["a", "b"], ["b", "a"]] {
        let dir = tempfile::tempdir()?;
        let managed = Ledger::memory()?;
        let path = dir.path().join("provider");
        let mut account = Store::open(&path)?;
        reset_allowance(&mut account, "shared", 1)?;
        let mut peers = Vec::new();
        for name in order {
            let mut peer = home::home(dir.path(), name)?;
            work::grant(&mut peer, name, "shared").map_err(|e| anyhow::anyhow!("{e:?}"))?;
            work::grant(&mut peer, name, "task").map_err(|e| anyhow::anyhow!("{e:?}"))?;
            assert_eq!(allowance(&account, "shared")?, Allowance::Fresh(1));
            peers.push(peer);
        }
        let mut started = Vec::new();
        for (i, peer) in peers.iter().enumerate() {
            assert!(!work::allows(peer, order[1 - i], "task")?);
            if work::allows(peer, order[i], "shared")?
                && admit_shared_run(&mut account, "shared", order[i], "task", 1)?
            {
                started.push(order[i]);
            }
        }
        assert_eq!(started, [order[0]]);
        drop(account);
        let mut account = Store::open(&path)?;
        assert_eq!(allowance(&account, "shared")?, Allowance::Fresh(0));
        reset_allowance(&mut account, "shared", 1)?;
        assert!(!admit_shared_run(
            &mut account,
            "shared",
            order[0],
            "task",
            2
        )?);
        assert!(admit_shared_run(
            &mut account,
            "shared",
            order[1],
            "task",
            2
        )?);
        assert_eq!(charges(&account, "shared")?.len(), 2);
        for resource in Resource::ALL {
            assert_eq!(managed.usage(resource)?.used, 0);
        }
    }
    Ok(())
}
