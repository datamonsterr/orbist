#![allow(clippy::unwrap_used)]

mod support;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

use orbist_domain::{projects::ProjectId, recovery::EffectOutcome, tasks::TaskId};
use orbist_engine::{
    execution::{self, ExternalService, Hook, Request, Scrubber},
    work::{
        self, ArtifactError, Browser, BrowserError, Entry, Health, Integration, IntegrationError,
        Kind, Load, LoadProbe, LocalShell, Page, Platform, Reachable, Skill, Source,
    },
};
use orbist_fleet::Coordinator;
use orbist_policy::{Operation, Permission};
use orbist_store::Store;
use secrecy::{ExposeSecret, SecretString};
use support::{home, scratch};

fn request_for(
    journal: &mut Store,
    home: &Coordinator,
    effect: &str,
    action: &str,
    task: &str,
    destination: &str,
    command: &str,
) -> Operation {
    execution::permit(journal, action, Permission::Allow).unwrap();
    Operation {
        actor: "worker".into(),
        project: "global".into(),
        task: task.into(),
        attempt: "1".into(),
        step: effect.into(),
        pin: home.identity().node_key.0.clone(),
        selection: "local".into(),
        action: action.into(),
        command_revision: 1,
        inputs: BTreeMap::from([("command".to_owned(), command.to_owned())]),
        data_version: "1".into(),
        scope: effect.into(),
        destination: destination.into(),
        policy_revision: execution::policy_revision(journal, action).unwrap(),
        config_revision: 1,
        secrets: BTreeMap::new(),
    }
}

fn run(
    home: &mut Coordinator,
    journal: &mut Store,
    scrubber: &Scrubber,
    shell: &mut LocalShell<'_>,
    effect: &str,
    task: &str,
    command: &str,
) -> Result<work::Ran, work::ToolError> {
    let operation = request_for(journal, home, effect, "shell.run", task, "local", command);
    let peer = home.identity().clone();
    let request = Request {
        effect,
        operation: &operation,
        peer: &peer,
        now: 0,
    };
    work::run_command(home, journal, scrubber, shell, &request)
}

#[test]
fn run_task_tools() {
    let mut home = home(&scratch("tools-home"));
    let folder = scratch("tools");
    let mut journal = Store::open(&scratch("tools-journal").join("journal.redb")).unwrap();
    let scrubber = Scrubber::new([SecretString::from("unused-secret".to_owned())]).unwrap();
    let (first, second) = (TaskId("a".into()), TaskId("b".into()));
    let mut shell = LocalShell { directory: &folder };
    for task in [&first, &second] {
        work::allow_commands(&mut home, task, 2).unwrap();
    }
    let mut call = |home: &mut Coordinator, effect: &str, task: &str, command: &str| {
        run(
            home,
            &mut journal,
            &scrubber,
            &mut shell,
            effect,
            task,
            command,
        )
    };

    assert!(
        call(&mut home, "one", "a", "echo one>> made")
            .unwrap()
            .succeeded
    );
    assert!(
        call(&mut home, "one", "a", "echo one>> made")
            .unwrap()
            .succeeded
    );
    assert!(call(&mut home, "two", "b", "echo two").unwrap().succeeded);
    for effect in ["x", "y"] {
        assert!(!call(&mut home, effect, "a", "exit 3").unwrap().succeeded);
    }
    assert!(call(&mut home, "z", "a", "exit 3").is_err());

    assert_eq!(
        std::fs::read_to_string(folder.join("made"))
            .unwrap()
            .lines()
            .count(),
        1
    );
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
    let mut home = home(&scratch("heavy-home"));
    let mut journal = Store::open(&scratch("heavy-journal").join("journal.redb")).unwrap();
    let scrubber = Scrubber::new([SecretString::from("sk-canary-7".to_owned())]).unwrap();
    let mut shell = LocalShell { directory: &folder };
    let mut hooks = Gatekeeper::default();
    let peer = home.identity().clone();
    let mut heavy = |home: &mut Coordinator, hooks: &mut Gatekeeper, effect: &str| {
        let operation = request_for(
            &mut journal,
            home,
            effect,
            "shell.run",
            "h",
            "local",
            "echo built>> log",
        );
        let request = Request {
            effect,
            operation: &operation,
            peer: &peer,
            now: 0,
        };
        work::run_heavy(
            home,
            &mut journal,
            hooks,
            &mut Probe,
            &scrubber,
            &mut shell,
            &request,
        )
    };

    assert!(heavy(&mut home, &mut hooks, "no-allowlist").is_err());
    assert!(!folder.join("log").exists());
    work::set_heavy_allowlist(&mut home, &["cargo test".to_owned()]).unwrap();
    assert!(heavy(&mut home, &mut hooks, "outside-allowlist").is_err());
    assert!(!folder.join("log").exists());

    work::set_heavy_allowlist(&mut home, &["echo built>> log".to_owned()]).unwrap();
    assert!(heavy(&mut home, &mut hooks, "ungranted").is_err());
    assert!(!folder.join("log").exists());
    work::allow_commands(&mut home, &TaskId("h".into()), 2).unwrap();
    let report = heavy(&mut home, &mut hooks, "built").unwrap();
    assert!(report.ran.as_ref().unwrap().succeeded);
    assert_eq!(report.load.cpu_percent, 90);
    assert_eq!(report.hook_failure.as_deref(), Some("notify [masked]"));
    assert_eq!(hooks.after, 1);
    let saved = work::last_heavy_status(&home).unwrap().unwrap();
    assert_eq!(saved.load.cpu_percent, 90);
    assert_eq!(saved.hook_failure.as_deref(), Some("notify [masked]"));

    hooks.veto = true;
    let vetoed = heavy(&mut home, &mut hooks, "vetoed").unwrap();
    assert_eq!(vetoed.ran, None);
    assert_eq!(vetoed.hook_failure.as_deref(), Some("busy [masked]"));
    assert_eq!(hooks.after, 1);
}

