//! Resolves capability permissions for an agent's execution environment.
//!
//! Capability names are identifiers supplied by the caller. The policy takes
//! no credentials, command arguments, or capability payloads.

/// An exact, case-sensitive capability identifier within its kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Capability<'a> {
    Tool(&'a str),
    Skill(&'a str),
    Mcp(&'a str),
}

/// Decisions are ordered from least to most restrictive.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub enum Permission {
    Allow,
    #[default]
    Ask,
    Deny,
}

/// Trust of the execution location for this project and its worktrees.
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

/// Rules for the executing machine, project, and agent.
#[derive(Clone, Copy, Debug, Default)]
pub struct Policy<'a> {
    pub machine: &'a [Rule<'a>],
    pub project: &'a [Rule<'a>],
    pub agent: &'a [Rule<'a>],
}

impl Policy<'_> {
    /// The strictest matching rule wins within and across scopes.
    /// Each scope without a match contributes `Ask`, as does untrusted remote execution.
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
                    .unwrap_or_default()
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
