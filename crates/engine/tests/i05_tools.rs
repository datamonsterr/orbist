#![allow(clippy::unwrap_used)]

mod support;

use std::collections::BTreeSet;

use orbist_domain::{projects::ProjectId, tasks::TaskId};
use orbist_engine::{
    execution::{Hook, Scrubber},
    work::{self, Entry, Kind, Load, LoadProbe, LocalShell, Platform, Skill, Source},
};
use secrecy::SecretString;
use support::{home, scratch};

#[test]
fn run_task_tools() {
    let mut home = home(&scratch("tools-home"));
    let folder = scratch("tools");
    let scrubber = Scrubber::new([SecretString::from("unused-secret".to_owned())]).unwrap();
    let (first, second) = (TaskId("a".into()), TaskId("b".into()));
    let mut shell = LocalShell { directory: &folder };
    for task in [&first, &second] {
        work::allow_commands(&mut home, task, 2).unwrap();
    }

    for (task, command) in [(&first, "echo one> made"), (&second, "echo two")] {
        assert!(
            work::run_command(&mut home, &scrubber, &mut shell, task, command)
                .unwrap()
                .succeeded
        );
    }
    for _ in 0..2 {
        let ran = work::run_command(&mut home, &scrubber, &mut shell, &first, "exit 3").unwrap();
        assert!(!ran.succeeded);
    }
    assert!(work::run_command(&mut home, &scrubber, &mut shell, &first, "exit 3").is_err());

    assert!(folder.join("made").exists());
    let outputs = |task| work::command_record(&home, task).unwrap().outputs;
    assert_eq!(outputs(&first).len(), 3);
    assert_eq!(outputs(&second).len(), 1);
    assert!(outputs(&second)[0].contains("two"));
}

struct Probe;

impl LoadProbe for Probe {
    fn sample(&mut self) -> Load {
        Load {
            cpu_percent: 90,
            ram_mib: 2048,
        }
    }
}

#[derive(Default)]
struct Gatekeeper {
    veto: bool,
    after: u32,
}

impl Hook for Gatekeeper {
    fn before(&mut self, _operation: &str) -> Result<(), String> {
        if self.veto {
            Err("busy sk-canary-7".into())
        } else {
            Ok(())
        }
    }

    fn after(&mut self, _operation: &str, _result: &str) -> Result<(), String> {
        self.after += 1;
        Err("notify sk-canary-7".into())
    }
}

#[test]
fn report_heavy_tasks() {
    let folder = scratch("heavy");
    let scrubber = Scrubber::new([SecretString::from("sk-canary-7".to_owned())]).unwrap();
    let mut shell = LocalShell { directory: &folder };
    let mut hooks = Gatekeeper::default();

    let report = work::run_heavy(&mut hooks, &mut Probe, &scrubber, &mut shell, "echo built");
    assert!(report.ran.as_ref().unwrap().succeeded);
    assert_eq!(report.load.cpu_percent, 90);
    assert_eq!(report.hook_failure.as_deref(), Some("notify [masked]"));
    assert_eq!(hooks.after, 1);

    hooks.veto = true;
    let vetoed = work::run_heavy(&mut hooks, &mut Probe, &scrubber, &mut shell, "echo built");
    assert_eq!(vetoed.ran, None);
    assert_eq!(vetoed.hook_failure.as_deref(), Some("busy [masked]"));
    assert_eq!(hooks.after, 1);

    for platform in [Platform::MacOs, Platform::Linux, Platform::Windows] {
        for authorized in [false, true] {
            let offered = work::service_actions(platform, authorized);
            let expected = platform == Platform::MacOs && authorized;
            assert_eq!(!offered.is_empty(), expected, "{platform:?} {authorized}");
        }
    }
}

fn skill(name: &str, source: Source) -> Skill {
    Skill {
        name: name.to_owned(),
        source,
    }
}

fn plugin(id: &str) -> Source {
    Source::Plugin(id.to_owned())
}

