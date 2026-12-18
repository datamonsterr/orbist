#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

use orbist_domain::tasks::TaskId;
use orbist_engine::execution::{
    ActionError, Consent, Programs, Request, Scrubber, approve, commit, permit, revise_policy,
    withhold,
};
use orbist_engine::work;
use orbist_fleet::{Coordinator, expire, revoke};
use orbist_policy::{Lifetime, Operation, Permission, Review};
use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};
use orbist_store::Store;

const GH: &str = r#"#!/bin/sh
for argument; do
  case "$argument" in
    --repo=*) repo=${argument#--repo=} ;;
    --title=*) title=${argument#--title=} ;;
  esac
done
case "$2" in
  create)
    echo "$title" >>"$repo/prs"
    echo "https://github.test/pull/1" ;;
  list)
    if [ -f "$repo/offline" ]; then exit 1; fi
    if [ -f "$repo/prs" ]; then
      printf '[{"url":"https://github.test/pull/1","title":"%s"}]\n' "$(head -n1 "$repo/prs")"
    else
      echo '[]'
    fi ;;
esac
"#;

const MCP: &str = r#"#!/bin/sh
log=$1
while read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-11-25","capabilities":{}}}' ;;
    *'"method":"tools/call"'*)
      echo "$line" >>"$log"
      if [ -f "$log.silent" ]; then exit 0; fi
      echo '{"jsonrpc":"2.0","method":"notifications/message","params":{}}'
      echo '{"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":"reported canary-secret"}],"isError":false}}' ;;
  esac
done
"#;

const OPENER: &str = r#"#!/bin/sh
dir="${1#https://sign-in.test}"
echo "$1" >>"$dir/opened"
if [ -d /proc/$$/fd ]; then
  for fd in 0 1 2; do
    target=$(readlink /proc/$$/fd/$fd)
    echo "$target" >>"$dir/stdio"
  done
fi
"#;

fn tools() -> &'static (Programs, PathBuf) {
    static TOOLS: OnceLock<(Programs, PathBuf)> = OnceLock::new();
    TOOLS.get_or_init(|| {
        let directory = support::scratch("adapter-tools");
        for (name, script) in [
            ("git", "#!/bin/sh\nexec git \"$@\"\n"),
            ("gh", GH),
            ("report-server", MCP),
            ("xdg-open", OPENER),
            ("open", OPENER),
        ] {
            let path = directory.join(name);
            fs::write(&path, script).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        (Programs::confined(&directory, &directory), directory)
    })
}

