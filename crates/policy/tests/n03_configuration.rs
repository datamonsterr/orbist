use orbist_policy::{Permission, Preferences};

use Permission::{Allow, Ask, Deny};

#[test]
fn constrain_preferences() {
    let settings = [None, Some(Allow), Some(Ask), Some(Deny)];
    let limits = [Allow, Ask, Deny];
    for task in settings {
        for project in settings {
            for device in settings {
                let preferences = Preferences {
                    task,
                    project,
                    device,
                };
                let chosen = task.or(project).or(device).unwrap_or(Ask);
                for managed in limits {
                    for harness in limits {
                        assert_eq!(
                            preferences.within([managed, harness]),
                            chosen.max(managed).max(harness),
                            "{preferences:?} {managed:?} {harness:?}"
                        );
                    }
                }
            }
        }
    }
}