#[test]
fn service_permission_tracks_only_confirmed_macos_attempts() {
    use orbist_store::{Change, Record, Scope};

    let path = scratch("service-home");
    let mut home = home(&path);
    home.commit_with(
        None,
        &[Change::Put(Record {
            scope: Scope::Engine,
            key: "heavy/service_last".into(),
            updated_at: 0,
            value: "legacy action".into(),
        })],
    )
    .unwrap();
    let action = work::ServiceAction::RestartFsevents;
    for platform in [Platform::Linux, Platform::Windows] {
        assert!(
            work::service_report(&home, platform)
                .unwrap()
                .actions
                .is_empty()
        );
        assert!(
            work::run_service_action(&mut home, platform, action, true, |_| unreachable!())
                .is_err()
        );
    }
    let mac = Platform::MacOs;
    assert!(work::run_service_action(&mut home, mac, action, false, |_| unreachable!()).is_err());
    let initial = work::service_report(&home, mac).unwrap();
    assert_eq!(initial.authorized, None);
    assert_eq!(initial.last_action.as_deref(), Some("legacy action"));
    assert_eq!(
        initial.fseventsd_note,
        "macOS has not confirmed permission yet"
    );
    assert_eq!(initial.actions, [action]);
    for (outcome, expected) in [
        (Err("launchctl: Operation not permitted"), Some(false)),
        (Ok("fseventsd restarted"), Some(true)),
        (Err("service missing"), None),
        (Err("Permission denied"), Some(false)),
    ] {
        let result = work::run_service_action(&mut home, mac, action, true, |_| {
            outcome.map(str::to_owned).map_err(str::to_owned)
        });
        assert_eq!(result.is_ok(), outcome.is_ok());
        drop(home);
        home = support::home(&path);
        let report = work::service_report(&home, mac).unwrap();
        assert_eq!(report.authorized, expected);
        assert_eq!(report.actions, [action]);
        assert_eq!(
            report.last_action,
            Some(outcome.map_or_else(|e| format!("failed: {e}"), str::to_owned))
        );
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
        ..Integration::default()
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
#[allow(clippy::too_many_lines)]
fn configure_invoke_and_withdraw_media_providers() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let folder = scratch("media-live");
    let mut home = home(&folder);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let server_hits = Arc::clone(&hits);
    let server = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0_u8; 4096];
            let mut read = 0;
            loop {
                let count = stream.read(&mut buf[read..]).unwrap();
                assert!(count > 0, "request ended early");
                read += count;
                let text = String::from_utf8_lossy(&buf[..read]).into_owned();
                if let Some(end) = text.find("\r\n\r\n") {
                    let length = text
                        .to_ascii_lowercase()
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:")?.trim().parse().ok())
                        .unwrap_or(0_usize);
                    if read >= end + 4 + length {
                        break;
                    }
                }
            }
            let req = String::from_utf8_lossy(&buf[..read]);
            assert!(req.contains(&format!("Bearer {KEY}")));
            server_hits.fetch_add(1, Ordering::SeqCst);
            let body = format!("{{\"ok\":true,\"echo\":\"{KEY}\"}}");
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(reply.as_bytes()).unwrap();
        }
    });

    let endpoint = format!("http://{address}/v1");
    let search = work::configure_media_provider(
        &mut home,
        &folder,
        orbist_protocol::MediaKind::Search,
        "brave",
        "",
        &endpoint,
        Some(KEY),
    )
    .unwrap();
    assert!(search.enabled && search.has_key);

    let image = work::configure_media_provider(
        &mut home,
        &folder,
        orbist_protocol::MediaKind::Image,
        "openai",
        "gpt-image-1",
        &endpoint,
        Some(KEY),
    )
    .unwrap();
    assert!(image.enabled && image.has_key);

    let search_out = work::invoke_media_provider(
        &mut home,
        &folder,
        orbist_protocol::MediaKind::Search,
        "search-1",
        "rust",
    )
    .unwrap();
    assert!(!search_out.contains(KEY), "{search_out}");
    assert!(search_out.contains("[masked]"), "{search_out}");

    let image_out = work::invoke_media_provider(
        &mut home,
        &folder,
        orbist_protocol::MediaKind::Image,
        "image-1",
        "lighthouse",
    )
    .unwrap();
    assert!(!image_out.contains(KEY), "{image_out}");
    assert!(image_out.contains("[masked]"), "{image_out}");

    server.join().unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 2);

    let spends = orbist_engine::desktop::spends(&home).unwrap();
    assert!(spends.iter().any(|spend| spend.account == "brave"));
    assert!(spends.iter().any(|spend| spend.account == "openai"));

    work::withdraw_media_provider(&mut home, &folder, orbist_protocol::MediaKind::Image).unwrap();
    let refused = work::invoke_media_provider(
        &mut home,
        &folder,
        orbist_protocol::MediaKind::Image,
        "image-2",
        "bridge",
    )
    .unwrap_err();
    assert!(matches!(
        refused,
        work::MediaError::Integration(IntegrationError::Disabled)
    ));
    assert!(!refused.to_string().contains(KEY));
    assert_eq!(hits.load(Ordering::SeqCst), 2);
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

    work::set_integration_policy(&mut home, "forge", "merge", true).unwrap();
    assert!(
        call(
            &mut home,
            &mut journal,
            &mut remote,
            "no-grant",
            "forge.merge"
        )
        .is_err()
    );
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

