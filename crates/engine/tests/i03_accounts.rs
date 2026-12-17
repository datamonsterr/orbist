#![allow(clippy::unwrap_used)]

use orbist_engine::execution::{
    Allowance, Authentication, Channel, CommandReader, Endpoint, EndpointError, EndpointProfile,
    Harness, HarnessQuotaReader, Host, Method, Model, Outbound, Probe, Programs, QuotaReader,
    Reading as QuotaReading, Reporter, Sample, Scrubbed, Scrubber, Settings, SignIn, SignInError,
    SlotError, Usage, allowance, apply_reading, charges, connect, launch_model, mask_account_label,
    normalize_cli_version, open_reviewed, quota_as_of, refresh_models, refresh_quota, select_model,
    sign_ins, spend, standing, take_reading,
};
use orbist_store::Store;
use secrecy::{ExposeSecret, SecretString};
use tempfile::TempDir;

const KEY: &str = "sk-raw-key-2718";

#[derive(Default)]
struct Sent(Vec<String>);

impl Outbound for Sent {
    fn send(&mut self, _channel: Channel, _destination: &str, body: Scrubbed) {
        self.0.push(body.value().to_string());
    }
}

fn usage(tokens: u64) -> Usage {
    Usage {
        provider: "codex".into(),
        account: format!("team {KEY}"),
        tokens,
        time: 1,
    }
}

#[test]
fn restrict_usage_reporting() {
    let scrubber = Scrubber::new([SecretString::from(KEY.to_owned())]).unwrap();
    let mut settings = Settings::default();
    settings.enable(Channel::Usage, "collector");
    let mut reporter = Reporter::default();
    let mut sent = Sent::default();

    reporter.record(&usage(10), &scrubber, &settings);
    settings.disable(Channel::Usage);
    reporter.record(&usage(20), &scrubber, &settings);
    reporter.flush(&settings, &mut sent);
    assert_eq!(sent.0.len(), 0);

    reporter.record(&usage(40), &scrubber, &settings);
    settings.enable(Channel::Usage, "collector");
    reporter.flush(&settings, &mut sent);
    assert_eq!(sent.0.len(), 0);

    reporter.record(&usage(5), &scrubber, &settings);
    settings.disable(Channel::Usage);
    settings.enable(Channel::Usage, "collector");
    reporter.flush(&settings, &mut sent);
    assert_eq!(sent.0.len(), 0);

    let totals: Vec<(&str, u64)> = reporter.totals().collect();
    assert_eq!(totals, [("team [masked]", 75)]);

    reporter.record(&usage(1), &scrubber, &settings);
    reporter.flush(&settings, &mut sent);
    assert_eq!(sent.0.len(), 1);
    assert!(!sent.0[0].contains(KEY));
}

struct RecordedHost {
    probe: Option<Probe>,
    outcome: Authentication,
}

impl Host for RecordedHost {
    fn probe(&mut self, _harness: Harness) -> Option<Probe> {
        self.probe.clone()
    }

    fn authenticate(&mut self, _harness: Harness, _method: Method) -> Authentication {
        self.outcome.clone()
    }
}

fn host(methods: &[Method], outcome: Authentication) -> RecordedHost {
    RecordedHost {
        probe: Some(Probe {
            version: "1.0".into(),
            methods: methods.to_vec(),
        }),
        outcome,
    }
}

