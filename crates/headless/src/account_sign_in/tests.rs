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
        Some(OPAQUE),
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
    let progress = std::sync::Arc::new(std::sync::Mutex::new(super::Progress::default()));
    let wake: super::Wake = std::sync::Arc::new(|| {});
    super::relay(&b"https://auth.openai.com/codex/device?access_token=planted-token\nOAuth error: planted-token\n"[..],&progress,&wake);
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

const OPAQUE: &str = "https://claude.ai/oauth/authorize?eyJyZXNwb25zZV90eXBlIjoiY29kZSIsImNsaWVudF9pZCI6IjllMWYtMDAwMCIsInNjb3BlIjoib3JnOmNyZWF0ZV9hcGlfa2V5IHVzZXI6cHJvZmlsZSIsInN0YXRlIjoiYWJjZGVmIn0";

struct Chunks(std::collections::VecDeque<Vec<u8>>);

impl std::io::Read for Chunks {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let Some(chunk) = self.0.pop_front() else {
            return Ok(0);
        };
        buffer[..chunk.len()].copy_from_slice(&chunk);
        Ok(chunk.len())
    }
}

fn relayed(chunks: &[&[u8]]) -> (Option<String>, bool, bool) {
    let progress = std::sync::Arc::new(std::sync::Mutex::new(super::Progress::default()));
    let wake: super::Wake = std::sync::Arc::new(|| {});
    let reads = Chunks(chunks.iter().map(|chunk| chunk.to_vec()).collect());
    super::relay(reads, &progress, &wake);
    let held = progress.lock().unwrap();
    (held.url.clone(), held.declined, held.needs_code)
}

fn offered(output: &str) -> Option<String> {
    relayed(&[output.as_bytes()]).0
}

#[test]
fn claude_links_without_known_query_names_are_offered() {
    let wrapped = format!("Open this link:\n{OPAQUE}\nPaste code here if prompted > ");
    assert_eq!(offered(&wrapped).as_deref(), Some(OPAQUE));
    for link in [
        "https://claude.ai/oauth/authorize?code=true&client_id=9d1c&response_type=code&redirect_uri=https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback&scope=user%3Aprofile&code_challenge=abc&code_challenge_method=S256&state=xyz",
        "https://claude.ai/oauth/authorize",
        "https://auth.openai.com/codex/device",
        "https://accounts.google.com/o/oauth2/v2/auth?client_id=1&redirect_uri=x&response_type=code",
        "https://claude.ai/oauth/authorize?code=true",
        "https://claude.ai/oauth/authorize?new_param=1&another=two",
        "https://claude.ai/oauth/authorize?code=true&state=abc%5Fdef&scope=user%3Aprofile%20user%3Ainference;nonce=1",
    ] {
        assert_eq!(
            offered(&format!("{link}\n")).as_deref(),
            Some(link),
            "{link}"
        );
    }
}

#[test]
fn antigravity_and_codex_links_are_offered() {
    assert_eq!(
        offered("Visit https://antigravity.google/auth?abc123 to sign in\n").as_deref(),
        Some("https://antigravity.google/auth?abc123")
    );
    assert_eq!(
        offered("Open https://auth.openai.com/codex/device\nEnter WXYZ-7K2Q\n").as_deref(),
        Some("https://auth.openai.com/codex/device")
    );
}

#[test]
fn a_link_still_being_printed_is_not_offered_until_it_ends() {
    let (url, declined, _) = relayed(&[b"Open https://claude.ai/oauth/auth", b"orize?abc"]);
    assert_eq!(url, None);
    assert!(!declined);
    let (url, ..) = relayed(&[b"Open https://claude.ai/oauth/auth", b"orize?abc", b"def\n"]);
    assert_eq!(
        url.as_deref(),
        Some("https://claude.ai/oauth/authorize?abcdef")
    );
}

#[test]
fn wrapped_links_are_joined_without_absorbing_following_text() {
    let link = OPAQUE;
    let width = 80;
    let wrapped = link
        .as_bytes()
        .chunks(width)
        .map(|chunk| std::str::from_utf8(chunk).unwrap())
        .collect::<Vec<_>>()
        .join("\r\n");
    assert_eq!(
        offered(&format!("{wrapped}\r\nPaste code here if prompted > ")).as_deref(),
        Some(link)
    );
    assert_eq!(
        offered(&format!("{wrapped}\r\nWaiting\r\n")).as_deref(),
        Some(link)
    );
    assert_eq!(
        offered(
            "https://claude.ai/oauth/authorize?abcdefghijklmnopqrstuvwxyz0123456789\nPaste code here if prompted > "
        )
        .as_deref(),
        Some("https://claude.ai/oauth/authorize?abcdefghijklmnopqrstuvwxyz0123456789")
    );
}

