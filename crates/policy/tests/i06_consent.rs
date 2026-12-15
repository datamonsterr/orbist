#![allow(clippy::unwrap_used)]

mod support;

use orbist_policy::{
    Capability, Ceilings, ExecutionTrust, Lifetime, Operation, Permission, Policy, Review, Rule,
    decide,
};
use support::export;

use Permission::{Allow, Ask, Deny};

const SHELL: Capability<'static> = Capability::Tool("shell");

fn rules(permission: Option<Permission>) -> Vec<Rule<'static>> {
    permission
        .into_iter()
        .map(|permission| Rule {
            capability: SHELL,
            permission,
        })
        .collect()
}

#[test]
fn intersect_limits() {
    let user = rules(Some(Allow));
    let policy = Policy {
        machine: &user,
        project: &user,
        agent: &user,
    };
    let settings = [None, Some(Allow), Some(Ask), Some(Deny)];
    for managed in settings {
        for platform in settings {
            for harness in settings {
                let [managed_rules, platform_rules, harness_rules] =
                    [managed, platform, harness].map(rules);
                let ceilings = Ceilings {
                    managed: &managed_rules,
                    platform: &platform_rules,
                    harness: &harness_rules,
                };
                let strictest = [managed, platform, harness]
                    .into_iter()
                    .flatten()
                    .max()
                    .unwrap_or(Allow);
                assert_eq!(
                    policy.resolve_within(SHELL, ExecutionTrust::Local, &ceilings),
                    strictest,
                    "{managed:?} {platform:?} {harness:?}"
                );
                assert_eq!(
                    policy.resolve_within(SHELL, ExecutionTrust::UntrustedRemote, &ceilings),
                    strictest.max(Ask)
                );
            }
        }
    }
}

#[test]
fn bind_exact_operation() {
    let approved = export();
    let grant = Review::of(approved.clone())
        .approve(&approved, Lifetime::Always)
        .unwrap();
    assert_eq!(decide(Ask, Some(&grant), &approved), Allow);
    assert_eq!(decide(Deny, Some(&grant), &approved), Deny);
    assert_eq!(decide(Ask, None, &approved), Ask);
    let edits: [fn(&mut Operation); 16] = [
        |operation| operation.actor.push('x'),
        |operation| operation.project.push('x'),
        |operation| operation.task.push('x'),
        |operation| operation.attempt.push('x'),
        |operation| operation.step.push('x'),
        |operation| operation.pin.push('x'),
        |operation| operation.selection.push('x'),
        |operation| operation.action.push('x'),
        |operation| operation.command_revision += 1,
        |operation| {
            operation.inputs.insert("force".into(), "true".into());
        },
        |operation| operation.data_version.push('x'),
        |operation| operation.scope.push('x'),
        |operation| operation.destination.push('x'),
        |operation| operation.policy_revision += 1,
        |operation| operation.config_revision += 1,
        |operation| {
            operation.secrets.insert("forge-token".into(), 8);
        },
    ];
    for edit in edits {
        let mut changed = approved.clone();
        edit(&mut changed);
        assert_eq!(decide(Ask, Some(&grant), &changed), Ask, "{changed:?}");
    }
}

#[test]
fn reject_mcp_revision() {
    let reviewed = export();
    let dialog = Review::of(reviewed.clone());
    let mut current = reviewed.clone();
    current.command_revision += 1;
    let grant = dialog.approve(&current, Lifetime::Always).ok();
    assert_eq!(grant, None);
    assert_eq!(decide(Ask, grant.as_ref(), &current), Ask);
    assert_eq!(decide(Ask, grant.as_ref(), &reviewed), Ask);
}
