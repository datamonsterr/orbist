use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    str::FromStr,
};

use clap::{Args, Parser, Subcommand, ValueEnum};
use orbist_protocol::{NodeKey, Role};

use crate::remote::Ssh;

#[derive(Parser)]
#[command(about = "Run an Orbist node or manage its desktop links")]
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
    #[command(about = "Run the coordinator that issues pairing offers and assigns work")]
    Coordinator {
        #[command(flatten)]
        node: NodeArgs,
        #[arg(
            help = "Issue a pairing offer; ROLE is standby, witness, worker or phone (repeatable)"
        )]
        #[arg(long = "offer", value_name = "NAME=ROLE")]
        offers: Vec<Offer>,
        #[arg(help = "Standby replica to admit (repeatable)")]
        #[arg(long = "standby", value_name = "NAME=ADDRESS")]
        standbys: Vec<Peer>,
        #[arg(help = "Witness replica to appoint")]
        #[arg(long, value_name = "NAME=ADDRESS")]
        witness: Option<Peer>,
    },
    #[command(about = "Serve Orbist actions to a coding agent over MCP on stdio")]
    Mcp {
        #[arg(
            help = "State directory (default: orbist/coordinator under $XDG_STATE_HOME, ~/.local/state or %LOCALAPPDATA%)"
        )]
        #[arg(long)]
        state: Option<PathBuf>,
        #[arg(help = "Task the agent serves")]
        #[arg(long, value_name = "TASK")]
        agent: String,
    },
    #[command(about = "Queue a desktop key and role for approval and print a link")]
    RequestDesktop {
        #[arg(
            help = "State directory (default: orbist/coordinator under $XDG_STATE_HOME, ~/.local/state or %LOCALAPPDATA%)"
        )]
        #[arg(long)]
        state: Option<PathBuf>,
        #[arg(help = "Desktop key fingerprint")]
        #[arg(allow_hyphen_values = true)]
        fingerprint: String,
        #[arg(help = "Role for the desktop: standby, witness, worker or phone")]
        #[arg(long, value_parser = role, default_value = "worker")]
        role: Role,
    },
    #[command(about = "Allow a desktop key and role and print a link")]
    AllowDesktop {
        #[arg(
            help = "State directory (default: orbist/coordinator under $XDG_STATE_HOME, ~/.local/state or %LOCALAPPDATA%)"
        )]
        #[arg(long)]
        state: Option<PathBuf>,
        #[arg(help = "Desktop key fingerprint")]
        #[arg(allow_hyphen_values = true)]
        fingerprint: String,
        #[arg(help = "Role for the desktop: standby, witness, worker or phone")]
        #[arg(long, value_parser = role, default_value = "worker")]
        role: Role,
    },
    #[command(about = "Remove an allowed desktop by key fingerprint")]
    ForgetDesktop {
        #[arg(
            help = "State directory (default: orbist/coordinator under $XDG_STATE_HOME, ~/.local/state or %LOCALAPPDATA%)"
        )]
        #[arg(long)]
        state: Option<PathBuf>,
        #[arg(help = "Desktop key fingerprint")]
        #[arg(allow_hyphen_values = true)]
        fingerprint: String,
    },
    #[command(about = "Print this computer's remote key fingerprint")]
    RemoteKey {
        #[arg(help = "Directory that holds the remote key and home link")]
        #[arg(long)]
        state: PathBuf,
    },
    #[command(about = "Save a home link so this computer can reach its home computer")]
    RemoteJoin {
        #[arg(help = "Directory that holds the remote key and home link")]
        #[arg(long)]
        state: PathBuf,
        #[arg(help = "Home link to save")]
        link: String,
        #[command(flatten)]
        ssh: SshArgs,
    },
    #[command(about = "Forget the saved home link")]
    RemoteLeave {
        #[arg(help = "Directory that holds the remote key and home link")]
        #[arg(long)]
        state: PathBuf,
    },
    #[command(about = "Proxy the home computer's local API over the saved link")]
    Remote {
        #[arg(help = "Directory that holds the remote key and home link")]
        #[arg(long)]
        state: PathBuf,
        #[arg(long, hide = true)]
        name: Option<String>,
    },
    #[command(about = "Run a standby replica that follows the home coordinator")]
    Standby(FollowerArgs),
    #[command(about = "Run a witness replica that follows the home coordinator")]
    Witness(FollowerArgs),
    #[command(about = "Print a service unit that starts a headless command at boot")]
    ServiceUnit {
        #[arg(help = "Platform to print the unit for")]
        #[arg(long, value_enum)]
        platform: ServicePlatform,
        #[arg(help = "Headless subcommand and flags the service runs")]
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        arguments: Vec<String>,
    },
    #[command(about = "Run a worker that joins a coordinator with a pairing token")]
    Worker {
        #[command(flatten)]
        node: NodeArgs,
        #[arg(
            help = "Pairing token from a coordinator offer, or - to read it from stdin; prefer --join-file"
        )]
        #[arg(long, value_name = "PAIRING_TOKEN")]
        join: Option<String>,
        #[arg(
            help = "Read the pairing token from a regular file only its owner can access (at most 4096 bytes); on Windows its access rights are not checked"
        )]
        #[arg(long, value_name = "PATH", conflicts_with = "join")]
        join_file: Option<PathBuf>,
        #[arg(help = "Enroll and sync once, then exit")]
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
    #[arg(help = "SSH server to connect through (with --node ssh)")]
    #[arg(long = "ssh", value_name = "ADDRESS", requires_all = ["user", "ssh_key", "host_key"])]
    pub server: Option<SocketAddr>,
    #[arg(help = "SSH user name")]
    #[arg(long = "ssh-user", value_name = "NAME", requires = "server")]
    pub user: Option<String>,
    #[arg(help = "SSH private key file")]
    #[arg(long = "ssh-key", value_name = "FILE", requires = "server")]
    pub ssh_key: Option<PathBuf>,
    #[arg(help = "SSH host key SHA256 fingerprint")]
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