fn sign_in(
    home: &mut Coordinator,
    journal: &mut Store,
    pages: &mut Pages,
    effect: &str,
    site: &str,
    password: &SecretString,
) -> Result<(), BrowserError> {
    let operation = request_for(journal, home, effect, "browser.sign-in", "a", site, "");
    let peer = home.identity().clone();
    let request = Request {
        effect,
        operation: &operation,
        peer: &peer,
        now: 0,
    };
    work::complete_sign_in(home, journal, pages, &request, password)
}

#[test]
fn revoke_browser_sign_in() {
    let path = scratch("browser");
    let password = SecretString::from("hunter2-password".to_owned());
    let task = TaskId("a".into());
    let mut pages = Pages::default();
    let mut journal = Store::open(&scratch("browser-journal").join("journal.redb")).unwrap();
    {
        let mut home = home(&path);
        assert!(matches!(
            work::browse(&mut home, &mut pages, &task, "private mail"),
            Err(BrowserError::SignIn)
        ));
        work::grant_site(&mut home, &task, "private mail").unwrap();
        work::grant_site(&mut home, &task, "private wiki").unwrap();
        work::browse(&mut home, &mut pages, &task, "private wiki").unwrap();
        sign_in(
            &mut home,
            &mut journal,
            &mut pages,
            "wiki",
            "private wiki",
            &password,
        )
        .unwrap();
        work::browse(&mut home, &mut pages, &task, "private mail").unwrap();
        work::revoke_site(&mut home, &mut pages, &task, "private mail").unwrap();
    }

    let mut home = home(&path);
    assert!(matches!(
        sign_in(
            &mut home,
            &mut journal,
            &mut pages,
            "mail",
            "private mail",
            &password
        ),
        Err(BrowserError::SignIn)
    ));
    assert!(matches!(
        work::browse(&mut home, &mut pages, &task, "private mail"),
        Err(BrowserError::SignIn)
    ));
    execution::permit(&mut journal, "browser.sign-in", Permission::Deny).unwrap();
    work::browse(&mut home, &mut pages, &task, "private wiki").unwrap();
    assert_eq!(pages.signed_in, ["a private wiki"]);
    assert_eq!(pages.forgotten, ["a private mail"]);
    let state = work::browser_state(&home, &task).unwrap();
    assert_eq!(state.cookies.iter().collect::<Vec<_>>(), ["private wiki"]);
    let shown = format!("{state:?}");
    assert!(!shown.contains("hunter2"), "{shown}");
    assert!(!shown.contains("private mail"), "{shown}");
}

