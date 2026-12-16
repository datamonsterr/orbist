#![allow(clippy::unwrap_used)]

use std::{fmt::Write, fs, path::Path, process::Command};

use sha2::{Digest, Sha256};
use tempfile::TempDir;

const PRODUCT: &str =
    "<a id=\"r02\"></a>\n### R02 · Checks\n[Design](../design/gpui-redesign/design.md#boards)\n";
const ROW: &str = "| [R02](product.md#r02) | Run checks |\n";
const GENERATOR: &str = "docs/generate-infinitary-coverage.py";

fn write(root: &Path, name: &str, contents: &str) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn run(cmd: &mut Command, success: bool) -> String {
    let out = cmd.output().unwrap();
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.success(), success, "{cmd:?}\n{log}");
    log
}

fn fixture() -> TempDir {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    run(
        Command::new("git").current_dir(root).args(["init", "-q"]),
        true,
    );
    write(root, "docs/product.md", PRODUCT);
    write(root, "docs/infinitary-coverage.md", "[R02](product.md#r02)");
    write(root, "docs/acceptance.md", ROW);
    write(
        root,
        "design/gpui-redesign/design.md",
        "# Boards\n[Preview](orbist.html)",
    );
    write(root, "design/gpui-redesign/orbist.html", "");
    write(
        root,
        "design/gpui-redesign/canvas/canvas.json",
        r#"{"boards":{}}"#,
    );
    dir
}

fn spec(root: &Path, success: bool) -> String {
    run(
        Command::new("python3")
            .arg("../../scripts/check-spec")
            .arg(root),
        success,
    )
}

fn xtask(root: &Path, args: &[&str], success: bool) -> String {
    run(
        Command::new(env!("CARGO_BIN_EXE_xtask"))
            .arg("--root")
            .arg(root)
            .args(args),
        success,
    )
}

#[test]
fn require_case_set() {
    let dir = fixture();
    let root = dir.path();
    spec(root, true);
    for (file, original) in [("docs/product.md", PRODUCT), ("docs/acceptance.md", ROW)] {
        for changed in [
            String::new(),
            original.repeat(2),
            original.replace("R02", "R03"),
        ] {
            write(root, file, &changed);
            assert!(spec(root, false).contains(file));
        }
        write(root, file, original);
    }
}

#[test]
fn resolve_document_links() {
    for (file, broken, expected) in [
        (
            "docs/infinitary-coverage.md",
            "[R01](product.md#r02)",
            "does not match",
        ),
        (
            "docs/product.md",
            "[Design](../design/missing.md)",
            "missing.md",
        ),
        (
            "docs/product.md",
            "[Design](../design/gpui-redesign/design.md#unknown)",
            "#unknown",
        ),
        (
            "design/gpui-redesign/design.md",
            "[Preview](lost.html)",
            "lost.html",
        ),
    ] {
        let dir = fixture();
        let root = dir.path();
        spec(root, true);
        let path = root.join(file);
        let original = fs::read_to_string(&path).unwrap();
        write(root, file, &format!("{original}\n{broken}"));
        assert!(
            spec(root, false)
                .lines()
                .any(|line| line.contains(file) && line.contains(expected))
        );
    }
}

const TEST: &str = "crates/sim/tests/r02.rs";
const TABLE: &str = "| ID | Layer | Test |\n| --- | --- | --- |\n| R02-E04 | scenario | crates/sim/tests/r02.rs::recover |\n";

#[test]
fn pending_plans_satisfy_only_the_scenario_presence_check() {
    let dir = fixture();
    let root = dir.path();
    let edges = "docs/edge-cases/r02.md";
    let plan = "| ID | Layer | Status | Planned test |\n| --- | --- | --- | --- |\n| R02-E01 | scenario | pending | `future.rs::run` |";
    write(root, TEST, "#[test] fn recover() {}");
    write(root, edges, plan);
    let summary = xtask(root, &["scenarios", "--require-all"], true);
    assert!(summary.contains("R02: written=0 passing-active=0 pending-ignored=0 tailnet-gated=0"));
    assert!(xtask(root, &["scenarios", "--no-pending"], false).contains("R02-E01 pending"));

    let integration = plan.replace("scenario", "integration");
    write(root, edges, &integration);
    assert!(xtask(root, &["scenarios", "--require-all"], false).contains("missing scenario test"));
    write(root, edges, &format!("{TABLE}\n{integration}"));
    xtask(root, &["scenarios", "--require-all"], true);
    assert!(xtask(root, &["scenarios", "--no-pending"], false).contains("R02-E01 pending"));
}