#[test]
fn supported_sign_ins() {
    let directory = TempDir::new().unwrap();
    let mut journal = Store::open(&directory.path().join("orbist.redb")).unwrap();
    let identity = || Authentication::Identity("person".into());
    let scrubber = Scrubber::new([SecretString::from(KEY.to_owned())]).unwrap();

    for harness in Harness::ALL {
        let mut missing = RecordedHost {
            probe: None,
            outcome: identity(),
        };
        assert!(matches!(
            connect(&mut journal, &mut missing, &scrubber, harness, Method::Key),
            Err(SignInError::Missing)
        ));
        let mut keyless = host(&[Method::Subscription], identity());
        assert!(matches!(
            connect(&mut journal, &mut keyless, &scrubber, harness, Method::Key),
            Err(SignInError::Unsupported)
        ));
        let mut cancelled = host(&[Method::Key], Authentication::Cancelled);
        assert!(matches!(
            connect(
                &mut journal,
                &mut cancelled,
                &scrubber,
                harness,
                Method::Key
            ),
            Err(SignInError::Cancelled)
        ));
        let mut failing = host(&[Method::Key], Authentication::Failed(format!("bad {KEY}")));
        let Err(SignInError::Failed(reason)) =
            connect(&mut journal, &mut failing, &scrubber, harness, Method::Key)
        else {
            unreachable!("a failed prompt connected");
        };
        assert!(!reason.value().to_string().contains(KEY));
    }
    assert_eq!(sign_ins(&journal).unwrap(), []);

    for harness in Harness::ALL {
        let mut supported = host(&[Method::Subscription], identity());
        connect(
            &mut journal,
            &mut supported,
            &scrubber,
            harness,
            Method::Subscription,
        )
        .unwrap();
    }
    let connected: Vec<_> = sign_ins(&journal)
        .unwrap()
        .into_iter()
        .map(|sign_in| sign_in.harness)
        .collect();
    assert_eq!(connected, Harness::ALL);
}

#[test]
fn several_accounts_share_a_harness_and_replace_their_own_legacy_record() {
    use orbist_fleet::Durable;
    use orbist_store::{Change, Record, Scope};

    let directory = TempDir::new().unwrap();
    let mut journal = Store::open(&directory.path().join("orbist.redb")).unwrap();
    let scrubber = Scrubber::new([]).unwrap();
    let legacy = serde_json::json!({
        "harness": "Claude", "method": "Subscription", "identity": "claude-1", "version": "0.9",
    });
    journal
        .record(&[Change::Put(Record {
            scope: Scope::Engine,
            key: "sign-in/0".into(),
            updated_at: 0,
            value: legacy,
        })])
        .unwrap();
    for account in ["claude-1", "claude-2", "claude-1"] {
        let mut signed = host(
            &[Method::Subscription],
            Authentication::Identity(account.into()),
        );
        connect(
            &mut journal,
            &mut signed,
            &scrubber,
            Harness::Claude,
            Method::Subscription,
        )
        .unwrap();
    }
    let held: Vec<_> = sign_ins(&journal)
        .unwrap()
        .into_iter()
        .map(|sign_in| (sign_in.identity, sign_in.version))
        .collect();
    assert_eq!(
        held,
        [
            ("claude-1".into(), "1.0".into()),
            ("claude-2".into(), "1.0".into())
        ]
    );
}

#[derive(Default)]
struct Provider {
    calls: Vec<String>,
    failure: Option<String>,
}

impl Endpoint for Provider {
    fn open(&mut self, address: &str, key: &SecretString) -> Result<(), String> {
        self.calls.push(address.to_owned());
        self.failure
            .clone()
            .map_or(Ok(()), |why| Err(format!("{why} {}", key.expose_secret())))
    }
}

#[test]
fn review_custom_endpoint() {
    let file = r#"{"name":"local","address":"https://models.example.invalid/v1"}"#;
    let discovered = EndpointProfile::from_file(file).unwrap();
    assert_eq!(
        discovered,
        EndpointProfile::at("local", "https://models.example.invalid/v1").unwrap()
    );
    for unsafe_address in ["http://models.example.invalid", "ftp://host", ""] {
        assert!(EndpointProfile::at("local", unsafe_address).is_err());
    }
    assert!(EndpointProfile::at("local", "http://127.0.0.1:8080").is_ok());

    let key = SecretString::from(KEY.to_owned());
    let reviewed = discovered.review();
    let mut provider = Provider::default();
    let changed = EndpointProfile::at("local", "https://elsewhere.example.invalid").unwrap();
    assert!(matches!(
        open_reviewed(&mut provider, &reviewed, &changed, &key),
        Err(EndpointError::Changed)
    ));
    assert_eq!(provider.calls, Vec::<String>::new());

    open_reviewed(&mut provider, &changed.review(), &changed, &key).unwrap();
    assert_eq!(provider.calls, ["https://elsewhere.example.invalid"]);

    provider.failure = Some("refused".into());
    let Err(EndpointError::Failed(reason)) =
        open_reviewed(&mut provider, &reviewed, &discovered, &key)
    else {
        unreachable!("the failure was swallowed");
    };
    let shown = reason.value().to_string();
    assert!(shown.contains("refused"));
    assert!(!shown.contains(KEY));
}

