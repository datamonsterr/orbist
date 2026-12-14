#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Implementation,
    Review,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Plan,
    Build,
    Verify,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Active,
    Preview,
    Upstream,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Route<'a> {
    pub model: &'a str,
    pub account: &'a str,
}

#[derive(Debug, Clone)]
pub struct Rule<'a> {
    pub kind: Kind,
    pub level: Option<Level>,
    pub stage: Option<Stage>,
    pub pool: Vec<Route<'a>>,
}

#[derive(Debug, Clone)]
pub struct Table<'a> {
    pub rules: Vec<Rule<'a>>,
    pub decision: Route<'a>,
}

#[derive(Debug, Clone, Copy)]
pub struct Job<'a> {
    pub kind: Kind,
    pub level: Level,
    pub stage: Stage,
    pub author: Option<&'a str>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rotation {
    turns: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outcome<'a> {
    pub executes: Route<'a>,
    pub comparison: Option<Route<'a>>,
}

#[must_use]
pub fn preview<'a>(table: &Table<'a>, rotation: &Rotation, job: &Job<'_>) -> Option<Route<'a>> {
    let rule = table.rules.iter().find(|rule| {
        rule.kind == job.kind
            && rule.level.is_none_or(|level| level == job.level)
            && rule.stage.is_none_or(|stage| stage == job.stage)
    })?;
    let independent =
        |route: &&Route<'_>| job.kind != Kind::Review || job.author != Some(route.model);
    let pool: Vec<_> = rule.pool.iter().filter(independent).collect();
    let turn = rotation.turns.checked_rem(pool.len())?;
    pool.get(turn).map(|route| **route)
}

#[must_use]
pub fn execute<'a>(
    table: &Table<'a>,
    rotation: &mut Rotation,
    job: &Job<'_>,
    mode: Mode,
    upstream: Route<'a>,
) -> Option<Outcome<'a>> {
    let outcome = match mode {
        Mode::Upstream => Outcome {
            executes: upstream,
            comparison: None,
        },
        Mode::Preview => Outcome {
            executes: upstream,
            comparison: preview(table, rotation, job),
        },
        Mode::Active => {
            let executes = preview(table, rotation, job)?;
            rotation.turns += 1;
            Outcome {
                executes,
                comparison: None,
            }
        }
    };
    Some(outcome)
}