#[test]
fn separate_journey_evidence() {
    let dir = fixture();
    let root = dir.path();
    let edges = "docs/edge-cases/r02.md";
    let table = format!(
        "{TABLE}| R02-E01 | integration | `a.rs::first`, `b.rs::second` |\n| R02-E02 | integration | `check.py::test_one`, `check.py::test_two` |"
    );
    write(root, edges, &table);
    write(root, "a.rs", "#[test] fn first() {}");
    write(root, "b.rs", "#[test] fn second() {}");
    write(
        root,
        "check.py",
        "import unittest\nclass Cases(unittest.TestCase):\n    def test_one(self): pass\n    def test_two(self): pass\n",
    );
    write(root, "docs/engine-plan.md", "| A01 | R02-E01 |");
    spec(root, true);
    assert!(xtask(root, &["scenarios"], false).contains("missing test file"));
    write(
        root,
        TEST,
        "#[ignore = \"pending R02-E04\"] #[test] fn recover() {}",
    );
    assert!(xtask(root, &["scenarios"], true).contains("passing-active=0 pending-ignored=1"));
    xtask(root, &["scenarios", "--no-pending"], false);
    write(root, TEST, "#[test] fn recover() {}");
    xtask(root, &["scenarios", "--require-all"], true);
    xtask(root, &["engine-plan"], true);
    for name in ["first", "second", "test_two", "recover"] {
        write(root, edges, &table.replace(name, "gone"));
        spec(root, true);
        assert!(xtask(root, &["scenarios", "--require-all"], false).contains("gone"));
        if matches!(name, "first" | "second") {
            assert!(xtask(root, &["engine-plan"], false).contains("gone"));
        }
    }
}

#[cfg(unix)]
fn executable(root: &Path, name: &str, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    write(root, name, script);
    fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
fn gate_fixture() -> TempDir {
    let dir = fixture();
    let root = dir.path();
    write(
        root,
        "scripts/check",
        include_str!("../../../scripts/check"),
    );
    write(
        root,
        "scripts/check-spec",
        include_str!("../../../scripts/check-spec"),
    );
    write(root, "packaging/install/install.sh", "exit 0\n");
    write(root, "AGENTS.md", include_str!("../../../AGENTS.md"));
    write(root, ".agents/skills/multidevice-test/SKILL.md", "");
    fs::create_dir_all(root.join(".claude/skills")).unwrap();
    std::os::unix::fs::symlink(
        "../../.agents/skills/multidevice-test",
        root.join(".claude/skills/multidevice-test"),
    )
    .unwrap();
    executable(
        root,
        "bin/cargo",
        r#"#!/bin/sh
echo "$*" >> .git/calls
case "$1" in
    fmt|clippy|test) exit "${FAIL_RUST:-0}";;
esac
"#,
    );
    executable(
        root,
        "bin/python3",
        r#"#!/bin/sh
if [ "$1" = scripts/check-spec ]; then
    PATH="${PATH#*:}" exec python3 "$@"
fi
"#,
    );
    run(
        Command::new("git").current_dir(root).args(["add", "."]),
        true,
    );
    dir
}

#[cfg(unix)]
fn gate(root: &Path) -> Command {
    let mut cmd = Command::new("bash");
    cmd.current_dir(root)
        .arg("scripts/check")
        .env(
            "PATH",
            format!(
                "{}:{}",
                root.join("bin").display(),
                std::env::var("PATH").unwrap()
            ),
        )
        .env_remove("CI")
        .env_remove("GITHUB_ACTIONS")
        .env_remove("GITHUB_STEP_SUMMARY")
        .env_remove("CHECK_BASE")
        .env_remove("FAIL_RUST");
    cmd
}

