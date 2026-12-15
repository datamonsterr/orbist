use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    str::FromStr,
};

use clap::{Args, Parser, Subcommand, ValueEnum};
use orbist_protocol::{NodeKey, Role};

use crate::remote::Ssh;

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
    #[command(
        name = "system1-token",
        about = "Store a configured provider API token from stdin or remove it"
    )]
    System1Token {
        #[arg(long)]
        state: Option<PathBuf>,
        name: String,
        #[arg(long)]
        remove: bool,
    },
    RequestDesktop {
        #[arg(long)]
        state: Option<PathBuf>,
        #[arg(allow_hyphen_values = true)]
        fingerprint: String,
        #[arg(long, value_parser = role, default_value = "worker")]
        role: Role,
    },
    AllowDesktop {
        #[arg(long)]
        state: Option<PathBuf>,
        #[arg(allow_hyphen_values = true)]
        fingerprint: String,
        #[arg(long, value_parser = role, default_value = "worker")]
        role: Role,
    },
    ForgetDesktop {
        #[arg(long)]
        state: Option<PathBuf>,
        #[arg(allow_hyphen_values = true)]
        fingerprint: String,
    },
    RemoteKey {
        #[arg(long)]
        state: PathBuf,
    },
    RemoteJoin {
        #[arg(long)]
        state: PathBuf,
        link: String,
        #[command(flatten)]
        ssh: SshArgs,
    },
    RemoteLeave {
        #[arg(long)]
        state: PathBuf,
    },
    Remote {
        #[arg(long)]
        state: PathBuf,
        #[arg(long, hide = true)]
        name: Option<String>,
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
pub(crate) struct SshArgs {
    #[arg(long = "ssh", value_name = "ADDRESS", requires_all = ["user", "ssh_key", "host_key"])]
    pub server: Option<SocketAddr>,
    #[arg(long = "ssh-user", value_name = "NAME", requires = "server")]
    pub user: Option<String>,
    #[arg(long = "ssh-key", value_name = "FILE", requires = "server")]
    pub ssh_key: Option<PathBuf>,
    #[arg(long = "ssh-host-key", value_name = "SHA256", requires = "server")]
    pub host_key: Option<String>,
}

impl SshArgs {
    pub fn chosen(self) -> Option<Ssh> {
        Some(Ssh {
            server: self.server?,
            user: self.user?,
            key: self.ssh_key?,
            host_key: self.host_key?,
        })
    }
}

fn role(text: &str) -> Result<Role, String> {
    match text {
        "standby" => Ok(Role::Standby),
        "witness" => Ok(Role::Witness),
        "worker" => Ok(Role::Worker),
        "phone" => Ok(Role::Phone),
        other => Err(format!("unknown role {other}")),
    }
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
    #[arg(
        long,
        value_name = "IP",
        help = "LAN or SSH listener IP (defaults to loopback)"
    )]
    pub bind: Option<IpAddr>,
    #[arg(
        long = "pin",
        value_name = "NAME=FINGERPRINT",
        help = "Trust the remote-key fingerprint of this member"
    )]
    pub pins: Vec<String>,
    #[command(flatten)]
    pub ssh: SshArgs,
    #[arg(long, value_name = "ADDRESS")]
    pub remote_listen: Option<SocketAddr>,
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
    Lan,
    Ssh,
}

#[derive(Clone)]
pub(crate) struct Offer {
    pub name: String,
    pub role: Role,
    pub pin: Option<NodeKey>,
}

impl FromStr for Offer {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (name, role) = text.split_once('=').ok_or("expected NAME=ROLE")?;
        let role = self::role(role)?;
        Ok(Self {
            name: name.to_owned(),
            role,
            pin: None,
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
