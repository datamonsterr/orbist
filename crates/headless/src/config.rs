mod git;

use std::{
    io,
    path::{Path, PathBuf},
};

use clap::{Args, ValueEnum};
use orbist_engine::setup::{coding_tools, deployment, home, import, inherited};
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, ValueEnum)]
enum Action {
    Validate,
    Explain,
    Diff,
    Apply,
    Doctor,
    Repair,
    Rollback,
    Migrate,
    Propose,
    Follow,
    Sync,
}

#[derive(Args)]
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct Options {
    #[arg(value_enum, help = "Configuration operation to perform")]
    action: Action,
    #[arg(
        help = "Checkout containing .orbist, or new destination for migration",
        long,
        default_value = "."
    )]
    repo: PathBuf,
    #[arg(help = "Orbist coordinator data directory", long)]
    store: Option<PathBuf>,
    #[arg(
        long,
        default_value = "default",
        help = "Managed login to inspect or provision"
    )]
    account: String,
    #[arg(long,help="Native configuration format for the selected account", default_value = "codex", value_parser = ["codex","claude","agy","pi"])]
    harness: String,
    #[arg(
        long,
        default_value = "",
        help = "Device name for per-machine overrides"
    )]
    device: String,
    #[arg(
        long,
        default_value = "",
        help = "Configuration profile (defaults to the harness name)"
    )]
    profile: String,
    #[arg(
        long,
        default_value = "",
        help = "Project identifier for project overrides"
    )]
    project: String,
    #[arg(help = "Manage this native home instead of the isolated account", long)]
    standalone: Option<PathBuf>,
    #[arg(
        help = "Authorize deployment of this repository, including executable content",
        long
    )]
    trust: bool,
    #[arg(
        long,
        conflicts_with = "standalone",
        help = "Approve this snapshot for all managed accounts on this computer"
    )]
    inherit: bool,
    #[arg(
        long,
        requires = "inherit",
        help = "Authorize a paired work desktop fingerprint to receive this snapshot (repeatable)"
    )]
    recipient: Vec<String>,
    #[arg(help = "Authorize installing declared tools", long)]
    install_tools: bool,
    #[arg(help = "Existing agent-home checkout or local home directory", long)]
    source: Option<PathBuf>,
    #[arg(help = "Import from a machine instead of Git", long)]
    local: bool,
    #[arg(help = "Write the previewed import to a new destination", long)]
    write: bool,
    #[arg(help = "Acknowledge that local files may include private data", long)]
    acknowledge: bool,
    #[arg(
        help = "Push the reviewed TOML inputs and open a GitHub pull request",
        long
    )]
    publish: bool,
    #[arg(help = "Check the approved branch once and exit", long)]
    once: bool,
    #[arg(help = "Emit compact JSON", long)]
    json: bool,
}

pub(crate) async fn run(options: Options) -> io::Result<()> {
    orbist_trace::event!("config.requested");
    let result = options.execute().await;
    let output = match &result {
        Ok(value) => value,
        Err(message) if options.json => &json!({"error":message}),
        Err(_) => return result.map(|_| ()).map_err(io::Error::other),
    };
    if options.json {
        println!("{output}");
    } else {
        println!("{}", serde_json::to_string_pretty(output)?);
    }
    result.map(|_| ()).map_err(io::Error::other)
}

