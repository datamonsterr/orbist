use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    str::FromStr,
};

use clap::{Args, Parser, Subcommand, ValueEnum};
use orbist_net::RelayEndpoint;
use orbist_protocol::{NodeKey, Role};

use crate::remote::Ssh;

#[derive(Parser)]
#[command(name = "orbist-headless", version)]
pub(crate) struct Cli {
    #[arg(long, help = "Write a local debug trace to ~/.orbist/traces")]
    pub debug: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, strum_macros::IntoStaticStr)]
#[strum(serialize_all = "kebab-case")]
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
        #[arg(long = "relay", value_name = "ADDRESS=TOKEN")]
        relays: Vec<RelayArg>,
        #[arg(long)]
        no_relay: bool,
    },
    RemoteRoutes {
        #[arg(long)]
        state: PathBuf,
        #[command(flatten)]
        ssh: SshArgs,
        #[arg(long = "relay", value_name = "ADDRESS=TOKEN")]
        relays: Vec<RelayArg>,
        #[arg(long)]
        relay_enabled: Option<bool>,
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
    WorkerConfigure {
        #[arg(long)]
        state: Option<PathBuf>,
        #[arg(long)]
        folder: PathBuf,
        #[arg(long)]
        project: u64,
        #[arg(long)]
        driver: String,
        #[arg(long)]
        account: Option<String>,
        #[arg(long)]
        repository: Option<String>,
        #[arg(long, default_value_t = 1)]
        revision: u64,
        #[arg(long = "grant")]
        grants: Vec<String>,
    },
    Enroll(EnrollArgs),
    Retire {
        #[command(subcommand)]
        action: RetireAction,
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
pub(crate) struct EnrollArgs {
    #[arg(long)]
    pub state: Option<PathBuf>,
    #[arg(long, value_name = "ADDRESS")]
    pub home: Option<SocketAddr>,
    #[arg(long, value_name = "FINGERPRINT")]
    pub pin: Option<String>,
    #[arg(long)]
    pub name: Option<String>,
    #[arg(long, value_parser = role, default_value = "worker")]
    pub role: Role,
    #[arg(long)]
    pub status: bool,
    #[arg(long)]
    pub claim: bool,
    #[arg(long)]
    pub clear: bool,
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
    #[arg(long = "remote-relay", value_name = "ADDRESS=TOKEN")]
    pub remote_relays: Vec<RelayArg>,
    #[arg(long, value_name = "ADDRESS")]
    pub enroll_listen: Option<SocketAddr>,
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

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum, strum_macros::AsRefStr)]
#[strum(serialize_all = "snake_case")]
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

#[derive(Clone)]
pub(crate) struct RelayArg {
    pub address: SocketAddr,
    pub token: String,
}

impl RelayArg {
    pub fn into_endpoint(self, primary: bool) -> RelayEndpoint {
        orbist_trace::skip!(
            "RelayArg::into_endpoint is a pure decision or conversion and the caller records the outcome"
        );
        RelayEndpoint {
            address: self.address,
            token: self.token,
            primary,
            enabled: true,
        }
    }
}

impl FromStr for RelayArg {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        orbist_trace::skip!(
            "<RelayArg as FromStr>::from_str only builds an in-memory value and no transition happens"
        );
        let (address, token) = text.split_once('=').ok_or("expected ADDRESS=TOKEN")?;
        let address = address
            .parse()
            .map_err(|_| format!("bad relay address {address}"))?;
        if token.trim().is_empty() {
            return Err("relay token is empty".to_owned());
        }
        Ok(Self {
            address,
            token: token.to_owned(),
        })
    }
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum RetireModeArg {
    WaitForActiveRuns,
    FailIfBusy,
    InterruptAndStop,
}

#[derive(Subcommand)]
pub(crate) enum RetireAction {
    Preview {
        #[arg(long)]
        state: Option<PathBuf>,
        node: String,
    },
    Start {
        #[arg(long)]
        state: Option<PathBuf>,
        node: String,
        #[arg(long, value_enum, default_value_t = RetireModeArg::WaitForActiveRuns)]
        mode: RetireModeArg,
        #[arg(long, default_value_t = orbist_engine::personal_cloud::DEFAULT_RETIRE_WAIT_SECS)]
        wait_secs: u64,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        keep_trust: bool,
        #[arg(long)]
        keep_machine: bool,
    },
    Status {
        #[arg(long)]
        state: Option<PathBuf>,
        node: String,
    },
    Abort {
        #[arg(long)]
        state: Option<PathBuf>,
        node: String,
    },
    EmergencyRevoke {
        #[arg(long)]
        state: Option<PathBuf>,
        node: String,
        #[arg(long)]
        reason: String,
    },
}
