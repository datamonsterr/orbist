#![allow(clippy::unwrap_used)]

mod support;

use std::collections::{BTreeMap, BTreeSet};

use orbist_domain::{projects::ProjectId, recovery::EffectOutcome, tasks::TaskId};
use orbist_engine::{
    execution::{self, ExternalService, Hook, Request, Scrubber},
    work::{
        self, Browser, BrowserError, Entry, Health, Integration, IntegrationError, Kind, Load,
        LoadProbe, LocalShell, Page, Platform, Reachable, Skill, Source,
    },
};
use orbist_fleet::Coordinator;
use orbist_policy::{Operation, Permission};
use orbist_store::Store;
use secrecy::{ExposeSecret, SecretString};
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

const KEY: &str = "sk-provider-8";

#[derive(Default)]
struct Remote {
    calls: Vec<String>,
    down: bool,
}

impl ExternalService for Remote {
    fn invoke(&mut self, effect: &str, _operation: &str) -> Option<String> {
        self.calls.push(effect.to_owned());
        Some(format!("{effect} with {KEY}"))
    }

    fn reconcile(&mut self, _effect: &str) -> (EffectOutcome, Option<String>) {
        (EffectOutcome::Uncertain, None)
    }
}

impl Reachable for Remote {
    fn reachable(&self) -> bool {
        !self.down
    }
}

fn provider(name: &str, external: bool, actions: &[&str]) -> Integration {
    Integration {
        name: name.to_owned(),
        external,
        actions: actions.iter().map(|action| (*action).to_owned()).collect(),
    }
}

fn call(
    home: &mut Coordinator,
    journal: &mut Store,
    remote: &mut Remote,
    effect: &str,
    action: &str,
) -> Result<String, IntegrationError> {
    let scrubber = Scrubber::new([SecretString::from(KEY.to_owned())]).unwrap();
    let (name, _) = action.split_once('.').unwrap();
    execution::permit(journal, action, Permission::Allow).unwrap();
    let peer = home.identity().clone();
    let operation = Operation {
        actor: "worker".into(),
        project: "global".into(),
        task: "t".into(),
        attempt: "1".into(),
        step: effect.into(),
        pin: peer.node_key.0.clone(),
        selection: name.into(),
        action: action.into(),
        command_revision: 1,
        inputs: BTreeMap::new(),
        data_version: "1".into(),
        scope: effect.into(),
        destination: name.into(),
        policy_revision: execution::policy_revision(journal, action).unwrap(),
        config_revision: 1,
        secrets: BTreeMap::new(),
    };
    let request = Request {
        effect,
        operation: &operation,
        peer: &peer,
        now: 0,
    };
    work::invoke_integration(home, journal, &scrubber, remote, &request)
}

#[test]
fn choose_media_providers() {
    let mut home = home(&scratch("media-home"));
    let mut journal = Store::open(&scratch("media").join("journal.redb")).unwrap();
    let mut remote = Remote::default();
    work::configure_integration(&mut home, &provider("finder", true, &["search"])).unwrap();
    work::configure_integration(&mut home, &provider("painter", true, &["image"])).unwrap();

    for (effect, action, name) in [
        ("q1", "finder.search", "finder"),
        ("i1", "painter.image", "painter"),
    ] {
        let result = call(&mut home, &mut journal, &mut remote, effect, action).unwrap();
        assert!(!result.contains(KEY), "{result}");
        assert_eq!(execution::charges(&journal, name).unwrap(), [effect]);
    }

    work::enable_integration(&mut home, "painter", false).unwrap();
    let refused = call(&mut home, &mut journal, &mut remote, "i2", "painter.image").unwrap_err();
    assert!(matches!(refused, IntegrationError::Disabled));
    assert!(!refused.to_string().contains(KEY));
    assert_eq!(remote.calls, ["q1", "i1"]);
}

