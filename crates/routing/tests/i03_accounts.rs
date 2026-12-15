#![allow(clippy::unwrap_used)]

use orbist_routing::budget::{Budget, OverBudget};
use orbist_routing::routes::{
    Job, Kind, Level, Mode, Rotation, Route, Rule, Stage, Table, execute, preview,
};

fn route(model: &'static str, account: &'static str) -> Route<'static> {
    Route { model, account }
}

fn rule(
    kind: Kind,
    level: Option<Level>,
    stage: Option<Stage>,
    pool: &[Route<'static>],
) -> Rule<'static> {
    Rule {
        kind,
        level,
        stage,
        pool: pool.to_vec(),
    }
}

fn table() -> Table<'static> {
    Table {
        rules: vec![
            rule(
                Kind::Implementation,
                Some(Level::High),
                None,
                &[route("large", "team"), route("large", "personal")],
            ),
            rule(
                Kind::Implementation,
                None,
                Some(Stage::Plan),
                &[route("large", "team")],
            ),
            rule(Kind::Implementation, None, None, &[route("medium", "team")]),
            rule(
                Kind::Review,
                None,
                None,
                &[route("medium", "team"), route("other", "team")],
            ),
        ],
        decision: route("small", "team"),
    }
}

fn job(kind: Kind, level: Level, stage: Stage) -> Job<'static> {
    Job {
        kind,
        level,
        stage,
        author: None,
    }
}

#[test]
fn compare_task_routes() {
    let table = table();
    let cases = [
        (Kind::Implementation, Level::High, Stage::Build, "large"),
        (Kind::Implementation, Level::Low, Stage::Plan, "large"),
        (Kind::Implementation, Level::Low, Stage::Build, "medium"),
        (Kind::Review, Level::High, Stage::Verify, "medium"),
    ];
    for (kind, level, stage, model) in cases {
        let chosen = preview(&table, &Rotation::default(), &job(kind, level, stage));
        assert_eq!(chosen.unwrap().model, model, "{kind:?} {level:?} {stage:?}");
    }
    let independent = Job {
        author: Some("medium"),
        ..job(Kind::Review, Level::Low, Stage::Verify)
    };
    let chosen = preview(&table, &Rotation::default(), &independent).unwrap();
    assert_eq!(chosen.model, "other");
    let only_author = Job {
        author: Some("medium"),
        ..job(Kind::Implementation, Level::Low, Stage::Build)
    };
    assert_eq!(
        preview(&table, &Rotation::default(), &only_author),
        Some(route("medium", "team"))
    );
    assert_eq!(table.decision, route("small", "team"));
}

#[test]
fn compare_routing_modes() {
    let table = table();
    let job = job(Kind::Implementation, Level::Low, Stage::Build);
    let upstream = route("recorded", "upstream");
    let local = route("medium", "team");
    let run = |mode| execute(&table, &mut Rotation::default(), &job, mode, upstream).unwrap();

    let active = run(Mode::Active);
    assert_eq!((active.executes, active.comparison), (local, None));
    let preview = run(Mode::Preview);
    assert_eq!(preview.executes, upstream);
    assert_eq!(preview.comparison, Some(local));
    let kept = run(Mode::Upstream);
    assert_eq!((kept.executes, kept.comparison), (upstream, None));
}

#[test]
fn preview_without_mutation() {
    let table = table();
    let job = job(Kind::Implementation, Level::High, Stage::Build);
    let mut baseline = Rotation::default();
    let mut previewed = Rotation::default();

    let first = preview(&table, &previewed, &job);
    assert_eq!(preview(&table, &previewed, &job), first);
    assert_eq!(previewed, baseline);

    let upstream = route("recorded", "upstream");
    for account in ["team", "personal", "team"] {
        let expected = execute(&table, &mut baseline, &job, Mode::Active, upstream).unwrap();
        let actual = execute(&table, &mut previewed, &job, Mode::Active, upstream).unwrap();
        assert_eq!(expected.executes.account, account);
        assert_eq!(actual, expected);
    }
}

#[test]
fn allowance_boundaries() {
    let budget = Budget {
        limit: 100,
        spent: 90,
        reset: Some(7),
    };
    assert_eq!(budget.admit(9), Ok(()));
    assert_eq!(budget.admit(10), Ok(()));
    let over = |estimate, spent| {
        Err(OverBudget {
            estimate,
            spent,
            limit: 100,
            reset: Some(7),
        })
    };
    assert_eq!(budget.admit(11), over(11, 90));
    assert_eq!(budget.admit(u64::MAX), over(u64::MAX, 90));
    let spent = Budget {
        spent: 100,
        ..budget
    };
    assert_eq!(spent.admit(1), over(1, 100));
    assert_eq!(spent.admit(0), over(0, 100));
}