#[cfg(test)]
mod help_tests;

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
    #[arg(help = "Home coordinator to follow")]
    #[arg(long, value_name = "NAME=ADDRESS")]
    pub home: Peer,
    #[arg(help = "Another member of the group (repeatable)")]
    #[arg(long = "peer", value_name = "NAME=ADDRESS")]
    pub peers: Vec<Peer>,
}

#[derive(Args)]
pub(crate) struct NodeArgs {
    #[arg(help = "How the node connects: system or embedded Tailscale, loopback, lan or ssh")]
    #[arg(long = "node", value_enum, default_value_t = NodeKind::System)]
    pub kind: NodeKind,
    #[arg(
        help = "State directory (default: orbist/<coordinator, replica or worker> under $XDG_STATE_HOME, ~/.local/state or %LOCALAPPDATA%)"
    )]
    #[arg(long)]
    pub state: Option<PathBuf>,
    #[arg(help = "Listen port (default 4100 for coordinator, standby and witness)")]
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
    #[arg(help = "Address that serves the local API to desktops on other computers")]
    #[arg(long, value_name = "ADDRESS")]
    pub remote_listen: Option<SocketAddr>,
    #[arg(help = "Address that serves paired phones")]
    #[arg(long, value_name = "ADDRESS")]
    pub phone_listen: Option<SocketAddr>,
    #[arg(help = "Base URL of the relay that carries phone messages")]
    #[arg(long, value_name = "URL", value_parser = crate::phone::relay_url)]
    pub phone_relay: Option<String>,
    #[arg(help = "Device name (required with --node lan or ssh)")]
    #[arg(long)]
    pub name: Option<String>,
    #[arg(help = "Tailnet ID (required with --node loopback; not used with lan or ssh)")]
    #[arg(long, required_if_eq("kind", "loopback"))]
    pub tailnet: Option<String>,
    #[command(flatten)]
    pub update: UpdateArgs,
    #[arg(long, hide = true)]
    pub confine_programs: Option<PathBuf>,
}

#[derive(Args, Clone)]
pub(crate) struct UpdateArgs {
    #[arg(help = "URL of the signed update manifest; turns update checks on")]
    #[arg(long = "update-manifest", value_name = "URL")]
    pub manifest: Option<String>,
    #[arg(help = "Minisign public key that verifies updates (required with --update-manifest)")]
    #[arg(
        long = "update-key",
        value_name = "MINISIGN_KEY",
        env = "ORBIST_UPDATE_KEY"
    )]
    pub key: Option<String>,
    #[arg(help = "Opt in to automatic updates")]
    #[arg(long = "update-automatic")]
    pub automatic: bool,
    #[arg(help = "Seconds between update checks")]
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
    pub worker_flags: String,
}

impl FromStr for Offer {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        orbist_trace::skip!(
            "Argument parsing precedes trace startup; node.start records the offers' node"
        );
        let (name, role) = text.split_once('=').ok_or("expected NAME=ROLE")?;
        let role = self::role(role)?;
        Ok(Self {
            name: name.to_owned(),
            role,
            pin: None,
            worker_flags: String::new(),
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
