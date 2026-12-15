use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

use orbist_engine::inventory::{
    CommitOutcome, ConsentId, DeviceId, GitInventory, InventoryChange, InventoryError,
    InventoryMemory, ItemId, MachineScanner, Platform, PushOptIn, RawChange, RawPackage,
    RawResources, RemoteDestination, RemoteKind, SanitizedValue, ScanConsent, ScanMode, Scope,
    SimulatedAdapter, VaultCatalog,
};
use secrecy::SecretString;
use tempfile::TempDir;

type Test = Result<(), Box<dyn std::error::Error>>;

fn run_git(dir: &Path, args: &[&str]) -> Result<String, Box<dyn std::error::Error>> {
    let output = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Orbist Test")
        .env("GIT_AUTHOR_EMAIL", "test@orbist.local")
        .env("GIT_COMMITTER_NAME", "Orbist Test")
        .env("GIT_COMMITTER_EMAIL", "test@orbist.local")
        .output()?;
    if !output.status.success() {
        return Err(format!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

fn fixture_adapter(platform: Platform) -> SimulatedAdapter {
    let manager = match platform {
        Platform::MacOs => "homebrew",
        Platform::Linux => "apt",
        Platform::Windows => "winget",
    };
    let os_name = match platform {
        Platform::MacOs => "macos",
        Platform::Linux => "linux",
        Platform::Windows => "windows",
    };
    let mut variables = BTreeMap::new();
    variables.insert("EDITOR".to_owned(), "nvim".to_owned());
    variables.insert("LANG".to_owned(), "en_US.UTF-8".to_owned());

    let mut dotfiles = BTreeMap::new();
    dotfiles.insert(
        ".gitconfig".to_owned(),
        "[user]\nname = Ada Lovelace\n[init]\ndefaultBranch = main\n".to_owned(),
    );

    let packages = vec![
        RawPackage {
            manager: manager.to_owned(),
            name: "ripgrep".to_owned(),
            version: "14.1.0".to_owned(),
        },
        RawPackage {
            manager: manager.to_owned(),
            name: "git".to_owned(),
            version: "2.47.0".to_owned(),
        },
    ];

    let resources = RawResources {
        os: os_name.to_owned(),
        arch: "x86_64".to_owned(),
        cpu_cores: 8,
        memory_mb: 16384,
        disk_free_mb: 120000,
    };

    SimulatedAdapter::new(platform, variables, dotfiles, packages, resources)
}

#[test]
fn scan_consent() -> Test {
    for platform in [Platform::MacOs, Platform::Linux, Platform::Windows] {
        let mut adapter = fixture_adapter(platform);
        let device = DeviceId::new(format!("dev-{platform:?}").to_lowercase())?;
        let mut scanner = MachineScanner::new(device.clone(), VaultCatalog::default());

        assert_eq!(
            scanner.scan_once(&mut adapter),
            Err(InventoryError::ConsentRequired)
        );
        assert_eq!(adapter.total_reads(), 0);
        assert!(!scanner.is_watching());

        let mut partial_scopes = BTreeSet::new();
        partial_scopes.insert(Scope::Packages);
        scanner.set_consent(ScanConsent::new(
            ConsentId::new("consent-manual")?,
            device.clone(),
            ScanMode::Once,
            partial_scopes,
        ));
        let manual_partial = scanner.scan_once(&mut adapter)?;
        assert_eq!(adapter.variable_reads(), 0);
        assert_eq!(adapter.dotfile_reads(), 0);
        assert_eq!(adapter.resource_reads(), 0);
        assert_eq!(adapter.package_reads(), 1);
        assert!(!manual_partial.upserted.is_empty());

        let all_scopes = Scope::ALL.into_iter().collect::<BTreeSet<_>>();
        scanner.set_consent(ScanConsent::new(
            ConsentId::new("consent-continuous")?,
            device.clone(),
            ScanMode::Continuous,
            all_scopes.clone(),
        ));
        let baseline = scanner.start_continuous(&mut adapter)?;
        assert!(scanner.is_watching());

        let mut continuous_memory = InventoryMemory::new(device.clone());
        continuous_memory.apply_delta(&baseline)?;

        let manager = match platform {
            Platform::MacOs => "homebrew",
            Platform::Linux => "apt",
            Platform::Windows => "winget",
        };
        adapter.set_package(RawPackage {
            manager: manager.to_owned(),
            name: "ripgrep".to_owned(),
            version: "14.1.1".to_owned(),
        });
        let incremental = scanner
            .poll_incremental(&mut adapter)?
            .ok_or("expected incremental delta after package update")?;
        continuous_memory.apply_delta(&incremental)?;

        let mut manual_scanner = MachineScanner::new(device.clone(), VaultCatalog::default());
        manual_scanner.set_consent(ScanConsent::new(
            ConsentId::new("consent-verify")?,
            device.clone(),
            ScanMode::Once,
            all_scopes,
        ));
        let manual_full = manual_scanner.scan_once(&mut adapter)?;
        let mut manual_memory = InventoryMemory::new(device);
        manual_memory.apply_delta(&manual_full)?;

        let continuous_values: BTreeMap<_, _> = continuous_memory
            .inspect()
            .items
            .into_iter()
            .map(|(k, v)| (k, v.value))
            .collect();
        let manual_values: BTreeMap<_, _> = manual_memory
            .inspect()
            .items
            .into_iter()
            .map(|(k, v)| (k, v.value))
            .collect();
        assert_eq!(continuous_values, manual_values);
    }
    Ok(())
}

#[test]
fn stop_scan() -> Test {
    let dir = TempDir::new()?;
    let repo = GitInventory::init_local(dir.path(), "inventory")?;
    let device = DeviceId::new("dev-stop")?;
    let mut adapter = fixture_adapter(Platform::Linux);
    let mut scanner = MachineScanner::new(device.clone(), VaultCatalog::default());
    let scopes = Scope::ALL.into_iter().collect::<BTreeSet<_>>();

    scanner.set_consent(ScanConsent::new(
        ConsentId::new("consent-watch")?,
        device.clone(),
        ScanMode::Continuous,
        scopes,
    ));
    let baseline = scanner.start_continuous(&mut adapter)?;
    let mut memory = InventoryMemory::new(device.clone());
    memory.apply_delta(&baseline)?;
    let base_commit = match repo.commit_view(&memory.inspect(), None, "baseline inventory")? {
        CommitOutcome::Committed(id) => id,
        CommitOutcome::Unchanged(_) => return Err("expected initial commit".into()),
    };

    adapter.queue_change(RawChange::DotfileUpdated {
        path: ".gitconfig".to_owned(),
        content: "[user]\nname = Pending Change\n".to_owned(),
    });
    let staged = scanner.stage_incremental(&mut adapter)?;
    assert!(staged > 0);
    assert!(scanner.pending_count() > 0);

    let reads_before_withdraw = adapter.total_reads();
    let discarded = scanner.withdraw_consent();
    assert!(discarded > 0);
    assert_eq!(scanner.pending_count(), 0);
    assert!(!scanner.is_watching());

    adapter.set_dotfile(
        ".gitconfig".to_owned(),
        "[user]\nname = Post Withdraw Mutation\n".to_owned(),
    );
    adapter.queue_change(RawChange::PackageUpdated(RawPackage {
        manager: "apt".to_owned(),
        name: "fd".to_owned(),
        version: "9.0.0".to_owned(),
    }));

    assert_eq!(
        scanner.poll_incremental(&mut adapter),
        Err(InventoryError::ConsentRequired)
    );
    assert_eq!(
        scanner.flush_pending(),
        Err(InventoryError::ConsentRequired)
    );
    assert_eq!(
        scanner.scan_once(&mut adapter),
        Err(InventoryError::ConsentRequired)
    );
    assert_eq!(adapter.total_reads(), reads_before_withdraw);
    assert_eq!(repo.head_commit()?, Some(base_commit));
    Ok(())
}

#[test]
fn sanitized_history() -> Test {
    let dir = TempDir::new()?;
    let repo = GitInventory::init_local(dir.path(), "inventory")?;
    let device = DeviceId::new("dev-sanitized")?;

    let planted_direct = "sk-live-canary-99112233";
    let planted_nested = "ghp_nestedCanarySecret1234567890";
    let planted_url_pass = "s3cr3tUrlP4ssw0rd";
    let planted_multiline = "-----BEGIN OPENSSH PRIVATE KEY-----\nMIIEpAIBAAKCAQEAcanarykeyline1\nMIIEpAIBAAKCAQEAcanarykeyline2\n-----END OPENSSH PRIVATE KEY-----";
    let planted_b64_raw = "token=canary-base64-secret-value";
    let planted_b64 = "dG9rZW49Y2FuYXJ5LWJhc2U2NC1zZWNyZXQtdmFsdWU=";
    let planted_hex = "70617373776f72643d63616e6172792d686578";
    let planted_pct = "https%3A%2F%2Fadmin%3As3cr3tUrlP4ssw0rd%40git.internal%2Frepo.git";

    let mut vault = VaultCatalog::default();
    vault.register(
        "vault://github/pat",
        SecretString::from(planted_nested.to_owned()),
    );
    vault.register(
        "vault://openai/key",
        SecretString::from(planted_direct.to_owned()),
    );

    let mut variables = BTreeMap::new();
    variables.insert("EDITOR".to_owned(), "nvim".to_owned());
    variables.insert("OPENAI_API_KEY".to_owned(), planted_direct.to_owned());
    variables.insert("GITHUB_TOKEN".to_owned(), planted_nested.to_owned());
    variables.insert("UNLISTED_CUSTOM".to_owned(), "should-not-appear".to_owned());
    variables.insert(
        "CARGO_HOME".to_owned(),
        format!("https://bot:{planted_url_pass}@proxy.internal/cargo"),
    );
    variables.insert("LANG".to_owned(), planted_b64.to_owned());
    variables.insert("TZ".to_owned(), planted_hex.to_owned());
    variables.insert("TERM".to_owned(), planted_pct.to_owned());

    let mut dotfiles = BTreeMap::new();
    dotfiles.insert(
        ".gitconfig".to_owned(),
        format!(
            "[user]\nname = Grace Hopper\n[init]\ndefaultBranch = main\n[url \"https://user:{planted_url_pass}@github.com/\"]\ninsteadOf = git@github.com:\n[credential]\nhelper = store\n"
        ),
    );
    dotfiles.insert(
        "settings.json".to_owned(),
        serde_json::json!({
            "theme": "quiet",
            "nested": {
                "token": planted_nested,
                "pem": planted_multiline,
                "b64": planted_b64,
                "safe": "enabled"
            }
        })
        .to_string(),
    );
    dotfiles.insert(
        "ambiguous.sh".to_owned(),
        "if [ -f ~/.local ]; then eval \"$RANDOM_STUFF\"; fi\n".to_owned(),
    );
    dotfiles.insert(
        ".zsh_history".to_owned(),
        format!(": 1700000000:0;export TOKEN={planted_direct}\n"),
    );

    let packages = vec![RawPackage {
        manager: "apt".to_owned(),
        name: "git".to_owned(),
        version: "2.47.0".to_owned(),
    }];
    let resources = RawResources {
        os: "linux".to_owned(),
        arch: "x86_64".to_owned(),
        cpu_cores: 4,
        memory_mb: 8192,
        disk_free_mb: 64000,
    };

    let mut adapter = SimulatedAdapter::new(
        Platform::Linux,
        variables,
        dotfiles,
        packages,
        resources,
    );
    let mut scanner = MachineScanner::new(device.clone(), vault.clone());
    scanner.set_consent(ScanConsent::new(
        ConsentId::new("consent-sanitize")?,
        device.clone(),
        ScanMode::Once,
        Scope::ALL.into_iter().collect(),
    ));

    let delta = scanner.scan_once(&mut adapter)?;
    let mut memory = InventoryMemory::new(device.clone());
    memory.apply_delta(&delta)?;
    let view = memory.inspect();

    assert_eq!(
        view.items
            .get(&ItemId::new(Scope::Variables, "EDITOR"))
            .map(|i| &i.value),
        Some(&SanitizedValue::Text("nvim".to_owned()))
    );
    assert_eq!(
        view.items
            .get(&ItemId::new(Scope::Variables, "OPENAI_API_KEY"))
            .map(|i| &i.value),
        Some(&SanitizedValue::VaultRef("vault://openai/key".to_owned()))
    );
    assert_eq!(
        view.items
            .get(&ItemId::new(Scope::Variables, "GITHUB_TOKEN"))
            .map(|i| &i.value),
        Some(&SanitizedValue::VaultRef("vault://github/pat".to_owned()))
    );
    assert!(!view.items.contains_key(&ItemId::new(Scope::Variables, "UNLISTED_CUSTOM")));
    assert!(!view.items.contains_key(&ItemId::new(Scope::Variables, "CARGO_HOME")));
    assert!(!view.items.contains_key(&ItemId::new(Scope::Dotfiles, "ambiguous.sh")));
    assert!(!view.items.contains_key(&ItemId::new(Scope::Dotfiles, ".zsh_history")));
    assert!(view.omitted.iter().any(|entry| entry.key == "ambiguous.sh"));
    assert!(view.omitted.iter().any(|entry| entry.key == ".zsh_history"));

    let outcome = repo.commit_view_with_vault(
        &view,
        &vault,
        None,
        &format!("inventory sync {planted_direct}"),
    )?;
    assert!(matches!(outcome, CommitOutcome::Committed(_)));

    let all_objects = run_git(dir.path(), &["rev-list", "--all", "--objects"])?;
    let mut corpus = run_git(dir.path(), &["log", "--all", "--format=%B"])?;
    for line in all_objects.lines() {
        if let Some(oid) = line.split_whitespace().next() {
            let content = run_git(dir.path(), &["cat-file", "-p", oid])?;
            corpus.push('\n');
            corpus.push_str(&content);
        }
    }

    for secret in [
        planted_direct,
        planted_nested,
        planted_url_pass,
        "BEGIN OPENSSH PRIVATE KEY",
        "canarykeyline1",
        planted_b64,
        planted_b64_raw,
        planted_hex,
        "canary-hex",
        planted_pct,
        "should-not-appear",
    ] {
        assert!(
            !corpus.contains(secret),
            "leaked forbidden content {secret} in git objects or messages"
        );
    }
    assert!(corpus.contains("vault://github/pat"));
    assert!(corpus.contains("vault://openai/key"));
    Ok(())
}

#[test]
fn preserve_repository() -> Test {
    let dir = TempDir::new()?;
    run_git(dir.path(), &["init", "-b", "main"])?;
    std::fs::write(dir.path().join("README.md"), "# Agent Home\n")?;
    std::fs::create_dir_all(dir.path().join("skills"))?;
    std::fs::write(dir.path().join("skills/notes.md"), "existing convention\n")?;
    run_git(dir.path(), &["add", "."])?;
    run_git(dir.path(), &["commit", "-m", "initial agent home"])?;
    let initial_head = run_git(dir.path(), &["rev-parse", "HEAD"])?;

    std::fs::write(dir.path().join("staged_unrelated.txt"), "staged work\n")?;
    run_git(dir.path(), &["add", "staged_unrelated.txt"])?;
    std::fs::write(
        dir.path().join("README.md"),
        "# Agent Home\nunstaged user edit\n",
    )?;

    let repo = GitInventory::open_existing(dir.path(), "machines")?;
    let device = DeviceId::new("workstation-1")?;
    let mut adapter = fixture_adapter(Platform::MacOs);
    let mut scanner = MachineScanner::new(device.clone(), VaultCatalog::default());
    scanner.set_consent(ScanConsent::new(
        ConsentId::new("consent-repo")?,
        device.clone(),
        ScanMode::Once,
        Scope::ALL.into_iter().collect(),
    ));
    let delta = scanner.scan_once(&mut adapter)?;
    let mut memory = InventoryMemory::new(device);
    memory.apply_delta(&delta)?;

    let first_commit = match repo.commit_view(
        &memory.inspect(),
        Some(initial_head.as_str()),
        "update sanitized inventory",
    )? {
        CommitOutcome::Committed(id) => id,
        CommitOutcome::Unchanged(_) => return Err("expected first scoped commit".into()),
    };

    let commit_count: usize = run_git(dir.path(), &["rev-list", "--count", "HEAD"])?.parse()?;
    assert_eq!(commit_count, 2);

    let changed_in_commit = run_git(
        dir.path(),
        &["diff-tree", "--no-commit-id", "--name-only", "-r", first_commit.as_str()],
    )?;
    assert_eq!(changed_in_commit, "machines/workstation-1.json");

    let cached_diff = run_git(dir.path(), &["diff", "--cached", "--name-status"])?;
    assert_eq!(cached_diff, "A\tstaged_unrelated.txt");

    let unstaged_diff = run_git(dir.path(), &["diff", "--name-status"])?;
    assert_eq!(unstaged_diff, "M\tREADME.md");

    assert_eq!(
        std::fs::read_to_string(dir.path().join("skills/notes.md"))?,
        "existing convention\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("README.md"))?,
        "# Agent Home\nunstaged user edit\n"
    );

    let rescan_delta = scanner.scan_once(&mut adapter)?;
    memory.apply_delta(&rescan_delta)?;
    let second_outcome = repo.commit_view(
        &memory.inspect(),
        Some(first_commit.as_str()),
        "rescan unchanged",
    )?;
    assert_eq!(second_outcome, CommitOutcome::Unchanged(first_commit));
    let commit_count_after: usize =
        run_git(dir.path(), &["rev-list", "--count", "HEAD"])?.parse()?;
    assert_eq!(commit_count_after, 2);
    Ok(())
}

#[test]
fn push_consent() -> Test {
    let local_dir = TempDir::new()?;
    let private_gh_remote = TempDir::new()?;
    let switched_remote = TempDir::new()?;
    let peer_clone = TempDir::new()?;

    run_git(private_gh_remote.path(), &["init", "--bare", "-b", "main"])?;
    run_git(switched_remote.path(), &["init", "--bare", "-b", "main"])?;

    let repo = GitInventory::init_local(local_dir.path(), "inventory")?;
    let gh_url = private_gh_remote.path().to_string_lossy().into_owned();
    let switched_url = switched_remote.path().to_string_lossy().into_owned();
    run_git(local_dir.path(), &["remote", "add", "origin", &gh_url])?;

    let device = DeviceId::new("dev-push")?;
    let mut adapter = fixture_adapter(Platform::Linux);
    let mut scanner = MachineScanner::new(device.clone(), VaultCatalog::default());
    scanner.set_consent(ScanConsent::new(
        ConsentId::new("consent-push-scan")?,
        device.clone(),
        ScanMode::Once,
        Scope::ALL.into_iter().collect(),
    ));
    let delta = scanner.scan_once(&mut adapter)?;
    let mut memory = InventoryMemory::new(device);
    memory.apply_delta(&delta)?;

    let head = match repo.commit_view(&memory.inspect(), None, "initial sanitized inventory")? {
        CommitOutcome::Committed(id) => id,
        CommitOutcome::Unchanged(_) => return Err("expected initial commit".into()),
    };

    assert!(
        run_git(private_gh_remote.path(), &["rev-list", "--all"])?.is_empty(),
        "commit must not implicitly push"
    );

    let destination = RemoteDestination {
        name: "origin".to_owned(),
        url: gh_url.clone(),
        branch: "main".to_owned(),
        kind: RemoteKind::PrivateGitHub,
        is_private: true,
    };
    let review = repo.review_outgoing(&destination, &VaultCatalog::default())?;
    assert_eq!(review.head, head);
    assert_eq!(review.commits.len(), 1);

    let denied_opt_in = PushOptIn {
        destination: destination.clone(),
        reviewed_head: head.clone(),
        approved: false,
    };
    assert_eq!(
        repo.push_guarded(&denied_opt_in, &VaultCatalog::default()),
        Err(InventoryError::PushDenied)
    );
    assert!(run_git(private_gh_remote.path(), &["rev-list", "--all"])?.is_empty());

    let approved_opt_in = PushOptIn {
        destination: destination.clone(),
        reviewed_head: head.clone(),
        approved: true,
    };
    run_git(
        local_dir.path(),
        &["remote", "set-url", "origin", &switched_url],
    )?;
    assert!(matches!(
        repo.push_guarded(&approved_opt_in, &VaultCatalog::default()),
        Err(InventoryError::RemoteChanged { .. })
    ));
    assert!(run_git(switched_remote.path(), &["rev-list", "--all"])?.is_empty());
    assert_eq!(repo.head_commit()?, Some(head.clone()));

    let reauthorized_destination = RemoteDestination {
        name: "origin".to_owned(),
        url: switched_url.clone(),
        branch: "main".to_owned(),
        kind: RemoteKind::ExistingPrivate,
        is_private: true,
    };
    let reauthorized_opt_in = PushOptIn {
        destination: reauthorized_destination.clone(),
        reviewed_head: head.clone(),
        approved: true,
    };
    repo.push_guarded(&reauthorized_opt_in, &VaultCatalog::default())?;
    assert_eq!(
        run_git(switched_remote.path(), &["rev-parse", "refs/heads/main"])?,
        head.as_str()
    );

    run_git(
        peer_clone.path(),
        &["clone", &switched_url, "."],
    )?;
    std::fs::write(peer_clone.path().join("other.txt"), "divergent peer\n")?;
    run_git(peer_clone.path(), &["add", "other.txt"])?;
    run_git(peer_clone.path(), &["commit", "-m", "remote divergence"])?;
    run_git(peer_clone.path(), &["push", "origin", "main"])?;
    let remote_head = run_git(switched_remote.path(), &["rev-parse", "refs/heads/main"])?;

    adapter.set_package(RawPackage {
        manager: "apt".to_owned(),
        name: "ripgrep".to_owned(),
        version: "14.2.0".to_owned(),
    });
    let next_delta = scanner.scan_once(&mut adapter)?;
    memory.apply_delta(&next_delta)?;
    let local_next = match repo.commit_view(
        &memory.inspect(),
        Some(head.as_str()),
        "local package update",
    )? {
        CommitOutcome::Committed(id) => id,
        CommitOutcome::Unchanged(_) => return Err("expected second local commit".into()),
    };

    let next_opt_in = PushOptIn {
        destination: reauthorized_destination,
        reviewed_head: local_next.clone(),
        approved: true,
    };
    assert_eq!(
        repo.push_guarded(&next_opt_in, &VaultCatalog::default()),
        Err(InventoryError::NonFastForward)
    );
    assert_eq!(repo.head_commit()?, Some(local_next));
    assert_eq!(
        run_git(switched_remote.path(), &["rev-parse", "refs/heads/main"])?,
        remote_head
    );
    Ok(())
}

#[test]
fn memory_inspect_correct_forget_tombstones() -> Test {
    let device = DeviceId::new("dev-memory")?;
    let mut adapter = fixture_adapter(Platform::MacOs);
    let mut scanner = MachineScanner::new(device.clone(), VaultCatalog::default());
    scanner.set_consent(ScanConsent::new(
        ConsentId::new("consent-mem")?,
        device.clone(),
        ScanMode::Once,
        Scope::ALL.into_iter().collect(),
    ));
    let delta = scanner.scan_once(&mut adapter)?;
    let mut memory = InventoryMemory::new(device);
    memory.apply_delta(&delta)?;
    memory.record_commit();

    let editor_id = ItemId::new(Scope::Variables, "EDITOR");
    memory.apply_change(InventoryChange::Correct(
        editor_id.clone(),
        SanitizedValue::Text("hx".to_owned()),
    ))?;
    assert_eq!(
        memory.inspect().items.get(&editor_id).map(|i| &i.value),
        Some(&SanitizedValue::Text("hx".to_owned()))
    );

    let pkg_id = ItemId::new(Scope::Packages, "homebrew:git");
    memory.apply_change(InventoryChange::Forget(pkg_id.clone()))?;
    let view = memory.inspect();
    assert!(!view.items.contains_key(&pkg_id));
    assert!(view.tombstones.contains_key(&pkg_id));
    assert!(view.retention.retained_commits > 0);
    assert!(!view.retention.explanation.is_empty());

    let stale_rescan = scanner.scan_once(&mut adapter)?;
    memory.apply_delta(&stale_rescan)?;
    let after_rescan = memory.inspect();
    assert!(!after_rescan.items.contains_key(&pkg_id));
    assert_eq!(
        after_rescan.items.get(&editor_id).map(|i| &i.value),
        Some(&SanitizedValue::Text("hx".to_owned()))
    );

    let mut peer_memory = InventoryMemory::new(DeviceId::new("dev-memory")?);
    peer_memory.apply_delta(&delta)?;
    let tombstones: Vec<_> = after_rescan.tombstones.values().cloned().collect();
    let items: Vec<_> = after_rescan.items.values().cloned().collect();
    peer_memory.merge_remote(&items, &tombstones);
    assert!(!peer_memory.inspect().items.contains_key(&pkg_id));
    assert!(peer_memory.inspect().tombstones.contains_key(&pkg_id));
    assert_eq!(
        peer_memory.inspect().items.get(&editor_id).map(|i| &i.value),
        Some(&SanitizedValue::Text("hx".to_owned()))
    );
    Ok(())
}
