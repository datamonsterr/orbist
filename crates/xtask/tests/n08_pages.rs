use std::{env, fs, io, path::Path, process::Command};

fn read(path: &str) -> io::Result<String> {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path),
    )
}

#[test]
fn pages_artifact() -> io::Result<()> {
    let workflow = read(".github/workflows/pages.yml")?;
    let (build, deploy) = workflow
        .split_once("\n  deploy:")
        .ok_or(io::ErrorKind::InvalidData)?;
    assert!(!build.contains("pages: write"));
    assert!(build.contains("install --frozen-lockfile"));
    assert!(build.contains("path: site/dist"));
    assert!(deploy.contains("github.event_name != 'pull_request'"));
    assert!(deploy.contains("name: github-pages"));
    assert!(deploy.contains("actions/deploy-pages@"));
    assert!(read("site/package.json")?.contains("\"packageManager\": \"pnpm@"));
    if env::var("ORBIST_PAGES").as_deref() == Ok("1") {
        for name in ["install.sh", "install.ps1"] {
            assert_eq!(
                read(&format!("site/dist/{name}"))?,
                read(&format!("packaging/install/{name}"))?
            );
        }
        for route in ["", "docs/", "docs/whats-new/"] {
            assert!(read(&format!("site/dist/{route}index.html"))?.contains("orbist"));
        }
    }
    Ok(())
}

#[test]
fn accessible_migration() -> io::Result<()> {
    for file in ["site/src/components/Command.astro", "site/src/mobile.mjs"] {
        assert!(!read(file)?.contains("datamonsterr.github.io"));
    }
    if env::var("ORBIST_PAGES").as_deref() == Ok("1") {
        let site = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../site");
        assert!(
            Command::new("node")
                .current_dir(site)
                .args(["--test", "site.test.mjs"])
                .status()?
                .success()
        );
    }
    Ok(())
}

#[test]
fn published_guides() -> io::Result<()> {
    for (guide, topics) in [
        ("principles", &["Global", "project", "consent"][..]),
        (
            "installation",
            &[
                "cargo build --locked --workspace",
                "PowerShell",
                "WSL",
                "Removal",
                "Troubleshooting",
            ],
        ),
        ("headless", &["systemctl", "join command", "restart"]),
        ("settings", &["machine defaults", "revision"]),
        ("mobile", &["pairing"]),
        ("updates", &["channel", "roll back"]),
        ("whats-new", &["## Unreleased"]),
    ] {
        let page = read(&format!("site/src/content/docs/docs/{guide}.md"))?;
        for topic in topics {
            assert!(page.contains(topic), "{guide} missing {topic}");
        }
    }
    Ok(())
}