#[test]
fn refresh_model_slots() {
    let directory = TempDir::new().unwrap();
    let mut journal = Store::open(&directory.path().join("orbist.redb")).unwrap();
    let model = |name: &str, reasoning: Option<&str>, speed: Option<&str>| Model {
        name: name.into(),
        reasoning: reasoning.map(str::to_owned),
        speed: speed.map(str::to_owned),
    };
    let listing = [
        model("large", Some("high"), None),
        model("large", None, Some("fast")),
        model("small", None, None),
    ];
    for harness in Harness::ALL {
        refresh_models(&mut journal, harness, &listing).unwrap();
        assert!(matches!(
            select_model(
                &mut journal,
                "planner",
                harness,
                &model("ghost", None, None)
            ),
            Err(SlotError::Unlisted)
        ));
        select_model(&mut journal, "planner", harness, &listing[0]).unwrap();
        select_model(&mut journal, "quick", harness, &listing[1]).unwrap();
        assert_eq!(launch_model(&journal, "planner").unwrap(), listing[0]);

        refresh_models(&mut journal, harness, &listing[2..]).unwrap();
        for (slot, lost) in [("planner", "large high"), ("quick", "large fast")] {
            let refusal = launch_model(&journal, slot).unwrap_err();
            assert!(matches!(refusal, SlotError::Vanished(_)));
            assert!(refusal.to_string().contains(lost), "{refusal}");
        }
        refresh_models(&mut journal, harness, &listing).unwrap();
        assert!(launch_model(&journal, "planner").is_err());

        select_model(&mut journal, "planner", harness, &listing[2]).unwrap();
        assert_eq!(launch_model(&journal, "planner").unwrap(), listing[2]);
    }
    assert!(matches!(
        launch_model(&journal, "empty"),
        Err(SlotError::Unselected)
    ));
}

struct Reading(Option<Sample>);

impl QuotaReader for Reading {
    fn read(&self, _account: &str) -> Option<Sample> {
        self.0
    }
}

fn reading(window: u64, remaining: u64) -> Reading {
    Reading(Some(Sample { window, remaining }))
}

#[test]
fn refresh_unknown_quota() {
    let directory = TempDir::new().unwrap();
    let mut journal = Store::open(&directory.path().join("journal.redb")).unwrap();
    assert_eq!(allowance(&journal, "a").unwrap(), Allowance::Unknown);

    refresh_quota(&mut journal, &reading(1, 0), "empty").unwrap();
    refresh_quota(&mut journal, &reading(1, 30), "a").unwrap();
    assert_eq!(allowance(&journal, "empty").unwrap(), Allowance::Fresh(0));
    assert_eq!(allowance(&journal, "a").unwrap(), Allowance::Fresh(30));

    refresh_quota(&mut journal, &Reading(None), "a").unwrap();
    refresh_quota(&mut journal, &Reading(None), "b").unwrap();
    assert_eq!(allowance(&journal, "a").unwrap(), Allowance::Stale(30));
    assert_eq!(allowance(&journal, "b").unwrap(), Allowance::Unknown);
    spend(&mut journal, "a", "first", 10).unwrap();
    spend(&mut journal, "a", "first", 10).unwrap();
    assert_eq!(allowance(&journal, "a").unwrap(), Allowance::Stale(20));

    refresh_quota(&mut journal, &reading(2, 100), "a").unwrap();
    refresh_quota(&mut journal, &reading(1, 500), "a").unwrap();
    assert_eq!(allowance(&journal, "a").unwrap(), Allowance::Fresh(100));
    assert_eq!(allowance(&journal, "empty").unwrap(), Allowance::Fresh(0));
    assert_eq!(charges(&journal, "a").unwrap(), ["first"]);
}