#[cfg(unix)]
fn without_timings(log: &str) -> Vec<&str> {
    log.lines()
        .map(|line| {
            if line.starts_with("PASS ") || line.starts_with("FAIL ") {
                let (step, time) = line.rsplit_once(" [").unwrap();
                assert!(time.strip_suffix("s]").unwrap().parse::<u64>().is_ok());
                step
            } else {
                line
            }
        })
        .collect()
}

#[cfg(unix)]
#[test]
fn run_single_gate() {
    let dir = gate_fixture();
    let root = dir.path();
    let calls = root.join(".git/calls");
    let local = run(&mut gate(root), true);
    let commands = fs::read_to_string(&calls).unwrap();
    assert_eq!(
        commands.lines().filter(|s| s.starts_with("test ")).count(),
        1
    );
    fs::remove_file(&calls).unwrap();
    let ci = run(gate(root).env("GITHUB_ACTIONS", "true"), true);
    assert_eq!(commands, fs::read_to_string(calls).unwrap());
    assert_eq!(without_timings(&local), without_timings(&ci));
    assert!(include_str!("../../../.github/workflows/ci.yml").contains("run: scripts/check"));
}

#[cfg(unix)]
#[test]
fn aggregate_failures() {
    let dir = gate_fixture();
    let root = dir.path();
    write(root, "docs/product.md", "<<<<<<< conflict \n");
    let log = run(gate(root).env("FAIL_RUST", "7"), false);
    let (_, summary) = log.split_once("Check summary").unwrap();
    for check in [
        "Git whitespace",
        "Git conflicts",
        "Product and design references",
        "Rust format",
        "Rust Clippy",
        "Rust tests",
    ] {
        assert!(summary.contains(&format!("FAIL {check}")), "{summary}");
    }
    assert!(summary.contains("6 of "));
    assert!(summary.contains("PASS Scenario coverage"));
}

#[cfg(unix)]
#[test]
fn preserve_failed_run() {
    let dir = gate_fixture();
    let root = dir.path();
    let path = root.join(".git/summary");
    fs::create_dir(&path).unwrap();
    let log = run(gate(root).env("GITHUB_STEP_SUMMARY", &path), false);
    assert!(log.contains("Failed to record"));
    assert!(!log.contains("0 of "));
    fs::remove_dir(&path).unwrap();
    run(gate(root).env("GITHUB_STEP_SUMMARY", &path), true);
    assert!(fs::read_to_string(path).unwrap().contains("0 of "));
}

#[test]
fn verify_pinned_inventory() {
    let dir = fixture();
    let root = dir.path();
    write(root, "docs/README.md", "## Tools\n- `testing.md`: local\n");
    write(root, "docs/testing.md", "reference");
    write(
        root,
        "docs/contract.json",
        r#"{"title":"","generated":"","jsonSchemaDialect":"","protocolVersion":"1","versionRule":{"viewFloor":1,"majorsBehind":0},"capabilities":{},"connection":{},"requests":{},"pushes":{}}"#,
    );
    write(root, "src/shared/contract-changes/one.md", "change");
    run(
        Command::new("git").current_dir(root).args([
            "add",
            "docs/README.md",
            "docs/testing.md",
            "docs/contract.json",
            "src",
        ]),
        true,
    );
    run(
        Command::new("git").current_dir(root).args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "--no-gpg-sign",
            "-qm",
            "baseline",
        ]),
        true,
    );
    let pin = run(
        Command::new("git")
            .current_dir(root)
            .args(["rev-parse", "HEAD"]),
        true,
    );
    let source = include_str!("../../../docs/generate-infinitary-coverage.py");
    let generator = source.replace(
        "def generate(source):",
        &format!(
            "BASELINE = '{}'\nPAGES = {{'R02': 'testing'}}\nORDERS = FAMILIES = {{}}\ndef generate(source):",
            pin.trim()
        ),
    );
    write(root, GENERATOR, &generator);
    write(
        root,
        "docs/product.md",
        include_str!("../../../docs/product.md"),
    );
    write(root, "docs/README.md", "dirty");
    let mut cmd = Command::new("python3");
    cmd.current_dir(root).args([GENERATOR, "--source", "."]);
    run(&mut cmd, true);
    cmd.arg("--check");
    run(&mut cmd, true);
    let inventory = root.join("docs/infinitary-coverage.md");
    let original = fs::read_to_string(&inventory).unwrap();
    fs::write(
        &inventory,
        original.replace("product.md#r02", "product.md#r01"),
    )
    .unwrap();
    assert!(run(&mut cmd, false).contains("Stale inventory"));
    fs::write(inventory, original).unwrap();
    write(
        root,
        GENERATOR,
        &generator.replace(pin.trim(), &"0".repeat(40)),
    );
    assert!(run(&mut cmd, false).contains("git"));
}