impl Options {
    async fn execute(&self) -> Result<Value, String> {
        orbist_trace::skip!("The CLI records configuration requests without paths or content");
        if self.action == Action::Migrate {
            if self.local {
                eprintln!(
                    "Warning: local configuration may contain secrets or private instructions. Review before sharing. Import never authorizes execution."
                );
            }
            return import::migrate(
                self.source.as_deref().ok_or("provide --source")?,
                &self.repo,
                self.local,
                self.write,
                self.acknowledge,
            );
        }
        if !self
            .account
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
            || self.account.is_empty()
            || self.account.ends_with('.')
        {
            return Err("expected a single account name".into());
        }
        if self.action == Action::Sync {
            if !self.trust {
                return Err("sync requires --trust for the paired home".into());
            }
            let data = crate::state::directory(self.store.clone(), "coordinator")
                .map_err(|e| e.to_string())?;
            loop {
                let result = crate::remote::pull_home(&data)
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|files| {
                        inherited::materialize(
                            files
                                .into_iter()
                                .map(|(name, text)| (name, text.into_bytes()))
                                .collect(),
                        )
                    })
                    .and_then(|root| self.reconcile(root.path()));
                if self.once {
                    return result;
                }
                match result {
                    Ok(report) => println!("{report}"),
                    Err(error) => eprintln!("Home sync will retry in one minute. {error}"),
                }
                tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            }
        }
        if self.action == Action::Follow {
            if !self.trust {
                return Err("follow requires --trust for future merged revisions".into());
            }
            return git::follow(&self.repo, self.once, |root| self.reconcile(root));
        }
        self.reconcile(&self.repo)
    }

    fn reconcile(&self, repo: &Path) -> Result<Value, String> {
        orbist_trace::skip!("Validation and deployment record their own decisions");
        let target = home::Target {
            platform: std::env::consts::OS.into(),
            profile: if self.profile.is_empty() {
                self.harness.clone()
            } else {
                self.profile.clone()
            },
            device: self.device.clone(),
            account: self.account.clone(),
            project: self.project.clone(),
        };
        let paths = || {
            orbist_trace::skip!("Resolves private runtime paths without logging them");
            let store = crate::state::directory(self.store.clone(), "coordinator")
                .map_err(|e| e.to_string())?;
            let account = self
                .standalone
                .clone()
                .unwrap_or_else(|| store.join("logins").join(&self.account));
            Ok::<_, String>((store.join("deployments"), account))
        };
        if self.action == Action::Rollback {
            let (store, account) = paths()?;
            return deployment::reconcile("rollback", &store, &account, "", &home::Files::new());
        }
        let (effective, inputs) = home::capture(repo, &target)?;
        let files = home::render(&effective, &self.harness)?;
        let action = match self.action {
            Action::Validate => return Ok(json!({"valid":true,"revision":effective.revision})),
            Action::Explain => return Ok(json!(effective)),
            Action::Apply => "apply",
            Action::Sync | Action::Follow => "auto",
            Action::Repair => "repair",
            Action::Doctor => "doctor",
            _ => "diff",
        };
        let write = matches!(action, "apply" | "auto" | "repair");
        if write && !self.trust {
            return Err("review diff and authorize the repository with --trust".into());
        }
        let (store, account) = paths()?;
        let tools = if effective.tools.is_empty() {
            Value::Null
        } else {
            coding_tools::provision(&effective.tools, write && self.install_tools)?
        };
        if matches!(action, "apply" | "auto")
            && tools.as_object().is_some_and(|items| {
                items
                    .values()
                    .any(|v| matches!(v["status"].as_str(), Some("install" | "update")))
            })
        {
            return Err("required coding tools are missing or out of date. Review diff and authorize --install-tools".into());
        }
        let deployment =
            deployment::reconcile(action, &store, &account, &effective.revision, &files)?;
        let mut report =
            json!({"desired":effective.revision,"deployment":deployment,"tools":tools});
        if self.inherit
            && matches!(action, "apply" | "auto")
            && report["deployment"]["status"] != "rolled_back"
        {
            report["inheritance"] = inherited::approve(
                store.parent().ok_or("invalid store")?,
                &effective.revision,
                &inputs,
                &self.recipient,
            )?;
        }
        if self.action == Action::Propose && self.publish {
            if !self.trust {
                return Err("publishing from a checkout requires --trust".into());
            }
            report["pr"] = git::propose(repo, &effective.revision, &inputs)?.into();
        }
        Ok(report)
    }
}