#[test]
fn read_quota_pace_and_reset() {
    let scratch = tempfile::tempdir().unwrap();
    let mut journal = Store::open(&scratch.path().join("orbist.redb")).unwrap();
    let hour = 3_600_000;
    let reader = |remaining: u64| CommandReader {
        program: "sh".into(),
        arguments: vec![
            "-c".into(),
            format!(
                "echo '{{\"window\":1,\"remaining\":{remaining},\"limit\":1000,\"resets_at\":{}}}'",
                10 * hour
            ),
        ],
    };
    take_reading(&mut journal, &reader(900), "pro", 0).unwrap();
    take_reading(&mut journal, &reader(700), "pro", hour).unwrap();
    let now = standing(&journal, "pro", hour).unwrap();
    assert_eq!(now.allowance, Allowance::Fresh(700));
    assert_eq!(now.percent, Some(70));
    assert_eq!(now.pace_per_hour, Some(200));
    assert_eq!(now.resets_at, Some(10 * hour));
    assert_eq!(
        standing(&journal, "pro", 2 * hour).unwrap().allowance,
        Allowance::Stale(700)
    );
    let reset = standing(&journal, "pro", 11 * hour).unwrap();
    assert_eq!((reset.allowance, reset.percent), (Allowance::Unknown, None));
    let silent = CommandReader {
        program: "false".into(),
        arguments: Vec::new(),
    };
    take_reading(&mut journal, &silent, "pro", hour).unwrap();
    let failed = standing(&journal, "pro", hour).unwrap();
    assert_eq!(failed.allowance, Allowance::Stale(700));
    assert!(failed.failed);
    assert_eq!(failed.read_at, Some(hour));
    assert_eq!(failed.expected, None);
}

#[test]
fn expected_pace_as_of_failure_retention() {
    let scratch = tempfile::tempdir().unwrap();
    let mut journal = Store::open(&scratch.path().join("orbist.redb")).unwrap();
    let hour = 3_600_000_u64;
    let window_ms = 5 * hour;
    let resets_at = 10 * hour;

    assert_eq!(quota_as_of(&journal).unwrap(), None);
    let unknown = standing(&journal, "fresh-unknown", 6 * hour).unwrap();
    assert_eq!(unknown.allowance, Allowance::Unknown);
    assert_eq!(unknown.percent, None);
    assert_eq!(unknown.expected, None);
    assert_eq!(unknown.read_at, None);
    assert!(!unknown.failed);

    apply_reading(&mut journal, "fresh-unknown", Err("timeout"), 6 * hour).unwrap();
    let still_unknown = standing(&journal, "fresh-unknown", 6 * hour).unwrap();
    assert_eq!(still_unknown.allowance, Allowance::Unknown);
    assert_eq!(still_unknown.percent, None);
    assert_eq!(still_unknown.read_at, None);
    assert!(still_unknown.failed);

    apply_reading(
        &mut journal,
        "codex-1",
        Ok(Some(QuotaReading {
            window: 100,
            remaining: 60,
            limit: Some(100),
            resets_at: Some(resets_at),
            window_ms: Some(window_ms),
            percentage: true,
        })),
        7 * hour,
    )
    .unwrap();
    let at_two_hours = standing(&journal, "codex-1", 7 * hour).unwrap();
    assert_eq!(at_two_hours.allowance, Allowance::Fresh(60));
    assert_eq!(at_two_hours.percent, Some(60));
    assert_eq!(at_two_hours.expected, Some(40));
    assert_eq!(at_two_hours.read_at, Some(7 * hour));
    assert!(!at_two_hours.failed);
    assert_eq!(quota_as_of(&journal).unwrap(), Some(7 * hour));

    apply_reading(
        &mut journal,
        "codex-1",
        Ok(Some(QuotaReading {
            window: 100,
            remaining: 90,
            limit: Some(100),
            resets_at: Some(resets_at),
            window_ms: Some(window_ms),
            percentage: true,
        })),
        7 * hour + 60_000,
    )
    .unwrap();
    assert_eq!(
        standing(&journal, "codex-1", 7 * hour + 60_000)
            .unwrap()
            .allowance,
        Allowance::Fresh(60)
    );

    apply_reading(&mut journal, "codex-1", Err("offline"), 7 * hour + 120_000).unwrap();
    let retained = standing(&journal, "codex-1", 7 * hour + 120_000).unwrap();
    assert_eq!(retained.allowance, Allowance::Stale(60));
    assert_eq!(retained.read_at, Some(7 * hour + 60_000));
    assert!(retained.failed);

    let after_reset = standing(&journal, "codex-1", resets_at).unwrap();
    assert_eq!(after_reset.allowance, Allowance::Unknown);
    assert_eq!(after_reset.percent, None);
    assert_eq!(after_reset.expected, None);
}

