use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Need {
    Account(String),
    Capability(String),
}

#[derive(Debug, Clone)]
pub struct Machine<'a> {
    pub id: &'a str,
    pub grants: BTreeSet<String>,
    pub signed_in: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed<'a> {
    pub id: &'a str,
    pub borrowed: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, thiserror::Error)]
pub enum Unplaced {
    #[error("no machine")]
    NoMachine,
    #[error("missing grant")]
    MissingGrant,
    #[error("device bound")]
    DeviceBound,
}

fn borrows(
    task: &str,
    needs: &[Need],
    portable: &BTreeSet<String>,
    machine: &Machine<'_>,
) -> Result<Vec<String>, Unplaced> {
    let mut borrowed = Vec::new();
    for need in needs {
        let granted = match need {
            Need::Capability(capability) => machine.grants.contains(capability),
            Need::Account(account) if machine.signed_in.contains(account) => true,
            Need::Account(account) if portable.contains(account) => {
                borrowed.push(account.clone());
                machine.grants.contains(&format!("{task}:{account}"))
            }
            Need::Account(_) => return Err(Unplaced::DeviceBound),
        };
        if !granted {
            return Err(Unplaced::MissingGrant);
        }
    }
    Ok(borrowed)
}

pub fn place<'a>(
    task: &str,
    needs: &[Need],
    portable: &BTreeSet<String>,
    machines: &BTreeMap<&'a str, Machine<'a>>,
    pinned: Option<&str>,
) -> Result<Placed<'a>, Unplaced> {
    let mut furthest = Unplaced::NoMachine;
    let mut best: Option<Placed<'a>> = None;
    for machine in machines.values() {
        if pinned.is_some_and(|pin| pin != machine.id) {
            continue;
        }
        match borrows(task, needs, portable, machine) {
            Ok(borrowed) => {
                if best
                    .as_ref()
                    .is_none_or(|known| borrowed.len() < known.borrowed.len())
                {
                    best = Some(Placed {
                        id: machine.id,
                        borrowed,
                    });
                }
            }
            Err(reason) => furthest = furthest.max(reason),
        }
    }
    best.ok_or(furthest)
}