#[cfg(unix)]
#[test]
fn distinguish_reference_tooling() {
    let dir = gate_fixture();
    let root = dir.path();
    let inventory = include_str!("../../../docs/infinitary-coverage.md");
    for page in ["delivery-rigor.md", "test-cohorts.md", "public-ci.md"] {
        let row = inventory.lines().find(|line| line.contains(page)).unwrap();
        assert!(row.contains("[R02](product.md#r02)"));
    }
    let baseline = run(&mut gate(root), true);
    write(
        root,
        "docs/infinitary-coverage.md",
        "[R02](product.md#r02)\nUpstream requires npm run cohorts\n",
    );
    executable(
        root,
        "bin/npm",
        "#!/bin/sh\ntouch .git/unexpected\nexit 1\n",
    );
    assert_eq!(
        without_timings(&baseline),
        without_timings(&run(&mut gate(root), true))
    );
    assert!(!root.join(".git/unexpected").exists());
}

#[cfg(unix)]
#[test]
fn protect_release_boundaries() {
    let dir = fixture();
    let root = dir.path();
    write(root, "orbist", "binary");
    let package = |action: &str, version: &str, extra: &[&str], success| {
        run(
            Command::new("python3")
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap())
                .arg("../../scripts/package.py")
                .args([action, "--os", "macos", "--binary"])
                .arg(root.join("orbist"))
                .args(["--version", version])
                .args(extra),
            success,
        )
    };
    assert!(package("sign", "v1.2.3", &[], false).contains("MACOS_SIGN_IDENTITY"));
    let out = root.join("dist");
    let options = ["--arch", "arm64", "--out", out.to_str().unwrap()];
    package("archive", "v1.2.3-alpha.2", &options, true);
    assert!(package("archive", "v1.2.3-beta.2", &options, false).contains("version"));
    executable(root, "cargo", "#!/bin/sh\nexit 0\n");
    write(root, "debug/orbist", "orbist-developer-tools");
    let mut boundary = Command::new(env!("CARGO_BIN_EXE_xtask"));
    boundary
        .arg("release-boundary")
        .env("CARGO", root.join("cargo"))
        .env("CARGO_TARGET_DIR", root);
    write(root, "release/orbist", "production");
    run(&mut boundary, true);
    write(root, "release/orbist", "production orbist-developer-tools");
    assert!(run(&mut boundary, false).contains("still has"));
    boundary.arg("--release-bin").arg(root.join("artifact"));
    write(root, "artifact", "production");
    run(&mut boundary, true);
    write(root, "artifact", "production orbist-developer-tools");
    assert!(run(&mut boundary, false).contains("still has"));
    write(root, "debug/orbist", "missing marker");
    assert!(run(&mut boundary, false).contains("lost its marker"));
}

const ORIGIN: &str = "https://example.invalid/origin";
const PIN: &str = "9a264649d50f83aa83a28be23c86149672cfe161";

fn reuse(root: &Path, manifest: &str, success: bool) -> String {
    write(
        root,
        "parity/infinitary.lock",
        &format!("repo={ORIGIN}\ncommit={PIN}\n"),
    );
    write(
        root,
        "parity/reuse.toml",
        &format!("{manifest}\norigin = '{ORIGIN}'\nrevision = '{PIN}'\n"),
    );
    run(
        Command::new(env!("CARGO_BIN_EXE_xtask"))
            .arg("reuse")
            .arg(root),
        success,
    )
}

