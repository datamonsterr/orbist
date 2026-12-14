use std::{path::PathBuf, str::FromStr};

use clap::{Args, Parser, Subcommand, ValueEnum};
use orbist_protocol::Role;

#[derive(Parser)]
#[command(name = "orbist-headless")]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    Coordinator {
        #[command(flatten)]
        node: NodeArgs,
        #[arg(long = "offer", value_name = "NAME=ROLE")]
        offers: Vec<Offer>,
    },
    Worker {
        #[command(flatten)]
        node: NodeArgs,
        #[arg(long, value_name = "PAIRING_TOKEN")]
        join: String,
        #[arg(long)]
        once: bool,
    },
}

#[derive(Args)]
pub(crate) struct NodeArgs {
    #[arg(long = "node", value_enum, default_value_t = NodeKind::System)]
    pub kind: NodeKind,
    #[arg(long)]
    pub state: Option<PathBuf>,
    #[arg(long)]
    pub port: Option<u16>,
    #[arg(long)]
    pub name: Option<String>,
    #[arg(long, required_if_eq("kind", "loopback"))]
    pub tailnet: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum NodeKind {
    System,
    Embedded,
    Loopback,
}

#[derive(Clone)]
pub(crate) struct Offer {
    pub name: String,
    pub role: Role,
}

impl FromStr for Offer {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (name, role) = text.split_once('=').ok_or("expected NAME=ROLE")?;
        let role = match role {
            "standby" => Role::Standby,
            "witness" => Role::Witness,
            "worker" => Role::Worker,
            "phone" => Role::Phone,
            other => return Err(format!("unknown role {other}")),
        };
        Ok(Self {
            name: name.to_owned(),
            role,
        })
    }
}