#[test]
fn legacy_ledger_has_no_invented_pace() {
    use orbist_fleet::Durable;
    use orbist_store::{Change, Record, Scope};
    let scratch = tempfile::tempdir().unwrap();
    let mut journal = Store::open(&scratch.path().join("orbist.redb")).unwrap();
    let hour = 3_600_000_u64;
    let resets_at = 10 * hour;
    let legacy = serde_json::json!({
        "sample": { "window": 1, "remaining": 50 },
        "fresh": true,
        "charges": [],
        "meter": {
            "limit": 100,
            "resets_at": resets_at,
            "read_at": 6 * hour,
            "first_at": 5 * hour,
            "first_remaining": 80
        }
    });
    journal
        .record(&[Change::Put(Record {
            scope: Scope::Engine,
            key: "quota/legacy".into(),
            updated_at: 0,
            value: legacy,
        })])
        .unwrap();
    let from_legacy = standing(&journal, "legacy", 6 * hour).unwrap();
    assert_eq!(from_legacy.allowance, Allowance::Fresh(50));
    assert_eq!(from_legacy.expected, None);
    assert_eq!(from_legacy.read_at, Some(6 * hour));
    assert!(!from_legacy.failed);
}

#[cfg(unix)]
#[test]
fn production_harness_quota_and_model_readers() {
    use std::{fs, os::unix::fs::PermissionsExt, time::Duration};

    let root = TempDir::new().unwrap();
    let bin = root.path().join("bin");
    let data = root.path().join("data");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(data.join("logins").join("codex-1")).unwrap();
    fs::create_dir_all(data.join("logins").join("agy-1").join(".gemini")).unwrap();
    fs::create_dir_all(data.join("logins").join("claude-1")).unwrap();

    let install = |name: &str, body: &str| {
        let path = bin.join(name);
        fs::write(&path, body).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    };

    install_quota_programs(&install);

    let programs = Programs::confined(&bin, root.path());
    let mut journal = Store::open(&data.join("orbist.redb")).unwrap();
    let now = 2_000_000_000_000_u64 - 2 * 3_600_000;

    let codex_reader = HarnessQuotaReader::new(Harness::Codex, data.clone(), programs.clone());
    let codex_snap = codex_reader.read_snapshot("codex-1", true).unwrap();
    let codex_reading = codex_snap.reading.unwrap();
    assert_eq!(codex_reading.remaining, 65);
    assert_eq!(codex_reading.limit, Some(100));
    assert_eq!(codex_reading.window_ms, Some(300 * 60_000));
    assert_eq!(codex_reading.resets_at, Some(2_000_000_000_000));
    assert_eq!(codex_snap.models.len(), 2);
    assert!(codex_reader.read("codex-1").is_some());
    apply_reading(&mut journal, "codex-1", Ok(codex_snap.reading), now).unwrap();
    let codex_standing = standing(&journal, "codex-1", now).unwrap();
    assert_eq!(codex_standing.allowance, Allowance::Fresh(65));
    assert_eq!(codex_standing.percent, Some(65));
    assert_eq!(codex_standing.expected, Some(60));
    assert_eq!(codex_standing.read_at, Some(now));
    assert!(!codex_standing.failed);
    spend(&mut journal, "codex-1", "tokens", 900).unwrap();
    assert_eq!(
        standing(&journal, "codex-1", now).unwrap().percent,
        Some(65)
    );

    let agy_reader = HarnessQuotaReader::new(Harness::Antigravity, data.clone(), programs.clone());
    let agy_snap = agy_reader.read_snapshot("agy-1", true).unwrap();
    assert_eq!(agy_snap.reading.unwrap().remaining, 80);
    assert_eq!(agy_snap.models.len(), 2);

    let claude_reader = HarnessQuotaReader::new(Harness::Claude, data.clone(), programs.clone());
    let claude_snap = claude_reader.read_snapshot("claude-1", true).unwrap();
    assert_eq!(claude_snap.reading.unwrap().remaining, 75);
    assert_eq!(claude_snap.reading.unwrap().window_ms, Some(5 * 3_600_000));
    assert_eq!(claude_snap.models.len(), 1);

    fs::write(data.join("logins").join("claude-1").join("mode-empty"), "").unwrap();
    let empty_snap = claude_reader.read_snapshot("claude-1", false).unwrap();
    assert_eq!(empty_snap.reading, None);
    apply_reading(
        &mut journal,
        "claude-unmeasured",
        Ok(empty_snap.reading),
        now,
    )
    .unwrap();
    assert_eq!(
        standing(&journal, "claude-unmeasured", now)
            .unwrap()
            .allowance,
        Allowance::Unknown
    );

    fs::write(
        data.join("logins").join("claude-1").join("mode-logged-out"),
        "",
    )
    .unwrap();
    fs::remove_file(data.join("logins").join("claude-1").join("mode-empty")).unwrap();
    assert!(claude_reader.read_snapshot("claude-1", false).is_err());

    install("claude", "#!/bin/sh\nsleep 2\n");
    let timed = claude_reader.with_timeout(Duration::from_millis(80));
    assert!(timed.read_snapshot("claude-1", false).is_err());
}