fn two_rows(last: &str) -> (String, String) {
    let fill = "q1w2e3r4t5y6u7i8".repeat(10);
    let link = format!("https://claude.ai/oauth/authorize?{}{last}", &fill[..126]);
    let rows = format!("{}\r\n{}", &link[..80], &link[80..160]);
    (link, rows)
}

#[test]
fn a_short_final_row_is_joined_only_when_it_cannot_be_a_word() {
    for last in [
        "1",
        "12",
        "123",
        "1234567890",
        "=",
        "-",
        "_",
        "a=",
        "ab-c",
        "x_y",
        "abc1",
    ] {
        let (link, rows) = two_rows(last);
        for after in [
            "\r\n",
            "\r\n\r\nPaste code here if prompted > ",
            "\r\nWaiting\r\n",
        ] {
            let output = format!("{rows}\r\n{last}{after}");
            assert_eq!(
                offered(&output).as_deref(),
                Some(link.as_str()),
                "{last:?} {after:?}"
            );
        }
    }
    for last in ["a", "ab", "abc", "abcdefghij", "Done.", "Waiting"] {
        let (_, rows) = two_rows(last);
        for after in [
            "\r\n",
            "\r\n\r\nPaste code here if prompted > ",
            "\r\nWaiting\r\n",
        ] {
            let output = format!("{rows}\r\n{last}{after}");
            let (url, declined, _) = relayed(&[output.as_bytes()]);
            assert_eq!((url, declined), (None, false), "{last:?} {after:?}");
        }
    }
}

#[test]
fn a_full_width_final_row_waits_for_what_follows() {
    let (link, rows) = two_rows(&"7".repeat(80));
    let mut held = super::Progress::default();
    super::refresh_link(&mut held, &format!("{rows}\r\n{}\r\n", &link[160..]), false);
    assert_eq!(held.url, None);
    for after in [
        "\r\n\r\nPaste code here if prompted > ",
        "\r\nPaste code here > ",
    ] {
        assert_eq!(
            offered(&format!("{rows}\r\n{}{after}", &link[160..])).as_deref(),
            Some(link.as_str())
        );
    }
    let (url, ..) = relayed(&[
        format!("{rows}\r\n").as_bytes(),
        format!("{}\r\n\r\n", &link[160..]).as_bytes(),
    ]);
    assert_eq!(url.as_deref(), Some(link.as_str()));
}

#[test]
fn a_cut_wrapped_link_is_never_offered_truncated() {
    let (link, rows) = two_rows("abc");
    let mut held = super::Progress::default();
    super::refresh_link(&mut held, &format!("{rows}\r\n"), false);
    assert_eq!(held.url, None);
    let (url, ..) = relayed(&[format!("{rows}\r\nabc\r\n").as_bytes()]);
    assert_ne!(url.as_deref(), Some(&link[..link.len() - 3]));
    let osc = format!("\x1b]8;;{link}\x07{rows}\r\nabc\x1b]8;;\x07\r\n");
    assert_eq!(offered(&osc).as_deref(), Some(link.as_str()));
}

#[test]
fn osc_and_ansi_styled_links_are_offered() {
    let styled = format!("\x1b[1;34m\x1b]8;;{OPAQUE}\x07{OPAQUE}\x1b]8;;\x07\x1b[0m\r\n");
    assert_eq!(offered(&styled).as_deref(), Some(OPAQUE));
    let split = styled.len() / 2;
    let (url, ..) = relayed(&[&styled.as_bytes()[..split], &styled.as_bytes()[split..]]);
    assert_eq!(url.as_deref(), Some(OPAQUE));
}

