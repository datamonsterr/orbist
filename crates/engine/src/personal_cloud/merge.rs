use orbist_cloud::Category;
use serde_json::{Map, Value};

pub type Snapshot = Vec<(Category, Value)>;

#[derive(Clone, Debug, PartialEq)]
pub struct Conflict {
    pub category: Category,
    pub field: String,
    pub ours: Option<Value>,
    pub theirs: Option<Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Ours,
    Theirs,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub category: Category,
    pub field: String,
    pub side: Side,
}

pub(super) fn settle(
    snapshot: &mut Snapshot,
    conflicts: &[Conflict],
    picks: &[Choice],
) -> Result<(), orbist_cloud::Reason> {
    let matches = |p: &Choice, c: &Conflict| p.category == c.category && p.field == c.field;
    if picks
        .iter()
        .any(|p| !conflicts.iter().any(|c| matches(p, c)))
    {
        return Err(orbist_cloud::Reason::Conflict);
    }
    for conflict in conflicts {
        let pick = picks
            .iter()
            .find(|p| matches(p, conflict))
            .ok_or(orbist_cloud::Reason::Conflict)?;
        let chosen = match pick.side {
            Side::Ours => &conflict.ours,
            Side::Theirs => &conflict.theirs,
        };
        if conflict.field.is_empty() {
            snapshot.retain(|(category, _)| *category != conflict.category);
            if let Some(value) = chosen {
                snapshot.push((conflict.category, value.clone()));
            }
        } else if let Some((_, Value::Object(map))) = snapshot
            .iter_mut()
            .find(|(category, _)| *category == conflict.category)
        {
            match chosen {
                Some(value) => {
                    map.insert(conflict.field.clone(), value.clone());
                }
                None => {
                    map.remove(&conflict.field);
                }
            }
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
pub struct Merged {
    pub snapshot: Snapshot,
    pub conflicts: Vec<Conflict>,
}

enum Pick<'a> {
    Chosen(Option<&'a Value>),
    Clash,
}

fn pick<'a>(
    base: Option<&'a Value>,
    ours: Option<&'a Value>,
    theirs: Option<&'a Value>,
) -> Pick<'a> {
    if ours == theirs || theirs == base {
        Pick::Chosen(ours)
    } else if ours == base {
        Pick::Chosen(theirs)
    } else {
        Pick::Clash
    }
}

fn find(snapshot: &[(Category, Value)], category: Category) -> Option<&Value> {
    snapshot
        .iter()
        .find(|(c, _)| *c == category)
        .map(|(_, v)| v)
}

fn fields(
    category: Category,
    base: &Map<String, Value>,
    ours: &Map<String, Value>,
    theirs: &Map<String, Value>,
    conflicts: &mut Vec<Conflict>,
) -> Value {
    let mut names: Vec<&String> = ours
        .keys()
        .chain(theirs.keys())
        .chain(base.keys())
        .collect();
    names.sort();
    names.dedup();
    let mut out = Map::new();
    for name in names {
        let chosen = match pick(base.get(name), ours.get(name), theirs.get(name)) {
            Pick::Chosen(value) => value,
            Pick::Clash => {
                conflicts.push(Conflict {
                    category,
                    field: name.clone(),
                    ours: ours.get(name).cloned(),
                    theirs: theirs.get(name).cloned(),
                });
                base.get(name)
            }
        };
        if let Some(value) = chosen {
            out.insert(name.clone(), value.clone());
        }
    }
    Value::Object(out)
}

fn category_value(
    category: Category,
    triple: (Option<&Value>, Option<&Value>, Option<&Value>),
    conflicts: &mut Vec<Conflict>,
) -> Option<Value> {
    let (base, ours, theirs) = triple;
    if let Pick::Chosen(value) = pick(base, ours, theirs) {
        return value.cloned();
    }
    if let (Some(o), Some(t)) = (
        ours.and_then(Value::as_object),
        theirs.and_then(Value::as_object),
    ) {
        let empty = Map::new();
        let b = base.and_then(Value::as_object).unwrap_or(&empty);
        return Some(fields(category, b, o, t, conflicts));
    }
    conflicts.push(Conflict {
        category,
        field: String::new(),
        ours: ours.cloned(),
        theirs: theirs.cloned(),
    });
    base.cloned()
}

#[must_use]
pub fn merge(
    base: &[(Category, Value)],
    ours: &[(Category, Value)],
    theirs: &[(Category, Value)],
) -> Merged {
    let mut order: Vec<Category> = Vec::new();
    for (category, _) in ours.iter().chain(theirs).chain(base) {
        if !order.contains(category) {
            order.push(*category);
        }
    }
    let mut snapshot = Vec::new();
    let mut conflicts = Vec::new();
    for category in order {
        let triple = (
            find(base, category),
            find(ours, category),
            find(theirs, category),
        );
        if let Some(value) = category_value(category, triple, &mut conflicts) {
            snapshot.push((category, value));
        }
    }
    Merged {
        snapshot,
        conflicts,
    }
}
