use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use orbist_engine::execution::Programs;
use orbist_fleet::Coordinator;
use orbist_protocol::{AccountSignInState, AccountSignInView, LocalReply, LocalRequest, LocalView};
use tempfile::TempDir;

use super::INSTALL_GH;
use crate::service::{
    Service, cloud,
    tests::{call, open_using},
};

const PATIENCE: Duration = Duration::from_secs(20);
const LOGIN: &str = "gh auth login --hostname github.com --git-protocol https --web --clipboard=false --insecure-storage";

struct Bench {
    folder: TempDir,
    data: PathBuf,
    home: Coordinator,
    service: Service,
}

impl Bench {
    fn new(installed: bool) -> Self {
        let folder = TempDir::new().unwrap();
        let bin = folder.path().join("bin");
        let data = folder.path().join("data");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&data).unwrap();
        if installed {
            let executable = bin.join(format!("gh{}", std::env::consts::EXE_SUFFIX));
            assert!(
                std::process::Command::new("rustc")
                    .arg(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/tests/support/forge.rs"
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

    fn beside(&self, suffix: &str) -> PathBuf {
        self.folder.path().join("bin").join(format!("gh.{suffix}"))
    }

    fn root(&self) -> PathBuf {
        self.data.join("forges").join("github")
    }

    fn log(&self) -> Vec<(String, String)> {
        fs::read_to_string(self.beside("log"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .map(|(args, config)| (args.to_owned(), config.to_owned()))
            .collect()
    }

    fn call(&mut self, request: LocalRequest) -> LocalReply {
        call(&mut self.home, &mut self.service, request)
    }

    fn start(&mut self, existing: bool) -> String {
        let reply = self.call(LocalRequest::StartForgeSignIn {
            forge: "github".into(),
            existing,
        });
        let LocalReply::Output(output) = reply else {
            panic!("the forge sign-in did not start: {reply:?}");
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
            if let Some(found) = self
                .view()
                .forge_sign_ins
                .into_iter()
                .find(|view| met(view))
            {
                return found;
            }
            assert!(
                Instant::now() < deadline,
                "{:?}, gh calls: {:?}",
                self.view().forge_sign_ins,
                self.log()
            );
            thread::sleep(Duration::from_millis(50));
        }
    }
}

fn eventually(what: &str, met: impl Fn() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !met() {
        assert!(Instant::now() < deadline, "{what}");
        thread::sleep(Duration::from_millis(50));
    }
}

fn assert_isolated(bench: &Bench) {
    let root = bench.root();
    assert!(
        !root.join("cli-opened-browser").exists(),
        "gh login must not open its own browser"
    );
    let env = fs::read_to_string(root.join("env.txt")).unwrap();
    let shown = root.display().to_string();
    assert!(
        env.lines()
            .any(|line| line == format!("GH_CONFIG_DIR={shown}"))
    );
    assert!(env.lines().any(|line| line == format!("HOME={shown}")));
    assert!(
        env.lines()
            .any(|line| line == format!("GH_BROWSER={}", crate::account_sign_in::NO_BROWSER))
    );
    assert!(
        env.lines()
            .any(|line| line == format!("BROWSER={}", crate::account_sign_in::NO_BROWSER))
    );
    for leaked in [
        "GH_TOKEN=",
        "GITHUB_TOKEN=",
        "GH_HOST=",
        "DBUS_SESSION_BUS_ADDRESS=",
    ] {
        assert!(
            !env.lines().any(|line| line.starts_with(leaked)),
            "{leaked} reached the private login"
        );
    }
    let log = bench.log();
    for command in [
        LOGIN.trim_start_matches("gh "),
        "auth status --hostname github.com",
        "api user --jq .login",
    ] {
        assert!(
            log.iter()
                .any(|(args, config)| args == command && *config == shown),
            "{command} ran outside the private config: {log:?}"
        );
    }
    assert!(
        !bench.beside("host").exists(),
        "the host login is untouched"
    );
}

#[test]
fn github_device_sign_in_records_the_identity_in_a_private_config() {
    let mut events = orbist_trace::subscribe();
    let collector = thread::spawn(move || {
        let mut seen = Vec::new();
        loop {
            match events.blocking_recv() {
                Ok(event) if event["event"] == "test.forge.done" => return seen,
                Ok(event) => seen.push(event),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => return seen,
            }
        }
    });
    let mut bench = Bench::new(true);
    let session = bench.start(false);
    let waiting = bench.until(|view| view.device_code.is_some() && view.url.is_some());
    assert_eq!(waiting.state, AccountSignInState::Waiting);
    assert_eq!(waiting.device_code.as_deref(), Some("21A2-11BE"));
    assert_eq!(
        waiting.url.as_deref(),
        Some("https://github.com/login/device"),
        "only the GitHub device page is offered"
    );
    assert!(!waiting.existing, "no host login exists to offer");
    let signed = bench.until(|view| view.state != AccountSignInState::Waiting);
    assert_eq!(signed.state, AccountSignInState::SignedIn, "{signed:?}");
    assert_eq!(signed.account, "octocat");
    assert_eq!(signed.url, None);
    assert_eq!(signed.device_code, None);
    assert_eq!(bench.view().forge.as_deref(), Some("octocat"));

    let root = bench.root();
    let shown = root.display().to_string();
    assert_isolated(&bench);

    orbist_trace::event!("test.forge.done");
    let events = collector.join().unwrap();
    assert!(events.iter().any(|event| {
        event["event"] == "forge.sign_in_settled"
            && event["fields"]["session"] == session.as_str()
            && event["fields"]["state"] == "signed_in"
    }));
    let recorded = serde_json::to_string(&events).unwrap();
    assert!(
        !recorded.contains("21A2-11BE"),
        "the device code stays private"
    );
    assert!(
        !recorded.contains("login/device"),
        "the sign-in link stays private"
    );
    assert!(
        !recorded.contains(&shown),
        "the private config path stays private"
    );
    assert!(
        !recorded.contains("octocat"),
        "the forge identity stays private"
    );

    assert_eq!(
        bench.call(LocalRequest::CancelForgeSignIn { session }),
        LocalReply::Done
    );
    assert!(
        root.join("hosts.yml").exists(),
        "dismissing keeps the login"
    );
    assert!(matches!(
        bench.call(LocalRequest::StartForgeSignIn {
            forge: "github".into(),
            existing: false,
        }),
        LocalReply::Refused { .. }
    ));

    assert_eq!(
        bench.call(LocalRequest::DisconnectForge {
            forge: "github".into()
        }),
        LocalReply::Done
    );
    assert_eq!(bench.view().forge, None);
    assert!(!root.exists());
    eventually("the private login was signed out", || {
        bench.log().iter().any(|(args, config)| {
            args == "auth logout --hostname github.com"
                && config.contains("github.retired-")
                && !Path::new(config).exists()
        })
    });
}

#[test]
fn an_existing_host_login_is_used_only_when_chosen() {
    let mut bench = Bench::new(true);
    fs::write(bench.beside("host"), "hubber\n").unwrap();
    fs::write(bench.beside("hang"), "").unwrap();
    bench.start(false);
    let offered = bench.until(|view| view.existing && view.device_code.is_some());
    assert_eq!(offered.state, AccountSignInState::Waiting);
    assert_eq!(
        bench.view().forge,
        None,
        "nothing is adopted without a choice"
    );

    let session = bench.start(true);
    let adopted =
        bench.until(|view| view.session == session && view.state != AccountSignInState::Waiting);
    assert_eq!(adopted.state, AccountSignInState::SignedIn, "{adopted:?}");
    assert_eq!(adopted.account, "hubber");
    #[cfg(unix)]
    assert!(
        !bench.beside("status-piped").exists(),
        "host checks must finish even when a concurrent login inherits open pipes"
    );
    assert_eq!(
        bench.view().forge_sign_ins.len(),
        1,
        "the device flow was replaced"
    );
    assert_eq!(bench.view().forge.as_deref(), Some("hubber"));
    assert!(
        !bench.root().exists(),
        "the replaced private config is removed"
    );
    assert!(
        bench
            .log()
            .iter()
            .any(|(args, config)| args == "api user --jq .login" && config == "-"),
        "the chosen host login is read where gh keeps it"
    );

    assert_eq!(
        bench.call(LocalRequest::DisconnectForge {
            forge: "github".into()
        }),
        LocalReply::Done
    );
    assert_eq!(bench.view().forge, None);
    assert_eq!(
        fs::read_to_string(bench.beside("host")).unwrap(),
        "hubber\n",
        "disconnecting never signs the user's own gh out"
    );
    assert!(
        !bench
            .log()
            .iter()
            .any(|(args, _)| args.starts_with("auth logout")),
        "{:?}",
        bench.log()
    );
}

#[test]
fn cancel_stops_gh_and_removes_the_private_config() {
    let mut bench = Bench::new(true);
    fs::write(bench.beside("hang"), "").unwrap();
    let session = bench.start(false);
    bench.until(|view| view.device_code.is_some());
    let root = bench.root();
    eventually("gh wrote its pid", || root.join("pid").exists());
    let pid = fs::read_to_string(root.join("pid")).unwrap();
    assert_eq!(
        bench.call(LocalRequest::CancelForgeSignIn { session }),
        LocalReply::Done
    );
    assert_eq!(bench.view().forge_sign_ins, [] as [AccountSignInView; 0]);
    assert!(!root.exists(), "the cancelled config is removed");
    #[cfg(target_os = "linux")]
    assert!(
        !Path::new(&format!("/proc/{}", pid.trim())).exists(),
        "gh was stopped"
    );
    drop(pid);
    assert_eq!(bench.view().forge, None);
}

#[test]
fn a_failed_sign_in_offers_the_manual_command() {
    let mut bench = Bench::new(true);
    fs::write(bench.beside("fail"), "").unwrap();
    let session = bench.start(false);
    let failed = bench.until(|view| view.state != AccountSignInState::Waiting);
    assert_eq!(failed.state, AccountSignInState::Failed);
    assert!(failed.detail.contains("access_denied"), "{failed:?}");
    assert_eq!(
        failed.recovery,
        format!("GH_CONFIG_DIR='{}' {LOGIN}", bench.root().display())
    );
    assert_eq!(bench.view().forge, None);
    bench.call(LocalRequest::CancelForgeSignIn { session });
    assert!(
        !bench.root().exists(),
        "a failed config is removed when dismissed"
    );

    bench.start(true);
    let unsigned = bench.until(|view| view.state != AccountSignInState::Waiting);
    assert_eq!(unsigned.state, AccountSignInState::Failed);
    assert_eq!(unsigned.recovery, "gh auth login --hostname github.com");
    assert_eq!(bench.view().forge, None);
    assert!(
        !bench.root().exists(),
        "a host login attempt has no private config"
    );
}

#[test]
fn a_missing_gh_offers_the_official_install_command() {
    let mut bench = Bench::new(false);
    bench.start(false);
    let missing = bench.until(|view| view.state != AccountSignInState::Waiting);
    assert_eq!(missing.state, AccountSignInState::Missing);
    assert_eq!(missing.install, INSTALL_GH);
    assert_eq!(missing.recovery, "");
    assert_eq!(bench.view().forge, None);
    for forge in ["gitlab", "bitbucket"] {
        assert!(matches!(
            bench.call(LocalRequest::StartForgeSignIn {
                forge: forge.into(),
                existing: false,
            }),
            LocalReply::Refused { .. }
        ));
    }
}