#[test]
fn foreign_secret_and_malformed_links_are_refused() {
    for output in [
        "https://claude.ai.evil.com/oauth/authorize?abc\n",
        "https://evilclaude.ai/oauth/authorize?abc\n",
        "https://user:pass@claude.ai/oauth/authorize?abc\n",
        "https://claude.ai@evil.com/oauth/authorize?abc\n",
        "http://claude.ai/oauth/authorize?abc\n",
        "http://localhost:1455/callback?code=abc\n",
    ] {
        let (url, declined, _) = relayed(&[output.as_bytes()]);
        assert_eq!((url, declined), (None, false), "{output}");
    }
    for output in [
        "https://claude.ai/oauth/authorize?access_token=abc\n",
        "https://claude.ai/oauth/authorize?state=1&refresh_token=abc\n",
        "https://claude.ai/oauth/authorize?id_token=abc\n",
        "https://claude.ai/oauth/authorize?client_secret=abc\n",
        "https://claude.ai/oauth/authorize?token=abc\n",
        "https://claude.ai/oauth/authorize?code=issued-abc&state=1\n",
        "https://claude.ai/oauth/authorize?redirect_uri=http://localhost:1/cb%3Fcode%3Dissued\n",
        "https://claude.ai/oauth/authorize?access%5Ftoken=abc\n",
        "https://claude.ai/oauth/authorize?access%255Ftoken=abc\n",
        "https://claude.ai/oauth/authorize?state=1;token=abc\n",
        "https://claude.ai/oauth/authorize?state=1;access_token=abc&x=1\n",
        "https://claude.ai/oauth/authorize?id_token_hint=abc\n",
        "https://claude.ai/oauth/authorize?session_key=abc\n",
        "https://claude.ai/oauth/authorize?code_verifier=abc\n",
        "https://claude.ai/oauth/authorize?ACCESS-Token=abc\n",
        "https://claude.ai/oauth/authorize?%74oken=abc\n",
        "https://claude.ai/oauth/authorize?x=1%26refresh%5Ftoken%3Dabc\n",
        "https://claude.ai/oauth/authorize?x=1%2526password%253Dabc\n",
        "https://claude.ai/oauth/authorize?sessionid=abc\n",
        "https://claude.ai/oauth/authorize?abc#access_token=abc\n",
        "https://claude.ai/oauth/callback?abc\n",
        "https://claude.ai/oauth/authorize?a\\b\n",
    ] {
        let (url, declined, _) = relayed(&[output.as_bytes()]);
        assert_eq!((url, declined), (None, true), "{output}");
    }
}

#[test]
fn a_code_prompt_without_a_link_is_flagged() {
    let (url, declined, needs_code) = relayed(&[b"Paste code here if prompted > "]);
    assert_eq!((url, declined, needs_code), (None, false, true));
}

#[test]
fn a_claude_prompt_without_a_link_explains_itself_and_offers_recovery() {
    let mut bench = Bench::new(Some("claude"));
    fs::write(bench.folder.path().join("bin/claude.nolink"), "").unwrap();
    bench.start("claude", false);
    let waiting = bench.until(|view| view.needs_code);
    assert_eq!(waiting.state, AccountSignInState::Waiting);
    assert_eq!(waiting.url, None);
    assert_eq!(waiting.reason, "link_missing");
    assert!(
        waiting.recovery.contains("claude auth login --claudeai"),
        "{waiting:?}"
    );
}

#[test]
fn an_old_client_view_without_a_reason_still_reads() {
    let view: AccountSignInView = serde_json::from_value(serde_json::json!({
        "session": "s", "provider": "claude", "account": "a", "state": "waiting"
    }))
    .unwrap();
    assert_eq!(view.reason, "");
    let text = serde_json::to_string(&view).unwrap();
    assert!(!text.contains("reason"));
}

const OLD_KEYS: [&str; 20] = [
    "client_id",
    "response_type",
    "redirect_uri",
    "scope",
    "state",
    "code_challenge",
    "code_challenge_method",
    "organization_uuid",
    "login_hint",
    "prompt",
    "access_type",
    "include_granted_scopes",
    "nonce",
    "audience",
    "authuser",
    "select_account",
    "originator",
    "codex_cli_simplified_flow",
    "id_token_add_organizations",
    "code",
];

#[test]
fn every_key_the_old_allowlist_permitted_is_still_offered() {
    let codex = "https://auth.openai.com/oauth/authorize?response_type=code&client_id=app_EMoamEEZ73f0CkXaXp7hrann&redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback&scope=openid%20profile%20email%20offline_access&code_challenge=abc123&code_challenge_method=S256&id_token_add_organizations=true&codex_cli_simplified_flow=true&state=xyz&originator=codex_cli_rs";
    assert_eq!(offered(&format!("{codex}\n")).as_deref(), Some(codex));
    for key in OLD_KEYS {
        let value = if key == "code" { "true" } else { "v1" };
        let link = format!("https://claude.ai/oauth/authorize?{key}={value}&state=1");
        assert_eq!(
            offered(&format!("{link}\n")).as_deref(),
            Some(link.as_str()),
            "{key}"
        );
    }
    let all = OLD_KEYS
        .iter()
        .map(|key| format!("{key}={}", if *key == "code" { "true" } else { "v1" }))
        .collect::<Vec<_>>()
        .join("&");
    let link = format!("https://claude.ai/oauth/authorize?{all}");
    assert_eq!(
        offered(&format!("{link}\n")).as_deref(),
        Some(link.as_str())
    );
}

