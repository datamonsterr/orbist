use std::path::Path;
use std::process::Command;

use serde::Deserialize;

const DESIGN: &str = "design/gpui-redesign";

#[derive(Deserialize)]
struct Manifest {
    state: Vec<State>,
}

#[derive(Deserialize)]
struct State {
    name: String,
}

#[derive(Debug, PartialEq, Eq)]
struct Verdict {
    passed: bool,
    majors: u32,
    tree: Option<String>,
}

fn field<'a>(source: &'a str, name: &str) -> Option<&'a str> {
    source
        .lines()
        .find_map(|line| line.trim().strip_prefix(name)?.strip_prefix(':'))
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn parse(source: &str) -> Result<Verdict, String> {
    let passed = match field(source, "Verdict") {
        Some(value) if value.eq_ignore_ascii_case("pass") => true,
        Some(value) if value.eq_ignore_ascii_case("fail") => false,
        Some(value) => return Err(format!("unknown verdict {value:?}")),
        None => return Err("no \"Verdict:\" line".to_owned()),
    };
    let majors = field(source, "Majors")
        .ok_or("no \"Majors:\" line")?
        .parse()
        .map_err(|error| format!("unreadable Majors count: {error}"))?;
    if passed != (majors == 0) {
        return Err(format!("the verdict contradicts Majors: {majors}"));
    }
    let tree = field(source, "Desktop tree").map(|value| value.trim_matches('`').to_owned());
    Ok(Verdict {
        passed,
        majors,
        tree,
    })
}

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|error| format!("Cannot run git: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn desktop_tree(root: &Path) -> Result<Option<String>, String> {
    if !git(root, &["status", "--porcelain", "--", "crates/desktop"])?.is_empty() {
        return Ok(None);
    }
    git(root, &["rev-parse", "HEAD:crates/desktop"]).map(Some)
}

fn judge(source: Option<&str>, tree: Option<&str>) -> (bool, String) {
    let Some(source) = source else {
        return (false, "missing verdict".to_owned());
    };
    match parse(source) {
        Err(error) => (false, error),
        Ok(verdict) => {
            let result = if verdict.passed { "pass" } else { "fail" };
            let stale = verdict.tree.is_none() || verdict.tree.as_deref() != tree;
            let note = if stale { ", stale" } else { "" };
            let majors = match verdict.majors {
                0 => String::new(),
                count => format!(", {count} majors"),
            };
            (verdict.passed, format!("{result}{majors}{note}"))
        }
    }
}

pub(super) fn check(root: &Path) -> Result<bool, String> {
    let design = root.join(DESIGN);
    let manifest: Manifest = toml::from_str(&super::read_text(&design.join("visual-states.toml"))?)
        .map_err(|error| format!("visual-states.toml: {error}"))?;
    let tree = desktop_tree(root)?;
    let mut passed = true;
    for state in manifest.state {
        let path = design.join("verdicts").join(format!("{}.md", state.name));
        let source = path
            .is_file()
            .then(|| super::read_text(&path))
            .transpose()?;
        let (ok, report) = judge(source.as_deref(), tree.as_deref());
        println!("{}: {report}", state.name);
        passed &= ok;
    }
    Ok(passed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_verdict_and_tree_lines() {
        let source = "# x\n\nVerdict: pass\nScore: 90\nMajors: 0\nDesktop tree: `abc123`\n";
        assert_eq!(
            parse(source),
            Ok(Verdict {
                passed: true,
                majors: 0,
                tree: Some("abc123".to_owned())
            })
        );
        assert_eq!(
            parse("Verdict: fail\nMajors: 1").map(|verdict| verdict.passed),
            Ok(false)
        );
    }

    #[test]
    fn rejects_unreadable_verdicts() {
        assert!(parse("Score: 90").is_err());
        assert!(parse("Verdict: maybe\nMajors: 0").is_err());
        assert!(parse("Verdict: pass").is_err());
        assert!(parse("Verdict: pass\nMajors: none").is_err());
        assert!(parse("Verdict: fail\nMajors: 0").is_err());
        assert!(parse("Verdict: pass\nMajors: 2").is_err());
    }

    #[test]
    fn fails_missing_and_failing_states_but_only_reports_stale_ones() {
        assert_eq!(
            judge(None, Some("a")),
            (false, "missing verdict".to_owned())
        );
        assert!(!judge(Some("Verdict: fail\nMajors: 1\nDesktop tree: a"), Some("a")).0);
        assert_eq!(
            judge(Some("Verdict: pass\nMajors: 0\nDesktop tree: a"), Some("a")),
            (true, "pass".to_owned())
        );
        assert_eq!(
            judge(Some("Verdict: pass\nMajors: 0\nDesktop tree: a"), Some("b")),
            (true, "pass, stale".to_owned())
        );
        assert_eq!(
            judge(Some("Verdict: pass\nMajors: 0"), None),
            (true, "pass, stale".to_owned())
        );
        assert!(!judge(Some("Verdict: pass\nDesktop tree: a"), Some("a")).0);
    }
}
