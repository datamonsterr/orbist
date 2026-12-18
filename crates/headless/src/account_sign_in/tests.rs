use std::{
    fs,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

use orbist_engine::{desktop, execution::Programs};
use orbist_fleet::Coordinator;
use orbist_protocol::{AccountSignInState, AccountSignInView, LocalReply, LocalRequest, LocalView};
use tempfile::TempDir;

use super::{device_code, plain, vendor_url};
use crate::service::{
    Service, cloud,
    tests::{call, open_using},
};

const PATIENCE: Duration = Duration::from_secs(20);

struct Bench {
    folder: TempDir,
    data: PathBuf,
    home: Coordinator,
    service: Service,
}

impl Bench {
    fn new(cli: Option<&str>) -> Self {
        let folder = TempDir::new().unwrap();
        let bin = folder.path().join("bin");
        let data = folder.path().join("data");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&data).unwrap();
        if let Some(name) = cli {
            let executable = bin.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            assert!(
                std::process::Command::new("rustc")
                    .arg(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/tests/support/sign_in.rs"
                    ))
                    .arg("-o")
                    .arg(executable)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let programs = Programs::confined(&bin, folder.path());
        let (home, service) = open_using(&data, cloud::Runtime::default(), programs);
        Self {
            folder,
            data,
            home,
            service,
        }
    }

    fn call(&mut self, request: LocalRequest) -> LocalReply {
        call(&mut self.home, &mut self.service, request)
    }

    fn start(&mut self, provider: &str, device: bool) -> String {
        let reply = self.call(LocalRequest::StartAccountSignIn {
            provider: provider.into(),
            device,
        });
        let LocalReply::Output(output) = reply else {
            panic!("the sign-in did not start: {reply:?}");
        };
        output["session"].as_str().unwrap().to_owned()
    }

    fn view(&mut self) -> LocalView {
        match self.call(LocalRequest::View) {
            LocalReply::View(view) => *view,
            other => panic!("expected a view, got {other:?}"),
        }
    }

    fn until(&mut self, met: impl Fn(&AccountSignInView) -> bool) -> AccountSignInView {
        let deadline = Instant::now() + PATIENCE;
        loop {
            self.service.advance(&mut self.home);
            if let Some(found) = self.view().sign_ins.into_iter().find(|view| met(view)) {
                return found;
            }
            assert!(Instant::now() < deadline, "{:?}", self.view().sign_ins);
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn accounts(&self) -> Vec<String> {
        desktop::accounts(&self.home)
            .unwrap()
            .into_iter()
            .map(|account| account.sign_in.identity)
            .collect()
    }
}

#[test]
fn claude_sign_in_relays_the_pasted_code_and_registers_the_account() {
    let mut events = orbist_trace::subscribe();
    let collector = thread::spawn(move || {
        let mut seen = Vec::new();
        loop {
            match events.blocking_recv() {
                Ok(event) if event["event"] == "test.sign_in.done" => return seen,
                Ok(event) => seen.push(event),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => return seen,
            }
        }
    });
    let mut bench = Bench::new(Some("claude"));
    let session = bench.start("claude", false);
    let waiting = bench.until(|view| view.needs_code && view.url.is_some());
    assert_eq!(waiting.state, AccountSignInState::Waiting);
    assert_eq!(waiting.account, "claude-1");
    assert_eq!(
        waiting.url.as_deref(),
        Some("https://claude.ai/oauth/authorize?state=1"),
        "only a vendor link is offered"
    );
    assert_eq!(
        bench.call(LocalRequest::AccountSignInCode {
            session: session.clone(),
            code: "good".into(),
        }),
        LocalReply::Done
    );
    let signed = bench.until(|view| view.state != AccountSignInState::Waiting);
    assert_eq!(signed.state, AccountSignInState::SignedIn, "{signed:?}");
    assert_eq!(signed.url, None);
    assert_eq!(bench.accounts(), ["claude-1"]);
    let view = bench.view();
    assert!(
        view.logins
            .iter()
            .any(|login| login.account == "claude-1" && login.harness == "claude")
    );

    let root = bench.data.join("logins").join("claude-1");
    assert!(
        !root.join("cli-opened-browser").exists(),
        "Orbist must disable the login CLI browser opener"
    );
    let env = fs::read_to_string(root.join("env.txt")).unwrap();
    assert!(
        env.lines()
            .any(|line| line == format!("BROWSER={}", super::NO_BROWSER))
    );
    let root = root.display().to_string();
    assert!(
        env.lines()
            .any(|line| line == format!("CLAUDE_CONFIG_DIR={root}"))
    );
    assert!(env.lines().any(|line| line == format!("HOME={root}")));
    #[cfg(windows)]
    assert!(
        env.lines()
            .any(|line| line == format!("USERPROFILE={root}"))
    );
    if let Some(real) = std::env::var_os("HOME") {
        let real = real.to_string_lossy().into_owned();
        assert!(
            !env.lines()
                .any(|line| line.starts_with("HOME=") && line[5..] == real),
            "the login must not see the user's home"
        );
        assert!(!env.contains(&format!("{real}/.claude")));
    }

    orbist_trace::event!("test.sign_in.done");
    let events = collector.join().unwrap();
    assert!(events.iter().any(|event| {
        event["event"] == "account.sign_in_settled"
            && event["fields"]["session"] == session.as_str()
            && event["fields"]["state"] == "signed_in"
    }));
    let recorded = serde_json::to_string(&events).unwrap();
    assert!(
        !recorded.contains("oauth/authorize"),
        "the sign-in link stays private"
    );
    assert!(
        !recorded.contains("\"good\""),
        "the pasted code stays private"
    );
    assert!(!recorded.contains(&root), "account paths stay private");
    assert!(!recorded.contains("\"claude-1\""), "accounts are masked");
    assert!(
        recorded.contains("\"cla***\""),
        "the connect event names the masked account"
    );

    assert_eq!(
        bench.call(LocalRequest::CancelAccountSignIn { session }),
        LocalReply::Done
    );
    assert_eq!(bench.view().sign_ins, [] as [AccountSignInView; 0]);
    assert!(
        bench.data.join("logins").join("claude-1").is_dir(),
        "dismissing a finished sign-in keeps the account home"
    );
}

#[test]
fn a_rejected_code_fails_with_the_cli_reason_and_a_manual_command() {
    let mut bench = Bench::new(Some("claude"));
    let session = bench.start("claude", false);
    bench.until(|view| view.needs_code);
    bench.call(LocalRequest::AccountSignInCode {
        session: session.clone(),
        code: "bad".into(),
    });
    let failed = bench.until(|view| view.state != AccountSignInState::Waiting);
    assert_eq!(failed.state, AccountSignInState::Failed);
    assert!(failed.detail.contains("Invalid code"), "{failed:?}");
    let root = bench.data.join("logins").join("claude-1");
    assert_eq!(
        failed.recovery,
        format!(
            "CLAUDE_CONFIG_DIR='{}' claude auth login --claudeai",
            root.display()
        )
    );
    assert_eq!(bench.accounts(), [] as [String; 0]);
    bench.call(LocalRequest::CancelAccountSignIn { session });
    assert!(!root.exists(), "a failed home is removed when dismissed");
    assert!(matches!(
        bench.call(LocalRequest::AccountSignInCode {
            session: "sign-in-1".into(),
            code: "good".into(),
        }),
        LocalReply::Refused { .. }
    ));
}

#[test]
fn cancel_stops_the_cli_and_removes_its_home() {
    let mut bench = Bench::new(Some("codex"));
    let session = bench.start("codex", false);
    let waiting = bench.until(|view| view.url.is_some());
    assert_eq!(
        waiting.url.as_deref(),
        Some("https://auth.openai.com/oauth/authorize?response_type=code"),
        "the localhost callback is never offered"
    );
    let root = bench.data.join("logins").join("codex-1");
    let pid = fs::read_to_string(root.join("pid")).unwrap();
    assert_eq!(
        bench.call(LocalRequest::CancelAccountSignIn { session }),
        LocalReply::Done
    );
    assert_eq!(bench.view().sign_ins, [] as [AccountSignInView; 0]);
    let deadline = Instant::now() + PATIENCE;
    while root.exists() {
        assert!(Instant::now() < deadline, "the cancelled home stayed");
        thread::sleep(Duration::from_millis(50));
    }
    #[cfg(target_os = "linux")]
    assert!(
        !std::path::Path::new(&format!("/proc/{}", pid.trim())).exists(),
        "the CLI was stopped"
    );
    drop(pid);
    assert_eq!(bench.accounts(), [] as [String; 0]);
}

#[test]
fn codex_device_sign_in_shows_the_code_and_checks_status_in_its_home() {
    let mut bench = Bench::new(Some("codex"));
    bench.start("codex", true);
    let waiting = bench.until(|view| view.device_code.is_some());
    assert_eq!(waiting.device_code.as_deref(), Some("WXYZ-7K2Q"));
    assert_eq!(
        waiting.url.as_deref(),
        Some("https://auth.openai.com/codex/device")
    );
    let signed = bench.until(|view| view.state != AccountSignInState::Waiting);
    assert_eq!(signed.state, AccountSignInState::SignedIn, "{signed:?}");
    assert_eq!(bench.accounts(), ["codex-1"]);
    let root = bench.data.join("logins").join("codex-1");
    let env = fs::read_to_string(root.join("env.txt")).unwrap();
    assert!(
        env.lines()
            .any(|line| line == format!("CODEX_HOME={}", root.display()))
    );

    bench.start("codex", true);
    bench.until(|view| view.account == "codex-2" && view.state == AccountSignInState::SignedIn);
    assert_eq!(
        bench.accounts(),
        ["codex-1", "codex-2"],
        "a second account of the same harness is kept"
    );
}

#[test]
fn a_missing_cli_offers_the_official_install_command() {
    let mut bench = Bench::new(None);
    bench.start("claude", false);
    let missing = bench.until(|view| view.state != AccountSignInState::Waiting);
    assert_eq!(missing.state, AccountSignInState::Missing);
    assert_eq!(
        missing.install,
        "curl -fsSL https://claude.ai/install.sh | bash"
    );
    bench.start("codex", false);
    let missing = bench.until(|view| view.provider == "codex");
    assert_eq!(missing.install, "npm i -g @openai/codex");
    assert_eq!(bench.accounts(), [] as [String; 0]);
    assert!(matches!(
        bench.call(LocalRequest::StartAccountSignIn {
            provider: "cursor".into(),
            device: false,
        }),
        LocalReply::Refused { .. }
    ));
}

#[test]
fn a_cli_that_exits_cleanly_without_a_sign_in_fails() {
    let mut bench = Bench::new(Some("claude"));
    fs::write(bench.folder.path().join("bin/claude.skip"), "").unwrap();
    bench.start("claude", false);
    let failed = bench.until(|view| view.state != AccountSignInState::Waiting);
    assert_eq!(failed.state, AccountSignInState::Failed);
    assert_eq!(bench.accounts(), [] as [String; 0]);
}

#[test]
fn only_vendor_links_are_offered() {
    for (text, offered) in [
        (
            "visit https://claude.ai/oauth/authorize?x=1 now",
            Some("https://claude.ai/oauth/authorize?x=1"),
        ),
        (
            "https://console.anthropic.com/login.",
            Some("https://console.anthropic.com/login"),
        ),
        (
            "go to https://chatgpt.com/auth",
            Some("https://chatgpt.com/auth"),
        ),
        ("http://claude.ai/oauth", None),
        ("https://claude.ai.evil.example/oauth", None),
        ("https://evilclaude.ai/oauth", None),
        ("https://evil.example/?next=https:", None),
        ("https://claude.ai@evil.example/oauth", None),
        ("http://localhost:1455/auth/callback", None),
    ] {
        assert_eq!(vendor_url(text).as_deref(), offered, "{text}");
    }
}

#[test]
fn terminal_output_is_read_as_plain_text() {
    let raw = b"\x1b[1mBold\x1b[0m\r\n\x1b]8;;https://claude.ai/a\x07link\x1b]8;;\x07 \x1b]0;title\x1b\\done";
    let text = plain(raw);
    assert!(text.contains("Bold\n"));
    assert!(text.contains(" https://claude.ai/a link"));
    assert!(!text.contains("title"));
    assert_eq!(
        device_code("enter code: ABCD-12EF."),
        Some("ABCD-12EF".into())
    );
    assert_eq!(device_code("2026-12-17 and abcd-efgh"), None);
}

#[test]
fn account_settings_bind_roles_restrict_pins_and_meter_two_workspaces() {
    use orbist_engine::execution;
    use orbist_protocol::local::AccountSetting as Field;
    let mut bench = Bench::new(Some("codex"));
    bench.start("codex", true);
    bench.until(|v| v.state == AccountSignInState::SignedIn);
    let id = "codex-1";
    for (setting, value) in [
        (Field::FirstMate, "1"),
        (Field::Crewmate, "2"),
        (Field::UseOn, "1,2"),
        (Field::Price, "500000"),
        (Field::Share, "alpha,beta"),
        (Field::Cap, "2"),
        (Field::Reserve, "on"),
        (Field::Cooldown, "on"),
        (Field::Cooldown, "off"),
    ] {
        assert_eq!(
            bench.call(LocalRequest::ConfigureAccount {
                identity: id.into(),
                setting,
                value: value.into()
            }),
            LocalReply::Done
        );
    }
    {
        let mut j = desktop::Journal(&mut bench.home);
        for role in ["1/first-mate", "2/crewmate"] {
            assert_eq!(
                execution::role_binding(&j, role).unwrap().unwrap().account,
                id
            );
        }
        assert_eq!(execution::role_binding(&j, "2/first-mate").unwrap(), None);
        execution::set_task_project(&mut j, "task", "2").unwrap();
        assert!(execution::in_scope(&j, id, "task").unwrap());
        let metrics = execution::pool_account(&j, id).unwrap().metrics;
        assert_eq!(metrics["reserve"], "interactive");
        assert_eq!(metrics["cap"], "2");
        assert!(!metrics.contains_key("cooldown"));
        execution::reset_allowance(&mut j, id, 2).unwrap();
    }
    assert_eq!(
        bench.call(LocalRequest::ConfigureAccount {
            identity: id.into(),
            setting: Field::UseOn,
            value: "1".into()
        }),
        LocalReply::Done
    );
    assert!(!execution::in_scope(&desktop::Journal(&mut bench.home), id, "task").unwrap());
    for (workspace, run, allowed) in [
        ("other", "a", false),
        ("alpha", "a", true),
        ("alpha", "a", false),
        ("beta", "a", true),
        ("beta", "b", false),
    ] {
        assert_eq!(
            bench.call(LocalRequest::AdmitSharedRun {
                identity: id.into(),
                workspace: workspace.into(),
                run: run.into()
            }) == LocalReply::Done,
            allowed
        );
    }
    assert_eq!(
        execution::allowance(&desktop::Journal(&mut bench.home), id).unwrap(),
        execution::Allowance::Fresh(0)
    );
}

#[test]
fn login_output_never_forwards_failure_text_or_bearer_links() {
    let progress = std::sync::Mutex::new(super::Progress::default());
    super::relay(&b"https://auth.openai.com/codex/device?access_token=planted-token\nOAuth error: planted-token\n"[..],&progress,&||{});
    let progress = progress.lock().unwrap();
    assert!(progress.url.is_none());
    assert_eq!(super::summary(&progress.tail, "Failed"), "Failed");
    assert_eq!(
        super::summary("access_denied: planted-token", "Failed"),
        "access_denied"
    );
}

#[test]
fn remote_device_frames_and_traces_exclude_provider_output() {
    let mut bench = Bench::new(Some("codex"));
    let mut events = orbist_trace::subscribe();
    let peer = cloud::Caller::remote("desktop-test", orbist_protocol::Role::Worker);
    let (send, mut receive) = tokio::sync::oneshot::channel();
    bench.service.handle_as(
        &mut bench.home,
        LocalRequest::StartAccountSignIn {
            provider: "codex".into(),
            device: true,
        },
        send,
        &peer,
    );
    let first = receive.try_recv().unwrap();
    assert!(matches!(first, LocalReply::Output(_)));
    let mut frames = vec![serde_json::to_string(&first).unwrap()];
    let deadline = Instant::now() + PATIENCE;
    let mut code_seen = false;
    loop {
        bench.service.advance(&mut bench.home);
        let mut view = bench.view();
        crate::remote::for_peer(&mut view, &peer);
        let card = &view.sign_ins[0];
        code_seen |= card.device_code.as_deref() == Some("WXYZ-7K2Q")
            && card.url.as_deref() == Some("https://auth.openai.com/codex/device");
        assert!(card.detail.is_empty() && card.recovery.is_empty() && !card.needs_code);
        frames.push(serde_json::to_string(&view).unwrap());
        if card.state == AccountSignInState::SignedIn {
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(50));
    }
    assert!(code_seen);
    assert!(!frames.join("").contains("planted-private-token"));
    while let Ok(event) = events.try_recv() {
        let text = event.to_string();
        assert!(!text.contains("planted-private-token") && !text.contains("WXYZ-7K2Q"));
    }
}

#[test]
fn login_cli_disables_browser_opening_when_launched_by_orbist() {
    let bench = Bench::new(Some("codex"));
    let name = format!("codex{}", std::env::consts::EXE_SUFFIX);
    let fake_cli = bench.folder.path().join("bin").join(name);
    let unguarded = bench.folder.path().join("unguarded");
    fs::create_dir_all(&unguarded).unwrap();
    let status = std::process::Command::new(&fake_cli)
        .args(["login", "--device-auth"])
        .env("HOME", &unguarded)
        .env_remove("BROWSER")
        .status()
        .unwrap();
    assert!(status.success());
    assert!(unguarded.join("cli-opened-browser").exists());

    let mut bench = Bench::new(Some("codex"));
    bench.start("codex", true);
    let signed = bench.until(|view| view.state != AccountSignInState::Waiting);
    assert_eq!(signed.state, AccountSignInState::SignedIn);
    let root = bench.data.join("logins").join("codex-1");
    assert!(
        !root.join("cli-opened-browser").exists(),
        "login CLI must not open its own browser"
    );
    let env = fs::read_to_string(root.join("env.txt")).unwrap();
    assert!(
        env.lines()
            .any(|line| line == format!("BROWSER={}", super::NO_BROWSER))
    );
}