#[test]
fn scrub_ci_evidence() {
    let dir = fixture();
    let root = dir.path();
    for content in [
        r#"{"synthetic":true}"#,
        r#"{"key":"ghp_0123456789secret"}"#,
        r#"{"real_data":true,"value":"private"}"#,
        r#"{"session_content":"private"}"#,
        r#"{"sessionContent":"private"}"#,
        r#"{"realData":true,"value":"private"}"#,
    ] {
        write(root, "parity/test.json", content);
        let hash = Sha256::digest(content)
            .iter()
            .fold(String::new(), |mut hex, byte| {
                write!(hex, "{byte:02x}").unwrap();
                hex
            });
        let manifest = format!(
            "[[fixture]]\npath = 'test.json'\nlicense = 'MIT'\ncapture = 'scrubbed'\nsha256 = '{hash}'"
        );
        let clean = content.contains("synthetic");
        let log = reuse(root, &manifest, clean);
        assert!(!log.contains("secret") && !log.contains("private"));
        assert!(clean || log.contains("test.json"));
    }
}

#[test]
fn guard_dependency_changes() {
    let dir = fixture();
    let root = dir.path();
    let dependency =
        "[[dependency]]\nname = 'upstream'\nnotice = 'docs/product.md'\nlicense = 'MIT'";
    reuse(root, dependency, true);
    assert!(
        reuse(root, &dependency.replace("MIT", "GPL-3.0-only"), false)
            .contains("license is not allowed")
    );
    write(root, "docs/edge-cases/r02.md", TABLE);
    write(root, TEST, "#[test] fn recover() {}");
    run(
        Command::new("git").current_dir(root).args(["add", TEST]),
        true,
    );
    xtask(root, &["no-comments"], true);
    xtask(root, &["scenarios", "--no-pending"], true);
    write(
        root,
        TEST,
        "// forbidden\n#[ignore] #[test] fn recover() {}",
    );
    assert!(xtask(root, &["no-comments"], false).contains("Rust comment"));
    assert!(xtask(root, &["scenarios", "--no-pending"], false).contains("invalid ignore"));
}

#[test]
fn reject_duplicate_row_ids() {
    let dir = fixture();
    let root = dir.path();
    write(root, TEST, "#[test] fn recover() {}");
    write(root, "a.rs", "#[test] fn first() {}");
    write(root, "docs/edge-cases/r02.md", TABLE);
    xtask(root, &["scenarios", "--require-all"], true);
    write(
        root,
        "docs/edge-cases/other.md",
        "| ID | Layer | Test |\n| --- | --- | --- |\n| R02-E04 | integration | `a.rs::first` |\n",
    );
    assert!(
        xtask(root, &["scenarios", "--require-all"], false).contains(": duplicate row R02-E04")
    );
}

fn trace_gate(root: &Path, base: &str, success: bool) -> String {
    run(
        Command::new(env!("CARGO_BIN_EXE_xtask"))
            .arg("--root")
            .arg(root)
            .arg("trace-coverage")
            .env("CHECK_BASE", base),
        success,
    )
}

fn commit(root: &Path) {
    run(
        Command::new("git").current_dir(root).args(["add", "."]),
        true,
    );
    run(
        Command::new("git").current_dir(root).args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@orbist.invalid",
            "commit",
            "--no-gpg-sign",
            "-qm",
            "fixture",
        ]),
        true,
    );
}

#[test]
fn trace_coverage_checks_branch_index_worktree_and_untracked_files() {
    let dir = fixture();
    let root = dir.path();
    let source = "crates/engine/src/lib.rs";
    write(
        root,
        source,
        r#"
        impl Old { fn poll(&self) { tick(1); } }
        impl Worker { fn poll(&self) { orbist_trace::event!("worker.poll"); } }
        fn helper() { read(); }
    "#,
    );
    commit(root);
    run(
        Command::new("git").current_dir(root).args([
            "update-ref",
            "refs/remotes/origin/main",
            "HEAD",
        ]),
        true,
    );
    write(root, "crates/engine/src/branch.rs", "fn branch() {}");
    commit(root);
    write(
        root,
        "crates/engine/src/staged.rs",
        "trait T { fn hook(&self) {} }",
    );
    run(
        Command::new("git").current_dir(root).args(["add", "."]),
        true,
    );
    write(
        root,
        source,
        r"
        impl Old { fn poll(&self) { tick(1, ); } }
        impl Worker { fn poll(&self) { tick(); } }
        fn helper() { write(); }
    ",
    );
    write(
        root,
        "crates/new/src/path with space/x.rs",
        "async fn work() {}",
    );
    for base in ["", "origin/main"] {
        let log = trace_gate(root, base, false);
        for symbol in [
            "branch.rs: branch:",
            "T::hook:",
            "Worker::poll:",
            "helper:",
            "x.rs: work:",
        ] {
            assert!(log.contains(symbol), "{log}");
        }
        assert!(!log.contains("Old::poll"), "{log}");
    }
    assert!(
        trace_gate(root, "0000000000000000000000000000000000000000", false).contains("Old::poll")
    );
    assert!(trace_gate(root, "unknown-base", false).contains("Invalid CHECK_BASE"));
    write(root, source, "fn broken( {");
    assert!(trace_gate(root, "HEAD", false).contains("failed to parse Rust file"));
}

