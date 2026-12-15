use Target::*;
use orbist_system1::*;

struct Script(Vec<Result<Answer, Failure>>);
impl Provider for Script {
    fn ask(&mut self, target: Target, _: &Question, _: u32) -> Attempt {
        Attempt {
            target,
            result: self.0.remove(0),
            usage: Spend::default(),
        }
    }
}
fn run(
    chain: Vec<Target>,
    q: &Question,
    answers: Vec<Result<Answer, Failure>>,
) -> (Option<Answer>, Vec<Target>) {
    let mut calls = vec![];
    let answer = decide(
        &Config {
            chain,
            ..Config::default()
        },
        &mut Script(answers),
        q,
        &mut || 1500,
        &mut |a| calls.push(a.target),
    );
    (answer, calls)
}
fn choice() -> Question {
    Question::Choose {
        subject: "task".into(),
        ids: vec!["a".into(), "b".into()],
    }
}
#[test]
fn follow_order() {
    for (a, b) in [
        (OpenRouterJev, CloudflareClef),
        (CloudflareClef, OpenRouterJev),
    ] {
        let chain = vec![a, b, CheapestSlotted];
        let ok = Answer::Choice("a".into());
        assert_eq!(
            run(chain.clone(), &choice(), vec![Ok(ok.clone())]),
            (Some(ok.clone()), vec![a])
        );
        assert_eq!(
            run(
                chain,
                &choice(),
                vec![Err(Failure::Invalid), Ok(ok.clone())]
            ),
            (Some(ok), vec![a, b])
        );
    }
}
#[test]
fn reject_bad_answers() {
    let chain = vec![CloudflareClef, CheapestSlotted];
    let bad = serde_json::from_str::<Answer>("{").map_err(|_| Failure::Invalid);
    assert_eq!(
        run(
            chain.clone(),
            &choice(),
            vec![bad, Ok(Answer::Choice("c".into()))]
        ),
        (None, chain.clone())
    );
    assert_eq!(
        run(
            chain.clone(),
            &Question::Extract {
                blocks: vec![(0, "a".into())]
            },
            vec![
                Ok(Answer::Spans(std::iter::once(0..2).collect())),
                Ok(Answer::Skills(vec![]))
            ]
        ),
        (None, chain)
    );
}
#[test]
fn choose_cheapest_slot() {
    let slots = ["z", "b", "a"].map(|id| Slot {
        id: id.into(),
        estimated_micros: (id != "z").then_some(2),
    });
    assert_eq!(cheapest(&slots), Some(&slots[2]));
    assert!(cheapest(&slots[..1]).is_none());
}
#[test]
fn resolve_ambiguous_tier() {
    let options = [
        ("a", "code", Tier::Low),
        ("b", "docs", Tier::High),
        ("c", "docs", Tier::Low),
    ]
    .map(|(id, f, tier)| Candidate {
        id: id.into(),
        family: Some(f.into()),
        tier,
    });
    assert_eq!(
        shortlist(&options, Some(Tier::Low), Some("docs")),
        vec![&options[2]]
    );
    assert_eq!(
        shortlist(&options[..1], Some(Tier::High), Some("docs")),
        vec![&options[0]]
    );
    let tied = shortlist(&options, Some(Tier::Premium), Some("docs"));
    assert_eq!(tied, vec![&options[1], &options[2]]);
    let q = Question::Choose {
        subject: "task".into(),
        ids: tied.iter().map(|x| x.id.clone()).collect(),
    };
    assert_eq!(
        run(
            vec![CheapestSlotted],
            &q,
            vec![Ok(Answer::Choice("a".into()))]
        )
        .0,
        None
    );
}
fn bank() -> Bank {
    Bank {
        version: 1,
        skills: ["b", "a", "c"]
            .map(|id| Skill {
                id: id.into(),
                category: if id == "c" { "c" } else { "rust" }.into(),
                description: format!("use {id}"),
                keywords: vec![id.into()],
            })
            .into(),
    }
}
#[test]
fn hide_irrelevant_skills() {
    let b = bank();
    assert_eq!(select(&b, "RuSt! crate", None, 5), vec![&b.skills[1]]);
    assert_eq!(
        select(&b, "rust b b", None, 100),
        vec![&b.skills[0], &b.skills[1]]
    );
    assert_eq!(
        select(&b, "rust", Some(&["b".into(), "c".into()]), 100),
        vec![&b.skills[0]]
    );
}
#[test]
fn skip_empty_bank() {
    let mut b = bank();
    assert_eq!(select(&b, "rusty", None, 100), Vec::<&Skill>::new());
    b.skills.clear();
    assert_eq!(select(&b, "rust", None, 100), Vec::<&Skill>::new());
    assert_eq!(
        run(
            vec![CheapestSlotted],
            &Question::Skills {
                subject: "rust".into(),
                ids: vec![]
            },
            vec![]
        ),
        (None, vec![])
    );
}
#[test]
fn validate_bank() {
    let mut b = bank();
    for id in ["a", "../a"] {
        b.skills[0].id = id.into();
        assert_eq!(select(&b, "rust", None, 100), Vec::<&Skill>::new());
    }
    b.skills[0].id = "x".into();
    b.skills[0].description = "x".repeat(4097);
    assert_eq!(select(&b, "rust", None, 100), Vec::<&Skill>::new());
}
#[test]
fn preserve_diagnostics() {
    let o = Output {
        stdout: format!(
            "head\n{}error: ü\nfoo.rs:12\nend\n",
            "\x1b[32mprogress\x1b[0m\nprogress\n".repeat(50)
        )
        .into_bytes(),
        stderr: b"warning: failed\nstack backtrace:\n  1: foo\nend\n".to_vec(),
        exit: Some(1),
    };
    let c = compress(&o, 10, None);
    assert!(c.stdout.len() < o.stdout.len());
    assert!(String::from_utf8_lossy(&c.stdout).contains("error: ü\nfoo.rs:12"));
    assert_eq!(c.stderr, o.stderr);
    assert_eq!(c.exit, Some(1));
}
#[test]
fn constrain_extraction() {
    let o = Output {
        stdout: b"a\nb\nc\nd\nerror!\nf\ng\n".to_vec(),
        stderr: vec![],
        exit: None,
    };
    let base = compress(&o, 1, None);
    assert_eq!(compress(&o, 1, Some(&[0..3, 2..4])), base);
    let selected = compress(&o, 1, Some(&[1..2, 5..6]));
    assert!(selected.stdout.contains(&b'b') && selected.stdout.contains(&b'!'));
    assert!(!base.stdout.contains(&b'b'));
}
#[test]
fn retain_called_tools() {
    let t = ["z", "y", "x", "a"].map(|name| Tool {
        name: name.into(),
        schema_bytes: 5,
        relevance: 1,
    });
    let mut p = PrunePolicy {
        required: vec!["y".into()],
        called: vec!["z".into()],
        max_bytes: 1,
    };
    assert_eq!(prune(&t, &p), vec![0, 1]);
    p.max_bytes = 15;
    assert_eq!(prune(&t, &p), vec![0, 1, 3]);
    p.max_bytes = 20;
    assert_eq!(prune(&t, &p), vec![0, 1, 2, 3]);
}
