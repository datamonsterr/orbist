use base64::Engine;
use orbist_engine::{execution::forge::live::Release, work};
use serde_json::Value;
use std::{
    path::Path,
    process::{Command, Stdio},
};

use super::{Job, git};
use crate::account_sign_in::forge::github;

pub(super) fn repository(folder: &Path) -> Option<String> {
    orbist_trace::skip!(
        "Parse GitHub origins without passing arbitrary URLs to credential helpers"
    );
    let url = git(folder, &["remote", "get-url", "origin"])?;
    let repo = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("git@github.com:"))?;
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    (repo.split('/').count() == 2
        && repo.split('/').all(|s| {
            !s.is_empty()
                && !s.starts_with(['.', '-'])
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        }))
    .then(|| repo.to_owned())
}

impl Job {
    fn gh(&self, args: &[&str]) -> Option<String> {
        orbist_trace::skip!("Private CLI calls are covered by delivery transitions");
        github(&self.data, &self.programs, self.existing, args)
    }

    pub(super) fn authenticated(&self, r: &Release) -> bool {
        orbist_trace::skip!("Never trace the connected account or origin");
        !r.login.is_empty()
            && repository(&self.folder).as_ref() == Some(&r.repo)
            && self.gh(&["api", "user", "--jq", ".login"]).as_ref() == Some(&r.login)
    }

    pub(super) fn open(&self, r: &Release) -> Option<String> {
        orbist_trace::event!("delivery.open","task":r.task.0);
        let token = self.gh(&["auth", "token", "--hostname", "github.com"])?;
        let auth =
            base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{token}"));
        let branch = format!("orbist/{}-{}", &work::spec_digest(&r.task.0)[..12], r.head);
        let url = format!("https://github.com/{}.git", r.repo);
        let status = Command::new(self.programs.resolve("git")?)
            .current_dir(&self.copy)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "http.https://github.com/.extraHeader")
            .env("GIT_CONFIG_VALUE_0", format!("Authorization: Basic {auth}"))
            .args([
                "-c",
                "credential.helper=",
                "-c",
                "http.followRedirects=false",
                "push",
                "--no-verify",
                &url,
                &format!("{}:refs/heads/{branch}", r.head),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .ok()?;
        if !status.success() {
            return None;
        }
        self.gh(&[
            "pr",
            "create",
            "--repo",
            &r.repo,
            "--head",
            &branch,
            "--title",
            &format!("Orbist task {}", r.task.0),
            "--body",
            &format!("Committed revision {}", r.head),
        ])
    }

    pub(super) fn green(&self, r: &Release) -> bool {
        orbist_trace::skip!("Check details remain private to the host");
        let Some(view) = self
            .gh(&[
                "pr",
                "view",
                &r.pr,
                "--repo",
                &r.repo,
                "--json",
                "headRefOid,statusCheckRollup,state",
            ])
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        else {
            return false;
        };
        view["state"] == "OPEN"
            && view["headRefOid"] == r.head
            && view["statusCheckRollup"].as_array().is_some_and(|checks| {
                checks.iter().all(|c| {
                    c["state"] == "SUCCESS"
                        || matches!(
                            c["conclusion"].as_str(),
                            Some("SUCCESS" | "SKIPPED" | "NEUTRAL")
                        )
                })
            })
    }

    fn clean_besides_spec(&self) -> Option<bool> {
        orbist_trace::skip!("Read-only checkout inspection before delivery.merge");
        let spec = self.spec.strip_prefix(&self.folder).ok()?.to_str()?;
        let exclude = format!(":(top,exclude,literal){spec}");
        git(
            &self.folder,
            &["status", "--porcelain", "-uall", "--", ":/", &exclude],
        )
        .map(|status| status.is_empty())
    }

    pub(super) fn merge(&self, r: &Release) -> Option<String> {
        orbist_trace::event!("delivery.merge","task":r.task.0);
        if r.mode == 1 {
            if git(&self.folder, &["rev-parse", "HEAD"])? != r.base || !self.clean_besides_spec()? {
                return None;
            }
            git(&self.folder, &["merge", "--ff-only", &r.head])?;
            return Some(r.head.clone());
        }
        let number = r.pr.rsplit('/').next()?.parse::<u64>().ok()?;
        let result = self.gh(&[
            "api",
            "--method",
            "PUT",
            &format!("repos/{}/pulls/{number}/merge", r.repo),
            "-f",
            &format!("sha={}", r.head),
        ])?;
        let result: Value = serde_json::from_str(&result).ok()?;
        let sha = result["sha"].as_str()?;
        (result["merged"] == true && sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| sha.to_owned())
    }

    pub(super) fn workflow(&self, r: &Release) -> bool {
        orbist_trace::skip!("Read-only deploy opt-in check");
        self.gh(&[
            "api",
            &format!(
                "repos/{}/contents/.github/workflows/orbist-deploy.yml?ref={}",
                r.repo, r.merged
            ),
        ])
        .is_some()
    }

    pub(super) fn deploy(&self, r: &Release) -> Option<()> {
        orbist_trace::event!("delivery.deploy","task":r.task.0);
        let tag = format!("orbist-deploy-{}", r.merged);
        self.gh(&[
            "api",
            &format!("repos/{}/git/refs", r.repo),
            "-f",
            &format!("ref=refs/tags/{tag}"),
            "-f",
            &format!("sha={}", r.merged),
        ])?;
        self.gh(&[
            "workflow",
            "run",
            "orbist-deploy.yml",
            "--repo",
            &r.repo,
            "--ref",
            &tag,
        ])?;
        Some(())
    }
}
