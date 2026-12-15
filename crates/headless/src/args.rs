use std::{net::SocketAddr, path::PathBuf, str::FromStr};

use clap::{Args, Parser, Subcommand, ValueEnum};
use orbist_protocol::Role;

#[derive(Parser)]
#[command(name = "orbist-headless", version)]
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
        #[arg(long = "standby", value_name = "NAME=ADDRESS")]
        standbys: Vec<Peer>,
        #[arg(long, value_name = "NAME=ADDRESS")]
        witness: Option<Peer>,
    },
    Mcp {
        #[arg(long)]
        state: Option<PathBuf>,
        #[arg(long, value_name = "TASK")]
        agent: String,
    },
    Standby(FollowerArgs),
    Witness(FollowerArgs),
    ServiceUnit {
        #[arg(long, value_enum)]
        platform: ServicePlatform,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        arguments: Vec<String>,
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

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum ServicePlatform {
    Linux,
    Macos,
    Windows,
}

#[derive(Args)]
pub(crate) struct FollowerArgs {
    #[command(flatten)]
    pub node: NodeArgs,
    #[arg(long, value_name = "NAME=ADDRESS")]
    pub home: Peer,
    #[arg(long = "peer", value_name = "NAME=ADDRESS")]
    pub peers: Vec<Peer>,
}

#[derive(Args)]
pub(crate) struct NodeArgs {
    #[arg(long = "node", value_enum, default_value_t = NodeKind::System)]
    pub kind: NodeKind,
    #[arg(long)]
    pub state: Option<PathBuf>,
    #[arg(long)]
    pub port: Option<u16>,
    #[arg(long, value_name = "ADDRESS")]
    pub phone_listen: Option<SocketAddr>,
    #[arg(long, value_name = "URL", value_parser = crate::phone::relay_url)]
    pub phone_relay: Option<String>,
    #[arg(long)]
    pub name: Option<String>,
    #[arg(long, required_if_eq("kind", "loopback"))]
    pub tailnet: Option<String>,
    #[command(flatten)]
    pub update: UpdateArgs,
    #[arg(long, hide = true)]
    pub confine_programs: Option<PathBuf>,
}

#[derive(Args, Clone)]
pub(crate) struct UpdateArgs {
    #[arg(long = "update-manifest", value_name = "URL")]
    pub manifest: Option<String>,
    #[arg(
        long = "update-key",
        value_name = "MINISIGN_KEY",
        env = "ORBIST_UPDATE_KEY"
    )]
    pub key: Option<String>,
    #[arg(long = "update-automatic")]
    pub automatic: bool,
    #[arg(
        long = "update-interval",
        value_name = "SECONDS",
        default_value_t = 21600
    )]
    pub interval: u64,
    #[arg(long = "installed-version", value_name = "VERSION", hide = true)]
    pub installed: Option<String>,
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

#[derive(Clone)]
pub(crate) struct Peer {
    pub name: String,
    pub address: SocketAddr,
}

impl FromStr for Peer {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (name, address) = text.split_once('=').ok_or("expected NAME=ADDRESS")?;
        let address = address
            .parse()
            .map_err(|_| format!("bad address {address}"))?;
        Ok(Self {
            name: name.to_owned(),
            address,
        })
    }
}
