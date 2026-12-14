#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use orbist_policy::{
    Capability, Ceilings, ExecutionTrust, Lifetime, Operation, Permission, Policy, Preferences,
    Review, Rule, decide,
};

#[test]
fn forbid_preference_authority() {
    let skip_consent = Preferences {
        task: Some(Permission::Allow),
        project: Some(Permission::Allow),
        device: Some(Permission::Allow),
    };
    let revoked = [Rule {
        capability: Capability::Tool("deploy"),
        permission: Permission::Deny,
    }];
    let policy = Policy::default();
    let ceilings = Ceilings {
        managed: &revoked,
        ..Ceilings::default()
    };
    let effective = skip_consent.within([policy.resolve_within(
        Capability::Tool("deploy"),
        ExecutionTrust::Local,
        &ceilings,
    )]);
    assert_eq!(effective, Permission::Deny);

    let operation = Operation {
        actor: "worker".into(),
        project: "alpha".into(),
        task: "t".into(),
        attempt: "1".into(),
        step: "deploy".into(),
        pin: "node".into(),
        selection: "local".into(),
        action: "deploy".into(),
        command_revision: 1,
        inputs: BTreeMap::new(),
        data_version: "1".into(),
        scope: "deploy".into(),
        destination: "forge".into(),
        policy_revision: 1,
        config_revision: 1,
        secrets: BTreeMap::new(),
    };
    let grant = Review::of(operation.clone())
        .approve(&operation, Lifetime::Always)
        .unwrap();
    assert_eq!(
        decide(effective, Some(&grant), &operation),
        Permission::Deny
    );
}