#[test]
fn trace_coverage_rejects_fake_markers_and_unexplained_skips() {
    let dir = fixture();
    let root = dir.path();
    commit(root);
    let source = r#"
        fn adjacent() { orbist_trace::event!("worker.poll"); }
        fn missing() {}
        fn enabled() { orbist_trace::enabled(); }
        fn string() { let _ = "orbist_trace::event!(\"test.fake\")"; }
        fn tokens() { stringify!(orbist_trace::event!("test.fake")); }
        fn alias() { event!("test.fake"); }
        fn unrelated() { fake::orbist_trace::event!("test.fake"); }
        fn nested() { fn inner() { orbist_trace::event!("test.inner"); } }
        fn test_block() { #[cfg(test)] { orbist_trace::event!("test.fake"); } }
        fn test_stmt() { #[cfg(test)] orbist_trace::event!("test.fake"); }
        fn test_cond() { if cfg!(test) { orbist_trace::event!("test.fake"); } }
        fn dead() { if false { orbist_trace::event!("test.fake"); } }
        fn dead_else() { if true {} else { orbist_trace::event!("test.fake"); } }
        fn blank() { orbist_trace::skip!("  "); }
        fn placeholder() { orbist_trace::skip!("TODO: decide later"); }
        fn mixed() { orbist_trace::event!("worker.poll"); orbist_trace::skip!("TBD!"); }
        fn dynamic() { orbist_trace::skip!(reason); }
        fn unnamed() { orbist_trace::event!(""); }
        fn invalid() { orbist_trace::record("incomplete.call"); }
    "#;
    write(root, "crates/engine/src/lib.rs", source);
    let log = trace_gate(root, "HEAD", false);
    for name in [
        "missing",
        "enabled",
        "string",
        "tokens",
        "alias",
        "unrelated",
        "nested",
        "test_block",
        "test_stmt",
        "test_cond",
        "dead",
        "dead_else",
        "blank",
        "placeholder",
        "mixed",
        "dynamic",
        "unnamed",
        "invalid",
    ] {
        assert!(log.contains(&format!("lib.rs: {name}:")), "{log}");
    }
    assert!(!log.contains("adjacent") && !log.contains("inner"), "{log}");
    assert!(log.contains("orbist_trace::skip!"), "{log}");
    assert!(
        log.contains("blank: skip! requires a specific reason"),
        "{log}"
    );
    assert!(log.contains("unnamed: event! requires a dotted"), "{log}");
}

#[test]
fn trace_coverage_accepts_decisions_and_excludes_tests() {
    let dir = fixture();
    let root = dir.path();
    commit(root);
    write(
        root,
        "crates/engine/src/lib.rs",
        r#"
        pub fn emit() { ::orbist_trace::event!("task.done", "task": id); }
        fn relay() { orbist_trace::record(name, fields); }
        impl Worker { fn view(&self) { orbist_trace::skip!("Read-only poll"); } }
        trait T { fn required(); fn hook() { orbist_trace::skip!("Caller reports hook result"); } }
        #[cfg(test)] mod fixtures;
        #[cfg(all(test, unix))] mod tests { fn helper() {} }
        #[tokio::test] async fn unit() {}
    "#,
    );
    for file in [
        "engine/src/fixtures.rs",
        "engine/tests/api.rs",
        "xtask/src/lib.rs",
        "sim/src/lib.rs",
        "trace/src/lib.rs",
    ] {
        write(root, &format!("crates/{file}"), "fn helper() {}");
    }
    trace_gate(root, "HEAD", true);
}
