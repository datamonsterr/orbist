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
    if [ -e "$0.fail" ]; then exit 1; fi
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
    home.add_project(&repo.to_string_lossy(), "Deliver a task")
        .expect("add project");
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

fn local(root: &Path, rigor: usize) -> Served {
    use orbist_desktop::sources::ProjectChange;
    let home = prepare(root);
    home.set_delivery(0, 1);
    home.set_autonomy(0, 2);
    home.change_project(0, &ProjectChange::Rigor(rigor));
    for action in ["check", "review", "merge"] {
        home.change_project(0, &ProjectChange::Grant(action.into(), true));
    }
    home.settle();
    let p = &home.projects()[0];
    assert_eq!(
        (p.delivery, p.autonomy, p.rigor, p.grants.len()),
        (1, 2, rigor, 3)
    );
    home
}

#[test]
fn local_grants_merge_without_prompts_and_hold_deployment_across_restart() {
    let dir = tempfile::tempdir().expect("workspace");
    let home = local(dir.path(), 1);
    assert!(LiveWorkspace::new(Rc::clone(&home)).ask("project/1", "commit change"));
    let waiting = |w: &LiveWorkspace| {
        w.deck("project/1").iter().any(|c| {
            c.lead.contains("Local merge · Deploy")
                && c.lead.contains("Reviewed by · team")
                && c.lead.contains("Release waiting")
        })
    };
    await_state(&home, waiting);
    assert!(dir.path().join("demo/task.txt").is_file());
    drop(home);
    let reopened = open(dir.path());
    await_state(&reopened, waiting);
    assert!(!dir.path().join("bin/git.log").exists());
}

#[test]
fn careful_and_task_override_each_require_manual_merge() {
    for (rigor, text) in [
        (2, "commit change"),
        (1, "commit change, review before merge"),
    ] {
        let dir = tempfile::tempdir().expect("workspace");
        let home = local(dir.path(), rigor);
        assert!(LiveWorkspace::new(Rc::clone(&home)).ask("project/1", text));
        await_state(&home, |w| {
            w.deck("project/1").iter().any(|c| {
                c.lead.contains("Local merge · Merge")
                    && c.lead.contains("Review before merge")
                    && c.lead.contains("Reviewed by · team")
            })
        });
        assert!(!dir.path().join("demo/task.txt").exists());
    }
}

#[test]
fn quick_checks_then_stops_at_missing_merge_grant_and_priced_cap() {
    use orbist_desktop::sources::ProjectChange;
    use orbist_engine::execution::{set_price, spend};
    let dir = tempfile::tempdir().expect("workspace");
    let home = local(dir.path(), 0);
    home.change_project(0, &ProjectChange::Grant("merge".into(), false));
    home.settle();
    assert!(LiveWorkspace::new(Rc::clone(&home)).ask("project/1", "commit change"));
    await_state(&home, |w| {
        w.deck("project/1").iter().any(|c| {
            c.lead.contains("Local merge · Merge")
                && c.lead.contains("Checks passed")
                && !c.lead.contains("Reviewed by")
        })
    });
    home.seed(|engine| {
        let mut j = desktop::Journal(engine);
        set_price(&mut j, "system-claude", 1_000_000).expect("price");
        spend(&mut j, "system-claude", "t1/billed", 10).expect("bill");
    });
    home.change_project(0, &ProjectChange::Cap(10));
    home.settle();
    assert_eq!(home.projects()[0].cap, Some(10));
    assert!(LiveWorkspace::new(Rc::clone(&home)).ask("project/1", "another task"));
    await_state(&home, |w| {
        w.first_mates()
            .iter()
            .flat_map(|m| &m.crew)
            .any(|c| c.note.contains("Project cost limit reached"))
    });
    assert!(!dir.path().join("home/copies/t2").exists());
}

#[test]
fn moved_pr_head_after_verification_blocks_the_merge_call() {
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
    fs::write(dir.path().join("bin/git.head"), "advanced").expect("external push");
    act(&home, "Merge", "Reviewed by · team");
    await_state(&home, |w| {
        w.deck("project/1")
            .iter()
            .any(|c| c.lead.contains("PR head changed"))
    });
    assert!(
        !fs::read_to_string(dir.path().join("bin/gh.log"))
            .expect("recording")
            .contains("--method PUT")
    );
}

#[test]
fn failed_batch_member_stays_held_while_its_sibling_lands() {
    use orbist_desktop::sources::ProjectChange;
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
    home.set_delivery(0, 2);
    home.change_project(0, &ProjectChange::Rigor(0));
    for action in ["pr", "check", "merge", "batch-paused"] {
        home.change_project(0, &ProjectChange::Grant(action.into(), true));
    }
    home.settle();
    fs::write(dir.path().join("bin/gh.fail"), "failed check").expect("check failure");
    assert!(LiveWorkspace::new(Rc::clone(&home)).ask("project/1", "first"));
    await_state(&home, |w| {
        w.deck("project/1")
            .iter()
            .any(|c| c.lead.contains("Batch · Open PR"))
    });
    assert!(!dir.path().join("bin/git.log").exists());
    home.change_project(0, &ProjectChange::Grant("batch-paused".into(), false));
    await_state(&home, |w| {
        w.deck("project/1")
            .iter()
            .any(|c| c.lead.contains("Checks failed"))
    });
    fs::remove_file(dir.path().join("bin/gh.fail")).expect("next check green");
    assert!(LiveWorkspace::new(Rc::clone(&home)).ask("project/1", "second"));
    await_state(&home, |w| {
        let deck = w.deck("project/1");
        deck.iter().any(|c| c.lead.contains("Checks failed"))
            && deck.iter().any(|c| c.lead.contains("Merged · aaaaa"))
    });
    assert_eq!(home.projects()[0].batch.len(), 2);
}

#[test]
fn interrupted_claim_cannot_repeat_an_external_write() {
    use orbist_engine::execution::forge::live;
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
    assert!(LiveWorkspace::new(Rc::clone(&home)).ask("project/1", "change"));
    await_state(&home, |w| {
        w.deck("project/1")
            .iter()
            .any(|c| c.lead.contains("Open PR"))
    });
    assert!(!dir.path().join("bin/git.log").exists());
    home.seed(|engine| {
        let mut release = live::releases(engine).expect("journal").remove(0);
        release.pending = true;
        release.save(engine).expect("intent");
    });
    drop(home);
    let home = open(dir.path());
    home.change_project(
        0,
        &orbist_desktop::sources::ProjectChange::Grant("pr".into(), true),
    );
    await_state(&home, |w| {
        w.deck("project/1")
            .iter()
            .any(|c| c.lead.contains("awaiting reconciliation"))
    });
    assert!(!dir.path().join("bin/git.log").exists());
}