#[test]
fn account_methods_masking_and_legacy_version_compatibility() {
    let directory = TempDir::new().unwrap();
    let mut journal = Store::open(&directory.path().join("orbist.redb")).unwrap();
    let scrubber = Scrubber::new([SecretString::from(KEY.to_owned())]).unwrap();

    let mut key_host = host(
        &[Method::Key, Method::CustomEndpoint],
        Authentication::Identity("team-key".into()),
    );
    let key_sign_in = connect(
        &mut journal,
        &mut key_host,
        &scrubber,
        Harness::Codex,
        Method::Key,
    )
    .unwrap();
    assert_eq!(key_sign_in.method, Method::Key);

    let mut endpoint_host = host(
        &[Method::CustomEndpoint],
        Authentication::Identity("https://user:secret@models.example.invalid/v1".into()),
    );
    let endpoint_sign_in = connect(
        &mut journal,
        &mut endpoint_host,
        &scrubber,
        Harness::Pi,
        Method::CustomEndpoint,
    )
    .unwrap();
    assert_eq!(endpoint_sign_in.method, Method::CustomEndpoint);
    assert!(
        !mask_account_label(endpoint_sign_in.method, &endpoint_sign_in.identity).contains("secret")
    );

    let mut leaked_host = host(
        &[Method::Key],
        Authentication::Identity(format!("prod-{KEY}")),
    );
    let leaked_sign_in = connect(
        &mut journal,
        &mut leaked_host,
        &scrubber,
        Harness::Claude,
        Method::Key,
    )
    .unwrap();
    assert!(!mask_account_label(leaked_sign_in.method, &leaked_sign_in.identity).contains(KEY));

    assert!(mask_account_label(Method::Key, KEY).starts_with("•••• "));
    assert_ne!(
        mask_account_label(Method::Key, "team-key"),
        mask_account_label(Method::Key, KEY)
    );
    assert_eq!(mask_account_label(Method::Key, "   "), "[masked]");
    assert_eq!(
        mask_account_label(Method::Subscription, "Claude-team"),
        "Claude-team"
    );
    assert!(!mask_account_label(Method::Subscription, KEY).contains(KEY));
    assert_eq!(
        mask_account_label(
            Method::CustomEndpoint,
            "https://user:secret@models.example.invalid/v1"
        ),
        "https://[masked]@models.example.invalid/v1"
    );

    let legacy: SignIn = serde_json::from_str(
        r#"{"harness":"Claude","method":"Subscription","identity":"legacy-1"}"#,
    )
    .unwrap();
    assert_eq!(legacy.version, "");
    assert_eq!(normalize_cli_version(&legacy.version), None);
    assert_eq!(normalize_cli_version("   "), None);
    assert_eq!(normalize_cli_version("unknown"), None);
    assert_eq!(normalize_cli_version("Unknown"), None);
    assert_eq!(normalize_cli_version(" 2.1.0 "), Some("2.1.0".to_owned()));
}