fn git(directory: &Path, arguments: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(["-c", "user.name=test", "-c", "user.email=test@example.test"])
        .args(arguments)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {arguments:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn lines(path: &Path) -> usize {
    fs::read_to_string(path).map_or(0, |text| text.lines().count())
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Adapter {
    Push,
    PullRequest,
    File,
    Mcp,
    SignIn,
    Shell,
}

const ADAPTERS: [Adapter; 6] = [
    Adapter::Push,
    Adapter::PullRequest,
    Adapter::File,
    Adapter::Mcp,
    Adapter::SignIn,
    Adapter::Shell,
];

#[derive(Clone, Copy, Debug)]
enum Spoil {
    Revoked,
    Expired,
    PolicyRevised,
    ScopeChanged,
    Denied,
    Consent(Consent),
    Stranger,
    Foreign,
    Repinned,
}

const SPOILS: [Spoil; 12] = [
    Spoil::Revoked,
    Spoil::Expired,
    Spoil::PolicyRevised,
    Spoil::ScopeChanged,
    Spoil::Denied,
    Spoil::Consent(Consent::Withheld),
    Spoil::Consent(Consent::Denied),
    Spoil::Consent(Consent::Timeout),
    Spoil::Consent(Consent::Unavailable),
    Spoil::Stranger,
    Spoil::Foreign,
    Spoil::Repinned,
];

struct World {
    directory: PathBuf,
    repository: PathBuf,
    remote: PathBuf,
    files: PathBuf,
    commit: String,
    home: Coordinator,
    journal: Store,
    operation: Operation,
    peer: PeerIdentity,
    adapter: Adapter,
}

impl World {
    fn new(name: &str, adapter: Adapter) -> Self {
        tools();
        let directory = support::scratch(&format!("adapter-{name}"));
        let [repository, remote, files] =
            ["repository", "remote.git", "files"].map(|child| directory.join(child));
        for child in [&repository, &remote, &files] {
            fs::create_dir_all(child).unwrap();
        }
        git(&remote, &["init", "--bare", "--quiet"]);
        git(&repository, &["init", "--quiet"]);
        git(
            &repository,
            &["commit", "--quiet", "--allow-empty", "-m", "first"],
        );
        let commit = git(&repository, &["rev-parse", "HEAD"]);
        let home = support::home(&support::scratch(&format!("adapter-{name}-home")));
        let peer = home.identity().clone();
        let journal = Store::open(&directory.join("journal.redb")).unwrap();
        let mut world = Self {
            directory,
            repository,
            remote,
            files,
            commit,
            home,
            journal,
            operation: Operation {
                actor: "worker".to_owned(),
                project: "alpha".to_owned(),
                task: "t".to_owned(),
                attempt: "1".to_owned(),
                step: "act".to_owned(),
                pin: "node-home".to_owned(),
                selection: "local".to_owned(),
                action: String::new(),
                command_revision: 1,
                inputs: BTreeMap::new(),
                data_version: "1".to_owned(),
                scope: "act".to_owned(),
                destination: String::new(),
                policy_revision: 1,
                config_revision: 1,
                secrets: BTreeMap::new(),
            },
            peer,
            adapter,
        };
        world.describe();
        world
    }

    fn describe(&mut self) {
        let text = |path: &Path| path.to_str().unwrap().to_owned();
        let (action, destination, inputs) = match self.adapter {
            Adapter::Push => (
                "git.push",
                text(&self.remote),
                vec![
                    ("directory", text(&self.repository)),
                    ("commit", self.commit.clone()),
                    ("branch", "work".to_owned()),
                ],
            ),
            Adapter::PullRequest => (
                "github.pull-request",
                text(&self.directory),
                vec![
                    ("head", "work".to_owned()),
                    ("base", "main".to_owned()),
                    ("title", "-a title".to_owned()),
                    ("body", "body".to_owned()),
                ],
            ),
            Adapter::File => (
                "file.write",
                text(&self.files),
                vec![
                    ("path", "nested/report.txt".to_owned()),
                    ("contents", "report".to_owned()),
                ],
            ),
            Adapter::Mcp => (
                "mcp.call",
                "report-server".to_owned(),
                vec![
                    ("arguments", r#"{"state":"done"}"#.to_owned()),
                    ("tool", "report".to_owned()),
                    (
                        "command",
                        serde_json::to_string(&[text(&self.directory.join("mcp.log"))]).unwrap(),
                    ),
                ],
            ),
            Adapter::SignIn => (
                "browser.sign-in",
                format!("https://sign-in.test{}", text(&self.directory)),
                Vec::new(),
            ),
            Adapter::Shell => (
                "shell.run",
                "local".to_owned(),
                vec![("command", "echo ran >>shell.log".to_owned())],
            ),
        };
        action.clone_into(&mut self.operation.action);
        self.operation.destination = destination;
        self.operation.inputs = inputs
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect();
    }

    fn effects(&self) -> usize {
        match self.adapter {
            Adapter::Push => git(&self.remote, &["for-each-ref"]).lines().count(),
            Adapter::PullRequest => lines(&self.directory.join("prs")),
            Adapter::File => usize::from(self.files.join("nested/report.txt").exists()),
            Adapter::Mcp => lines(&self.directory.join("mcp.log")),
            Adapter::SignIn => lines(&self.directory.join("opened")),
            Adapter::Shell => lines(&self.directory.join("shell.log")),
        }
    }

    fn grant(&mut self, lifetime: Lifetime) {
        let grant = Review::of(self.operation.clone())
            .approve(&self.operation, lifetime)
            .unwrap();
        approve(&mut self.journal, "effect", &grant).unwrap();
    }

    fn spoil(&mut self, spoil: Spoil) {
        match spoil {
            Spoil::Revoked => revoke(&mut self.journal, "effect").unwrap(),
            Spoil::Expired => expire(&mut self.journal, "effect", 5).unwrap(),
            Spoil::PolicyRevised => {
                revise_policy(&mut self.journal, &self.operation.action).unwrap();
            }
            Spoil::ScopeChanged => "2".clone_into(&mut self.operation.data_version),
            Spoil::Repinned => "node-elsewhere".clone_into(&mut self.operation.pin),
            Spoil::Denied => {
                permit(&mut self.journal, &self.operation.action, Permission::Deny).unwrap();
            }
            Spoil::Consent(outcome) => withhold(&mut self.journal, "effect", outcome).unwrap(),
            Spoil::Stranger => self.peer.node_key = NodeKey("node-stranger".to_owned()),
            Spoil::Foreign => self.peer.tailnet_id = TailnetId("other".to_owned()),
        }
    }

    fn attempt(&mut self) -> Result<String, ActionError> {
        let request = Request {
            effect: "effect",
            operation: &self.operation,
            peer: &self.peer,
            now: 5,
        };
        let scrubber =
            Scrubber::new([secrecy::SecretString::from("canary-secret".to_owned())]).unwrap();
        if self.adapter == Adapter::Shell {
            let task = TaskId("t".to_owned());
            work::allow_commands(&mut self.home, &task, 3).unwrap();
            let mut shell = work::LocalShell {
                directory: &self.directory,
            };
            return work::run_command(
                &mut self.home,
                &mut self.journal,
                &scrubber,
                &mut shell,
                &request,
            )
            .map(|ran| ran.output)
            .map_err(|error| ActionError::Malformed(error.to_string()));
        }
        orbist_engine::execution::act(
            &mut self.journal,
            &self.home,
            &tools().0,
            &scrubber,
            &request,
        )
    }

    fn crash_after_intent(&mut self) {
        let request = Request {
            effect: "effect",
            operation: &self.operation,
            peer: &self.peer,
            now: 4,
        };
        commit(&mut self.journal, &self.home, &request).unwrap();
    }
}

#[test]
fn every_adapter_is_refused_before_execution() {
    for adapter in ADAPTERS {
        for (number, spoil) in SPOILS.into_iter().enumerate() {
            let mut world = World::new(&format!("refused-{adapter:?}-{number}"), adapter);
            world.grant(Lifetime::Once);
            world.spoil(spoil);
            assert!(world.attempt().is_err(), "{adapter:?} {spoil:?}");
            assert_eq!(world.effects(), 0, "{adapter:?} {spoil:?}");
        }
    }
}

#[test]
fn every_adapter_runs_once_under_a_live_grant() {
    for adapter in ADAPTERS {
        let mut world = World::new(&format!("live-{adapter:?}"), adapter);
        assert!(world.attempt().is_err(), "{adapter:?} ran unapproved");
        assert_eq!(world.effects(), 0, "{adapter:?}");
        world.grant(Lifetime::Once);
        world.attempt().unwrap();
        assert!(world.attempt().is_err(), "{adapter:?} respent");
        assert_eq!(world.effects(), 1, "{adapter:?}");
    }
}

#[test]
fn a_replay_under_a_standing_grant_returns_the_recorded_result() {
    for adapter in ADAPTERS {
        let mut world = World::new(&format!("replay-{adapter:?}"), adapter);
        world.grant(Lifetime::Always);
        let first = world.attempt().unwrap();
        assert_eq!(world.attempt().unwrap(), first, "{adapter:?}");
        assert_eq!(world.effects(), 1, "{adapter:?}");
    }
}

#[test]
fn an_interrupted_effect_cannot_be_redirected() {
    let mut world = World::new("redirected", Adapter::File);
    world.grant(Lifetime::Always);
    world.crash_after_intent();
    world
        .operation
        .inputs
        .insert("path".to_owned(), "elsewhere.txt".to_owned());
    assert!(world.attempt().is_err());
    assert!(!world.files.join("elsewhere.txt").exists());
}

#[test]
fn a_changed_input_needs_a_new_decision() {
    for adapter in ADAPTERS {
        let mut world = World::new(&format!("changed-{adapter:?}"), adapter);
        world.grant(Lifetime::Always);
        world
            .operation
            .inputs
            .insert("extra".to_owned(), "other".to_owned());
        assert!(world.attempt().is_err(), "{adapter:?}");
        assert_eq!(world.effects(), 0, "{adapter:?}");
    }
}

#[test]
fn an_interrupted_effect_that_never_applied_runs_once() {
    for adapter in [Adapter::Push, Adapter::PullRequest, Adapter::File] {
        let mut world = World::new(&format!("unapplied-{adapter:?}"), adapter);
        world.grant(Lifetime::Once);
        world.crash_after_intent();
        world.attempt().unwrap();
        assert_eq!(world.effects(), 1, "{adapter:?}");
    }
}

#[test]
fn an_interrupted_effect_that_applied_is_not_repeated() {
    let mut push = World::new("applied-push", Adapter::Push);
    let mut pull = World::new("applied-pull", Adapter::PullRequest);
    let mut file = World::new("applied-file", Adapter::File);
    for world in [&mut push, &mut pull, &mut file] {
        world.grant(Lifetime::Once);
        world.crash_after_intent();
    }
    git(
        &push.repository,
        &[
            "push",
            "--quiet",
            push.remote.to_str().unwrap(),
            "HEAD:refs/heads/work",
        ],
    );
    fs::write(pull.directory.join("prs"), "-a title\n").unwrap();
    fs::create_dir_all(file.files.join("nested")).unwrap();
    fs::write(file.files.join("nested/report.txt"), "report").unwrap();
    assert_eq!(push.attempt().unwrap(), push.commit);
    assert_eq!(pull.attempt().unwrap(), "https://github.test/pull/1");
    file.attempt().unwrap();
    for world in [push, pull, file] {
        assert_eq!(world.effects(), 1, "{:?}", world.adapter);
    }
}

#[test]
fn an_unverifiable_outcome_is_held_and_not_repeated() {
    for adapter in [Adapter::Mcp, Adapter::SignIn, Adapter::PullRequest] {
        let mut world = World::new(&format!("uncertain-{adapter:?}"), adapter);
        world.grant(Lifetime::Always);
        world.crash_after_intent();
        fs::write(world.directory.join("offline"), "").unwrap();
        assert!(world.attempt().is_err(), "{adapter:?}");
        assert!(world.attempt().is_err(), "{adapter:?}");
        assert_eq!(world.effects(), 0, "{adapter:?}");
    }
    let mut silent = World::new("uncertain-silent", Adapter::Mcp);
    silent.grant(Lifetime::Always);
    fs::write(silent.directory.join("mcp.log.silent"), "").unwrap();
    assert!(silent.attempt().is_err());
    assert!(silent.attempt().is_err());
    assert_eq!(silent.effects(), 1);
}

#[test]
fn recorded_results_hold_no_secrets() {
    let mut world = World::new("scrubbed", Adapter::Mcp);
    world.grant(Lifetime::Once);
    let result = world.attempt().unwrap();
    assert!(result.contains("reported"));
    assert!(!result.contains("canary-secret"));
}

#[test]
fn a_hostile_target_is_refused_before_the_grant_is_spent() {
    let cases = [
        (Adapter::File, "path", "../escape.txt"),
        (Adapter::File, "path", "/tmp/escape.txt"),
        (Adapter::File, "path", "link/escape.txt"),
        (Adapter::Push, "commit", "+HEAD"),
        (Adapter::Push, "branch", "work:refs/heads/main"),
        (Adapter::Push, "branch", "-f"),
        (Adapter::PullRequest, "head", "someone:work"),
    ];
    for (number, (adapter, input, value)) in cases.into_iter().enumerate() {
        let mut world = World::new(&format!("hostile-{number}"), adapter);
        symlink(&world.repository, world.files.join("link")).unwrap();
        world
            .operation
            .inputs
            .insert(input.to_owned(), value.to_owned());
        world.grant(Lifetime::Once);
        assert!(
            matches!(world.attempt(), Err(ActionError::Malformed(_))),
            "{value}"
        );
        assert_eq!(world.effects(), 0, "{value}");
        assert!(!world.repository.join("escape.txt").exists(), "{value}");
    }
    for remote in ["ext::sh -c touch", "--receive-pack=touch"] {
        let mut world = World::new(&format!("hostile-remote-{}", remote.len()), Adapter::Push);
        remote.clone_into(&mut world.operation.destination);
        world.grant(Lifetime::Once);
        assert!(matches!(world.attempt(), Err(ActionError::Malformed(_))));
    }
    let mut plain = World::new("hostile-url", Adapter::SignIn);
    "file:///etc/passwd".clone_into(&mut plain.operation.destination);
    plain.grant(Lifetime::Once);
    assert!(matches!(plain.attempt(), Err(ActionError::Malformed(_))));
}

#[test]
fn a_command_tool_with_no_program_is_unavailable() {
    let mut world = World::new("missing-program", Adapter::Mcp);
    "absent-server".clone_into(&mut world.operation.destination);
    world.grant(Lifetime::Once);
    assert!(matches!(world.attempt(), Err(ActionError::Unavailable(_))));
    "report-server".clone_into(&mut world.operation.destination);
    world.grant(Lifetime::Once);
    world.attempt().unwrap();
    assert_eq!(world.effects(), 1);
}

#[test]
#[cfg(target_os = "linux")]
fn sign_in_opener_spawns_with_null_stdio() {
    let mut world = World::new("opener-stdio", Adapter::SignIn);
    world.grant(Lifetime::Once);
    world.attempt().unwrap();
    assert_eq!(world.effects(), 1);
    let stdio = fs::read_to_string(world.directory.join("stdio")).unwrap();
    let fds: Vec<_> = stdio.lines().collect();
    assert_eq!(fds, ["/dev/null", "/dev/null", "/dev/null"]);
}
