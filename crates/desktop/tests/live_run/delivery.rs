use super::{Served, SignedIn, agent, open};
use orbist_desktop::{
    live::LiveWorkspace,
    model::Workspace,
    sources::{IntegrationSource, IntelligenceSource, ProjectSource, SignIn},
};
use orbist_engine::{
    desktop,
    execution::{Harness, Method, Scrubber, connect},
};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Command,
    rc::Rc,
    time::{Duration, Instant},
};

fn fake(root: &Path, name: &str, script: &str) {
    let file = root.join("bin").join(name);
    fs::write(&file, format!("#!/bin/sh\nset -eu\n{script}")).expect("stub");
    fs::set_permissions(file, fs::Permissions::from_mode(0o755)).expect("executable");
}

fn prepare(root: &Path) -> Served {
    agent(
        root,
        r#"
read line
case "$CLAUDE_CONFIG_DIR" in
  */team) reply=APPROVE ;;
  *) echo checked > task.txt
     /usr/bin/git add task.txt
     /usr/bin/git -c user.name=agent -c user.email=agent@example.org commit -qm change || exit 1
     reply=committed ;;
esac
printf '{"type":"result","is_error":false,"session_id":"s1","result":"%s"}\n' "$reply"
"#,
    );
    fake(
        root,
        "git",
        r#"
case "$*" in
  *"push "*"https://github.com/test/demo.git "*":refs/heads/orbist/"*)
    /usr/bin/git rev-parse HEAD > "$0.head"
    echo "$*" >> "$0.log" ;;
  *) exit 1 ;;
esac
"#,
    );
    fake(
        root,
        "gh",
        r#"
echo "$*" >> "$0.log"
case "$*" in
  'auth status --hostname github.com') exit 0 ;;
  'api user --jq .login') echo octocat ;;
  'auth token --hostname github.com') echo fake ;;
  'pr create '*) echo https://github.com/test/demo/pull/42 ;;
  'pr view '*)
    head=$(cat "$(dirname "$0")/git.head")
    printf '{"state":"OPEN","headRefOid":"%s","statusCheckRollup":[{"conclusion":"SUCCESS"}]}' "$head" ;;
  'api --method PUT repos/test/demo/pulls/42/merge -f sha='*)
    printf '{"merged":true,"sha":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}' ;;
  *) exit 1 ;;
esac
"#,
    );
    let repo = root.join("demo");
    fs::create_dir(&repo).expect("project");
    for args in [
        vec!["init", "-q"],
        vec![
            "-c",
            "user.name=test",
            "-c",
            "user.email=a@example.org",
            "commit",
            "-qm",
            "base",
            "--allow-empty",
        ],
        vec![
            "remote",
            "add",
            "origin",
            "https://github.com/test/demo.git",
        ],
    ] {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(&repo)
                .status()
                .expect("git")
                .success()
        );
    }
    let home = open(root);
    home.add_project(&repo.to_string_lossy(), "Deliver a task");
    home.settle();
    home.seed(|engine| {
        connect(
            &mut desktop::Journal(engine),
            &mut SignedIn,
            &Scrubber::new(Vec::new()).expect("scrubber"),
            Harness::Claude,
            Method::Subscription,
        )
        .map(drop)
    })
    .expect("review login");
    let workspace = LiveWorkspace::new(Rc::clone(&home));
    workspace
        .choose_login("project/1", "Pinned:system-claude")
        .expect("author");
    home.settle();
    home
}

fn await_state(home: &Served, mut seen: impl FnMut(&LiveWorkspace) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        home.settle();
        let workspace = LiveWorkspace::new(Rc::clone(home));
        if seen(&workspace) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "{:?}",
            workspace.deck("project/1")
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn act(home: &Served, label: &str, evidence: &str) {
    await_state(home, |w| {
        let Some(card) = w.deck("project/1").into_iter().find(|c| {
            c.id.starts_with("delivery/") && c.actions.first().is_some_and(|a| a.label == label)
        }) else {
            return false;
        };
        assert!(card.lead.contains(evidence), "{}", card.lead);
        w.decide(&card, label, false)
            .expect("local delivery action");
        true
    });
}

#[test]
fn detached_pr_review_and_sha_guard_are_live_cards() {
    let dir = tempfile::tempdir().expect("workspace");
    let home = prepare(dir.path());
    home.account_sign_in(SignIn::Forge {
        forge: "github".into(),
        existing: true,
    })
    .expect("choose host");
    await_state(&home, |_| {
        home.forge().connected.as_deref() == Some("octocat")
    });
    assert!(LiveWorkspace::new(Rc::clone(&home)).ask("project/1", "commit change"));
    act(&home, "Open PR", "Revision");
    act(&home, "Check", "pull/42");
    act(&home, "Independent review", "pull/42");
    act(&home, "Merge", "Reviewed by · team");
    await_state(&home, |w| {
        w.deck("project/1")
            .iter()
            .any(|c| c.lead.contains("Merged · aaaaa"))
    });
    let head = fs::read_to_string(dir.path().join("bin/git.head")).expect("head");
    let pushed = fs::read_to_string(dir.path().join("bin/git.log")).expect("published");
    assert!(pushed.contains(&format!("{}:refs/heads/orbist/", head.trim())));
    let calls = fs::read_to_string(dir.path().join("bin/gh.log")).expect("calls");
    assert_eq!(
        calls
            .matches(&format!("merge -f sha={}", head.trim()))
            .count(),
        1
    );
}
