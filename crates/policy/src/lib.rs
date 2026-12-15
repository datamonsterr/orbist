mod operation;

pub use operation::{Grant, Lifetime, Operation, Outdated, Review, decide};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Capability<'a> {
    Tool(&'a str),
    Skill(&'a str),
    Mcp(&'a str),
}

#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    Eq,
    Ord,
    PartialEq,
    PartialOrd,
    serde::Serialize,
    serde::Deserialize,
)]
pub enum Permission {
    Allow,
    #[default]
    Ask,
    Deny,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExecutionTrust {
    Local,
    TrustedRemote,
    UntrustedRemote,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rule<'a> {
    pub capability: Capability<'a>,
    pub permission: Permission,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Policy<'a> {
    pub machine: &'a [Rule<'a>],
    pub project: &'a [Rule<'a>],
    pub agent: &'a [Rule<'a>],
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Ceilings<'a> {
    pub managed: &'a [Rule<'a>],
    pub platform: &'a [Rule<'a>],
    pub harness: &'a [Rule<'a>],
}

impl Ceilings<'_> {
    #[must_use]
    pub fn limit(&self, capability: Capability<'_>) -> Permission {
        [self.managed, self.platform, self.harness]
            .into_iter()
            .flatten()
            .filter(|rule| rule.capability == capability)
            .map(|rule| rule.permission)
            .max()
            .unwrap_or(Permission::Allow)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Preferences {
    pub task: Option<Permission>,
    pub project: Option<Permission>,
    pub device: Option<Permission>,
}

impl Preferences {
    #[must_use]
    pub fn within(&self, limits: impl IntoIterator<Item = Permission>) -> Permission {
        let chosen = self
            .task
            .or(self.project)
            .or(self.device)
            .unwrap_or_default();
        limits.into_iter().fold(chosen, Permission::max)
    }
}

impl Policy<'_> {
    #[must_use]
    pub fn resolve_within(
        &self,
        capability: Capability<'_>,
        trust: ExecutionTrust,
        ceilings: &Ceilings<'_>,
    ) -> Permission {
        self.resolve(capability, trust)
            .max(ceilings.limit(capability))
    }

    #[must_use]
    pub fn resolve(&self, capability: Capability<'_>, trust: ExecutionTrust) -> Permission {
        let trust_limit = match trust {
            ExecutionTrust::Local | ExecutionTrust::TrustedRemote => Permission::Allow,
            ExecutionTrust::UntrustedRemote => Permission::Ask,
        };

        [self.machine, self.project, self.agent]
            .into_iter()
            .map(|rules| {
                rules
                    .iter()
                    .filter(|rule| rule.capability == capability)
                    .map(|rule| rule.permission)
                    .max()
                    .unwrap_or(Permission::Ask)
            })
            .fold(trust_limit, Permission::max)
    }
}

#[cfg(test)]
mod tests {
    use super::{Capability, ExecutionTrust, Permission, Policy, Rule};
    use ExecutionTrust::{Local, TrustedRemote, UntrustedRemote};
    use Permission::{Allow, Ask, Deny};

    #[test]
    fn precedence_matrix() {
        let capability = Capability::Tool("shell");
        let settings = [None, Some(Allow), Some(Ask), Some(Deny)];
        let rules = |permission: Option<Permission>| {
            permission.map(|permission| Rule {
                capability,
                permission,
            })
        };

        for machine in settings {
            for project in settings {
                for agent in settings {
                    let decisions = [machine, project, agent];
                    let [machine_rule, project_rule, agent_rule] = decisions.map(rules);
                    let policy = Policy {
                        machine: machine_rule.as_slice(),
                        project: project_rule.as_slice(),
                        agent: agent_rule.as_slice(),
                    };

                    for trust in [Local, TrustedRemote, UntrustedRemote] {
                        let expected = if decisions.contains(&Some(Deny)) {
                            Deny
                        } else if decisions == [Some(Allow); 3] && trust != UntrustedRemote {
                            Allow
                        } else {
                            Ask
                        };
                        assert_eq!(
                            policy.resolve(capability, trust),
                            expected,
                            "{decisions:?} on {trust:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn matches_kind_and_name_exactly() {
        let rules = [
            Rule {
                capability: Capability::Tool("search"),
                permission: Allow,
            },
            Rule {
                capability: Capability::Skill("search"),
                permission: Ask,
            },
            Rule {
                capability: Capability::Mcp("search"),
                permission: Deny,
            },
        ];
        let policy = Policy {
            machine: &rules,
            project: &rules,
            agent: &rules,
        };

        assert_eq!(policy.resolve(Capability::Tool("search"), Local), Allow);
        assert_eq!(policy.resolve(Capability::Skill("search"), Local), Ask);
        assert_eq!(policy.resolve(Capability::Mcp("search"), Local), Deny);
        assert_eq!(policy.resolve(Capability::Tool("Search"), Local), Ask);
    }

    #[test]
    fn duplicate_rules_cannot_weaken_a_scope() {
        let capability = Capability::Skill("review");
        let rules = [Deny, Allow].map(|permission| Rule {
            capability,
            permission,
        });
        let policy = Policy {
            machine: &rules[1..],
            project: &rules,
            agent: &rules[1..],
        };

        assert_eq!(policy.resolve(capability, Local), Deny);
    }
}