#[cfg(unix)]
#[test]
fn failed_version_probe_is_retried_until_it_succeeds() {
    use std::os::unix::fs::PermissionsExt;

    use orbist_engine::execution::{Programs, probe_harness_version};

    let temp = TempDir::new().unwrap();
    let bin = temp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let marker = temp.path().join("flaky-once");
    let script = bin.join("codex");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nif [ ! -f '{}' ]; then\n  : > '{}'\n  exit 1\nfi\necho 'codex 2.4.0'\n",
            marker.display(),
            marker.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let programs = Programs::confined(&bin, temp.path());
    assert_eq!(probe_harness_version(&programs, Harness::Codex), None);
    assert_eq!(
        probe_harness_version(&programs, Harness::Codex),
        Some("codex 2.4.0".to_owned())
    );
}

#[cfg(unix)]
fn install_quota_programs(install: &impl Fn(&str, &str)) {
    install(
        "codex",
        r#"#!/bin/sh
if [ -z "$CODEX_HOME" ]; then exit 2; fi
while IFS= read -r line; do
  case "$line" in
    *'"initialize"'*)
      printf '{"id":1,"result":{"serverInfo":{"name":"codex"}}}\n'
      ;;
    *'"account/rateLimits/read"'*)
      printf '{"id":2,"result":{"rateLimits":{"limitId":"codex","primary":{"usedPercent":35,"windowDurationMins":300,"resetsAt":2000000000}}}}\n'
      ;;
    *'"model/list"'*)
      printf '{"id":3,"result":{"data":[{"id":"gpt-5.4"},{"id":"o3"}]}}\n'
      exit 0
      ;;
  esac
done
"#,
    );

    install(
        "agy",
        r#"#!/bin/sh
if [ "$AGY_CLI_FORCE_FILE_TOKEN_STORAGE" != "1" ]; then exit 3; fi
case "$*" in
  *--gemini_dir*) ;;
  *) exit 4 ;;
esac
while IFS= read -r line; do
  case "$line" in
    *'"initialize"'*)
      printf '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}\n'
      ;;
    *'"session/new"'*)
      printf '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1","models":{"currentModelId":"gemini-3","availableModels":[{"modelId":"gemini-3"},{"modelId":"gemini-3-flash"}]},"_meta":{"antigravity":{"quota":{"remainingPercent":80,"windowDurationMins":300,"resetsAt":2000000000}}}}}\n'
      exit 0
      ;;
  esac
done
"#,
    );

    install(
        "claude",
        r#"#!/bin/sh
if [ -z "$CLAUDE_CONFIG_DIR" ]; then exit 5; fi
if [ -f "$CLAUDE_CONFIG_DIR/mode-empty" ]; then
  printf '{"loggedIn":true,"email":"a@example.com"}\n'
elif [ -f "$CLAUDE_CONFIG_DIR/mode-logged-out" ]; then
  printf '{"loggedIn":false}\n'
else
  printf '{"loggedIn":true,"five_hour":{"utilization":25,"resets_at":2000000000},"models":[{"id":"claude-sonnet-4-6"}]}\n'
fi
"#,
    );
}