#[test]
fn enforce_integration_rules() {
    let mut home = home(&scratch("rules-home"));
    let mut journal = Store::open(&scratch("rules").join("journal.redb")).unwrap();
    let mut remote = Remote::default();
    work::configure_integration(&mut home, &provider("forge", true, &["open", "merge"])).unwrap();
    work::configure_integration(&mut home, &provider("notes", false, &["append"])).unwrap();
    assert_eq!(
        work::integration_actions(&home).unwrap(),
        ["forge.merge", "forge.open", "notes.append"]
    );
    assert_eq!(
        work::integration_health(&home, "forge", &remote).unwrap(),
        Health::Ready
    );
    call(
        &mut home,
        &mut journal,
        &mut remote,
        "cached",
        "forge.merge",
    )
    .unwrap();

    work::enable_action(&mut home, "forge", "merge", false).unwrap();
    assert_eq!(
        work::integration_actions(&home).unwrap(),
        ["forge.open", "notes.append"]
    );
    for effect in ["cached", "fresh"] {
        assert!(matches!(
            call(&mut home, &mut journal, &mut remote, effect, "forge.merge"),
            Err(IntegrationError::Disabled)
        ));
    }
    remote.down = true;
    assert_eq!(
        work::integration_health(&home, "forge", &remote).unwrap(),
        Health::Unreachable
    );
    assert!(matches!(
        call(&mut home, &mut journal, &mut remote, "down", "forge.open"),
        Err(IntegrationError::Unreachable)
    ));
    work::enable_integration(&mut home, "forge", false).unwrap();
    assert_eq!(
        work::integration_health(&home, "forge", &remote).unwrap(),
        Health::Disabled
    );
    assert_eq!(work::integration_actions(&home).unwrap(), ["notes.append"]);
    assert_eq!(remote.calls, ["cached"]);
}

#[derive(Default)]
struct Pages {
    signed_in: Vec<String>,
    forgotten: Vec<String>,
}

impl Browser for Pages {
    fn load(&mut self, _task: &TaskId, site: &str) -> Page {
        Page {
            frame: format!("loaded {site}"),
            needs_sign_in: site.starts_with("private"),
        }
    }

    fn sign_in(&mut self, task: &TaskId, site: &str, password: &SecretString) -> String {
        self.signed_in.push(format!("{} {site}", task.0));
        format!("typed {} into {site}", password.expose_secret())
    }

    fn forget(&mut self, task: &TaskId, site: &str) {
        self.forgotten.push(format!("{} {site}", task.0));
    }
}

#[test]
fn revoke_browser_sign_in() {
    let path = scratch("browser");
    let password = SecretString::from("hunter2-password".to_owned());
    let task = TaskId("a".into());
    let mut pages = Pages::default();
    {
        let mut home = home(&path);
        assert!(matches!(
            work::browse(&mut home, &mut pages, &task, "private mail"),
            Err(BrowserError::SignIn)
        ));
        work::grant_site(&mut home, &task, "private mail").unwrap();
        work::grant_site(&mut home, &task, "private wiki").unwrap();
        work::browse(&mut home, &mut pages, &task, "private wiki").unwrap();
        work::complete_sign_in(&mut home, &mut pages, &task, "private wiki", &password).unwrap();
        work::browse(&mut home, &mut pages, &task, "private mail").unwrap();
        work::revoke_site(&mut home, &mut pages, &task, "private mail").unwrap();
    }

    let mut home = home(&path);
    assert!(matches!(
        work::complete_sign_in(&mut home, &mut pages, &task, "private mail", &password),
        Err(BrowserError::SignIn)
    ));
    assert!(matches!(
        work::browse(&mut home, &mut pages, &task, "private mail"),
        Err(BrowserError::SignIn)
    ));
    assert_eq!(pages.signed_in, ["a private wiki"]);
    assert_eq!(pages.forgotten, ["a private mail"]);
    let state = work::browser_state(&home, &task).unwrap();
    assert_eq!(state.cookies.iter().collect::<Vec<_>>(), ["private wiki"]);
    let shown = format!("{state:?}");
    assert!(!shown.contains("hunter2"), "{shown}");
    assert!(!shown.contains("private mail"), "{shown}");
}