#[test]
fn resolve_personal_skills() {
    let mut home = home(&scratch("skills"));
    let (alpha, beta) = (ProjectId(1), ProjectId(2));
    let offered = [
        skill("review", Source::BuiltIn),
        skill("review", plugin("zeta")),
        skill("review", Source::Personal),
        skill("review", Source::Project),
        skill("plan", Source::BuiltIn),
        skill("plan", plugin("beta")),
        skill("plan", plugin("alpha")),
        skill("ship", Source::BuiltIn),
    ];
    assert_eq!(
        work::resolve_skills(&offered, &BTreeSet::new()),
        [
            skill("plan", plugin("alpha")),
            skill("review", Source::Project),
            skill("ship", Source::BuiltIn),
        ]
    );
    let folder = scratch("skills-project");
    work::save_instructions(&mut home, alpha, &folder, "shared", "mine only").unwrap();
    assert_eq!(
        work::private_instructions(&home, alpha).unwrap().as_deref(),
        Some("mine only")
    );
    assert_eq!(work::private_instructions(&home, beta).unwrap(), None);
}

#[test]
fn bound_personal_resources() {
    let mut offered: Vec<Skill> = (0..257)
        .map(|number| skill(&format!("skill-{number:03}"), Source::Personal))
        .collect();
    offered.push(skill("skill-000", Source::Project));
    offered.push(skill("skill-001", plugin("a")));
    offered.push(skill("skill-256", plugin("b")));
    offered.push(skill("managed", Source::Project));
    offered.push(skill("managed", plugin("c")));
    let disabled = BTreeSet::from(["managed".to_owned()]);
    let resolved = work::resolve_skills(&offered, &disabled);

    let from = |name: &str| {
        resolved
            .iter()
            .find(|known| known.name == name)
            .map(|known| known.source.clone())
    };
    assert_eq!(from("skill-000"), Some(Source::Project));
    assert_eq!(from("skill-001"), Some(Source::Personal));
    assert_eq!(from("skill-256"), Some(plugin("b")));
    assert_eq!(from("managed"), Some(plugin("c")));
    let personal = resolved
        .iter()
        .filter(|known| known.source == Source::Personal)
        .count();
    assert_eq!(personal, 255);
}

#[test]
fn choose_instruction_source() {
    let folder = scratch("instruction-home");
    for file in ["AGENTS.md", ".claude/CLAUDE.md", ".codex/AGENTS.md"] {
        let path = folder.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, file).unwrap();
    }
    for expected in ["AGENTS.md", ".claude/CLAUDE.md", ".codex/AGENTS.md"] {
        assert_eq!(
            work::home_instructions(&folder),
            Some(folder.join(expected))
        );
        std::fs::remove_file(folder.join(expected)).unwrap();
    }
    assert_eq!(work::home_instructions(&folder), None);
}

#[test]
fn recall_knowledge_refs() {
    let mut home = home(&scratch("knowledge"));
    let folder = scratch("knowledge-sources");
    let source = folder.join("notes.md");
    std::fs::write(&source, "notes").unwrap();
    for (collection, id, kind) in [
        ("research", "finding", Kind::Finding),
        ("research", "reference", Kind::Reference),
        ("plans", "direction", Kind::Direction),
    ] {
        let entry = Entry {
            id: id.to_owned(),
            collection: collection.to_owned(),
            kind,
            text: id.to_owned(),
            source: source.clone(),
        };
        work::save_entry(&mut home, &entry).unwrap();
    }
    std::fs::remove_file(&source).unwrap();
    work::enable_collection(&mut home, "plans", false).unwrap();

    let recalled = work::recall_entries(&home).unwrap();
    assert_eq!(recalled.len(), 2);
    for known in &recalled {
        assert!(known.missing);
        assert_eq!(known.entry.source, source);
    }
    work::enable_collection(&mut home, "plans", true).unwrap();
    assert_eq!(work::recall_entries(&home).unwrap().len(), 3);
}