fn link_of(length: usize) -> String {
    let prefix = "https://claude.ai/oauth/authorize?";
    let fill = "q1w2e3r4t5y6u7i8o9p0".repeat(length / 20 + 1);
    format!("{prefix}{}7", &fill[..length - prefix.len() - 1])
}

fn rows_of(link: &str, width: usize) -> String {
    let rows = link
        .as_bytes()
        .chunks(width)
        .map(|chunk| std::str::from_utf8(chunk).unwrap())
        .collect::<Vec<_>>();
    format!("{}\r\n", rows.join("\r\n"))
}

#[test]
fn a_link_arriving_in_pieces_is_never_offered_truncated() {
    for (width, wrapped) in [(40, true), (80, true), (120, true), (200, true), (7, false)] {
        for length in [width * 3 + 5, width * 3, 300] {
            let link = link_of(length.max(60));
            let text = rows_of(&link, width);
            for split in 0..=text.len() {
                let progress =
                    std::sync::Arc::new(std::sync::Mutex::new(super::Progress::default()));
                let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
                let wake: super::Wake = {
                    let (progress, seen) = (progress.clone(), seen.clone());
                    std::sync::Arc::new(move || {
                        if let Some(url) = progress.try_lock().ok().and_then(|p| p.url.clone()) {
                            seen.lock().unwrap().push(url);
                        }
                    })
                };
                let reads = Chunks(
                    [&text.as_bytes()[..split], &text.as_bytes()[split..]]
                        .iter()
                        .filter(|chunk| !chunk.is_empty())
                        .map(|chunk| chunk.to_vec())
                        .collect(),
                );
                super::relay(reads, &progress, &wake);
                let url = progress.lock().unwrap().url.clone();
                let mut all = seen.lock().unwrap().clone();
                all.extend(url.clone());
                assert!(
                    all.iter().all(|offered| *offered == link),
                    "{width} {length} {split} {all:?}"
                );
                if wrapped {
                    assert_eq!(
                        url.as_deref(),
                        Some(link.as_str()),
                        "{width} {length} {split}"
                    );
                }
            }
        }
    }
}

struct Held(std::sync::mpsc::Receiver<Vec<u8>>);
impl std::io::Read for Held {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let Ok(chunk) = self.0.recv() else {
            return Ok(0);
        };
        buffer[..chunk.len()].copy_from_slice(&chunk);
        Ok(chunk.len())
    }
}

#[test]
fn a_lone_link_with_no_trailing_output_is_offered() {
    let link = link_of(71);
    assert_eq!(
        offered(&format!("{link}\n")).as_deref(),
        Some(link.as_str())
    );
    let (progress, wake) = (
        std::sync::Arc::new(std::sync::Mutex::new(super::Progress::default())),
        std::sync::Arc::new(|| {}) as super::Wake,
    );
    let (send, receive) = std::sync::mpsc::channel();
    let reader = {
        let (progress, wake) = (progress.clone(), wake.clone());
        std::thread::spawn(move || super::relay(Held(receive), &progress, &wake))
    };
    send.send(format!("{link}\n").into_bytes()).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while progress.lock().unwrap().url.is_none() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(progress.lock().unwrap().url.as_deref(), Some(link.as_str()));
    drop(send);
    reader.join().unwrap();
}

#[test]
fn a_longer_link_replaces_an_offered_prefix_of_it() {
    let link = link_of(160);
    let mut held = super::Progress::default();
    let first = format!("{}\n", &link[..80]);
    super::refresh_link(&mut held, &first, true);
    assert_eq!(held.url.as_deref(), Some(&link[..80]));
    super::refresh_link(&mut held, &format!("{link}\n"), true);
    assert_eq!(held.url.as_deref(), Some(link.as_str()));
    super::refresh_link(&mut held, &first, true);
    assert_eq!(held.url.as_deref(), Some(link.as_str()));
}