#[test]
fn input_queued_before_a_takeover_is_never_typed() {
    let mut home = home(&scratch("takeover"));
    let person = home.identity().clone();
    let task = TaskId("a".to_owned());
    work::queue_input(&mut home, &task, "agent").unwrap();
    work::take_control(&mut home, &task, &person).unwrap();
    work::queue_input(&mut home, &task, "during").unwrap();
    work::return_control(&mut home, &task, &person).unwrap();
    assert_eq!(
        work::deliver_input(&mut home, &task).unwrap(),
        Vec::<String>::new()
    );
    assert!(matches!(
        work::return_control(&mut home, &task, &person),
        Err(BrowserError::Refused(_))
    ));
    work::queue_input(&mut home, &task, "resumed").unwrap();
    assert_eq!(work::deliver_input(&mut home, &task).unwrap(), ["resumed"]);
}

#[test]
fn constrain_file_reads() {
    let folder = scratch("confined");
    let root = folder.join("workspace");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("allowed"), "content").unwrap();
    fs::write(folder.join("outside"), "secret").unwrap();
    assert_eq!(work::read_confined(&root, "allowed").unwrap(), b"content");
    let absolute = folder.join("outside").display().to_string();
    for escape in ["../outside", &absolute] {
        assert!(matches!(
            work::read_confined(&root, escape),
            Err(ArtifactError::Escaped)
        ));
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("../outside", root.join("link")).unwrap();
        assert!(matches!(
            work::read_confined(&root, "link"),
            Err(ArtifactError::Escaped)
        ));
    }
    let mut home = home(&scratch("confined-home"));
    let task = TaskId("a".to_owned());
    let viewer = home.identity().clone();
    work::share_artifact(&mut home, &task, &root, "allowed").unwrap();
    fs::write(root.join("allowed"), "changed").unwrap();
    assert!(matches!(
        work::release_artifact(&home, &viewer, &task),
        Err(ArtifactError::Integrity)
    ));
}

#[test]
fn timeout_is_clamped_replayed_and_counted_once() {
    #[derive(Default)]
    struct Fake(u32);
    impl work::Shell for Fake {
        fn run(&mut self, _: &str, limits: work::CommandLimits) -> work::Ran {
            self.0 += 1;
            assert_eq!(limits.timeout, 2);
            assert_eq!(limits.max_rss, 256);
            work::Ran {
                succeeded: false,
                output: "timed out".into(),
            }
        }
    }
    let mut home = home(&scratch("timeout-home"));
    let mut journal = Store::open(&scratch("timeout-journal").join("journal.redb")).unwrap();
    let task = TaskId("a".into());
    work::allow_limited_commands(
        &mut home,
        &task,
        2,
        work::CommandLimits {
            timeout: 2,
            max_rss: 512,
        },
    )
    .unwrap();
    let mut shell = Fake::default();
    let peer = home.identity().clone();
    let scrubber = Scrubber::new([SecretString::from("unused-secret".to_owned())]).unwrap();
    for id in ["one", "two", "three"] {
        let mut op = request_for(
            &mut journal,
            &home,
            id,
            "shell.run",
            "a",
            "local",
            "compile",
        );
        op.inputs.insert("timeout".into(), "500".into());
        op.inputs.insert("max_rss".into(), "256".into());
        let req = Request {
            effect: id,
            operation: &op,
            peer: &peer,
            now: 0,
        };
        let mut attempt =
            || work::run_command(&mut home, &mut journal, &scrubber, &mut shell, &req);
        if id == "three" {
            assert!(matches!(
                attempt(),
                Err(work::ToolError::Stopped(work::Stop::Repeated))
            ));
        } else {
            let ran = attempt().unwrap();
            assert!(ran.output.contains("clamped") && ran.output.contains("timed out"));
            assert_eq!(attempt().unwrap(), ran);
        }
    }
    assert_eq!(shell.0, 2);
    assert_eq!(work::command_record(&home, &task).unwrap().outputs.len(), 2);
}
