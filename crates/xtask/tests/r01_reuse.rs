#![allow(clippy::unwrap_used, clippy::panic)]

use std::{fmt::Write, fs, path::Path, process::Command};

use sha2::{Digest, Sha256};
use tempfile::TempDir;

const REVISION: &str = "test-revision";
const ORIGIN: &str = "https://example.invalid/upstream.git";
const CASES: &str = "{\"fn\":\"splitTaskKey\",\"args\":[\"AB-1\"]}\n";

struct Checkout {
    directory: TempDir,
}

struct Evidence<'a> {
    content: &'a str,
    recorded: &'a str,
    revision: &'a str,
    capture: &'a str,
}

const CLEAN: Evidence<'static> = Evidence {
    content: CASES,
    recorded: CASES,
    revision: REVISION,
    capture: "recorded",
};

fn digest(content: &str) -> String {
    Sha256::digest(content)
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _infallible = write!(hex, "{byte:02x}").is_ok();
            hex
        })
}

fn dependency(origin: &str, license: &str, notice: &str) -> String {
    format!(
        "[[dependency]]\nname = \"upstream\"\norigin = \"{origin}\"\n\
         revision = \"{REVISION}\"\nlicense = \"{license}\"\nnotice = \"{notice}\"\n"
    )
}

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

impl Checkout {
    fn new(evidence: &Evidence<'_>, dependencies: &str) -> Self {
        let directory = TempDir::new().unwrap();
        let root = directory.path();
        write(&root.join("parity/unit/cases.jsonl"), evidence.content);
        write(&root.join("notices/upstream.txt"), "Copyright upstream\n");
        let fixture = format!(
            "[[fixture]]\npath = \"unit/cases.jsonl\"\norigin = \"{ORIGIN}\"\n\
             revision = \"{}\"\nsha256 = \"{}\"\nlicense = \"MIT\"\ncapture = \"{}\"\n",
            evidence.revision,
            digest(evidence.recorded),
            evidence.capture,
        );
        write(
            &root.join("parity/reuse.toml"),
            &format!("{fixture}\n{dependencies}"),
        );
        Self { directory }
    }

    fn check(&self) -> (bool, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .arg("reuse")
            .arg(self.directory.path())
            .output()
            .unwrap();
        let mut text = String::from_utf8(output.stdout).unwrap();
        text.push_str(&String::from_utf8(output.stderr).unwrap());
        (output.status.success(), text)
    }
}

fn accepted() -> String {
    dependency(ORIGIN, "MIT", "notices/upstream.txt")
}

#[test]
fn reject_tainted_fixture() {
    let (passed, report) = Checkout::new(&CLEAN, &accepted()).check();
    assert!(passed, "{report}");

    let secrets = [
        "sk-live9Zq81mPd0",
        "ghp_4f9aQ2bX7cLm0",
        "AKIAZ3MPQ7XK9D2LTR5A",
        "canary-7f3a91",
        "-----BEGIN OPENSSH PRIVATE KEY-----",
    ];
    for secret in secrets {
        let content = format!("{CASES}{{\"token\":\"{secret}\"}}\n");
        let evidence = Evidence {
            content: &content,
            recorded: &content,
            ..CLEAN
        };
        let (passed, report) = Checkout::new(&evidence, &accepted()).check();
        assert!(!passed, "{report}");
        assert!(
            report.contains("unit/cases.jsonl: credential or canary pattern"),
            "{report}"
        );
        assert!(!report.contains(secret));
    }

    for (evidence, reason) in [
        (
            Evidence {
                revision: "",
                ..CLEAN
            },
            "missing revision",
        ),
        (
            Evidence {
                content: "{}\n",
                ..CLEAN
            },
            "digest differs from the recording",
        ),
        (
            Evidence {
                capture: "live",
                ..CLEAN
            },
            "live capture or unknown capture kind",
        ),
    ] {
        let (passed, report) = Checkout::new(&evidence, &accepted()).check();
        assert!(!passed, "{report}");
        assert!(report.contains(reason), "{report}");
    }

    let checkout = Checkout::new(&CLEAN, &accepted());
    write(
        &checkout.directory.path().join("parity/unit/stray.jsonl"),
        CASES,
    );
    let (passed, report) = checkout.check();
    assert!(!passed, "{report}");
    assert!(
        report.contains("unit/stray.jsonl: no provenance"),
        "{report}"
    );
}

#[test]
fn require_reuse_provenance() {
    for (dependencies, reason) in [
        (
            dependency("", "MIT", "notices/upstream.txt"),
            "missing origin",
        ),
        (
            dependency(ORIGIN, "GPL-3.0-only", "notices/upstream.txt"),
            "license is not allowed",
        ),
        (
            dependency(ORIGIN, "MIT", "notices/absent.txt"),
            "missing notice",
        ),
    ] {
        let (passed, report) = Checkout::new(&CLEAN, &dependencies).check();
        assert!(!passed, "{report}");
        assert!(report.contains(&format!("upstream: {reason}")), "{report}");
    }
}

#[test]
fn verify_system1_provenance() {
    let authored = Evidence {
        content: "{\"tool\":\"list\",\"tools\":[]}\n",
        recorded: "{\"tool\":\"list\",\"tools\":[]}\n",
        capture: "authored",
        revision: REVISION,
    };
    for (path, reason) in [
        ("notices/upstream.txt", "missing notice"),
        ("parity/unit/cases.jsonl", "digest differs"),
    ] {
        let checkout = Checkout::new(&authored, &accepted());
        let (passed, report) = checkout.check();
        assert!(passed, "{report}");
        let file = checkout.directory.path().join(path);
        if path.starts_with("notices") {
            fs::remove_file(file).unwrap();
        } else {
            write(&file, "{}\n");
        }
        let (passed, report) = checkout.check();
        assert!(!passed && report.contains(reason), "{report}");
    }
}

#[test]
fn require_readme_sources_recorded() {
    let readme = "## Reference Revisions\n\n\
                  | Source | What to carry forward |\n\
                  | --- | --- |\n\
                  | [Upstream](https://example.invalid/upstream.git) | Adopted code. |\n\
                  | [Sorcar](https://github.com/datamonsterr/sorcar/tree/abc123) | Reference only. |\n";
    let checkout = Checkout::new(&CLEAN, &accepted());
    write(&checkout.directory.path().join("README.md"), readme);
    let (passed, report) = checkout.check();
    assert!(!passed, "{report}");
    assert!(
        report.contains("Sorcar: missing provenance or reference-only status"),
        "{report}"
    );

    let with_reference = format!(
        "{}\n[[reference]]\nname = \"sorcar\"\n\
         origin = \"https://github.com/datamonsterr/sorcar.git\"\n\
         revision = \"abc123\"\nlicense = \"MIT\"\nstatus = \"reference-only\"\n",
        accepted(),
    );
    let checkout = Checkout::new(&CLEAN, &with_reference);
    write(&checkout.directory.path().join("README.md"), readme);
    let (passed, report) = checkout.check();
    assert!(passed, "{report}");

    let bad_status = with_reference.replace("reference-only", "unreviewed");
    let checkout = Checkout::new(&CLEAN, &bad_status);
    write(&checkout.directory.path().join("README.md"), readme);
    let (passed, report) = checkout.check();
    assert!(!passed, "{report}");
    assert!(
        report.contains("sorcar: expected reference-only status"),
        "{report}"
    );
}
