use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    str::FromStr,
};

use clap::{Args, Parser, Subcommand, ValueEnum};
use orbist_net::RelayEndpoint;
use orbist_protocol::{NodeKey, Role};

use crate::remote::Ssh;

const LAN_HELP: &str = "Local maintenance: orbist clean or orbist uninstall [--dry-run] [--yes]
LAN pairing: orbist --headless coordinator --node lan --name desk --bind <LAN_IP>
On the worker run the printed orbist worker --join <code> or scan the QR.
Fingerprints are verified automatically. A fresh code appears after use or 10 minutes.
For private offer tokens use --join - (stdin) or --join-file PATH.";

#[derive(Parser)]
#[command(after_help = LAN_HELP)]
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
    #[command(about = "Inspect, migrate or reconcile an inherited Orbist home")]
    Config(Box<crate::config::Options>),
    #[command(
        about = "Run the coordinator that issues pairing offers and assigns work; submit tasks from the desktop app or MCP"
    )]
    #[command(after_help = LAN_HELP)]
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
        #[arg(long, hide = true)]
        desktop_started: bool,
    },
    #[command(
        about = "Serve Orbist actions to a coding agent over MCP on stdio; this and the desktop app are how tasks are submitted"
    )]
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
    #[command(
        name = "system1-token",
        about = "Store a configured provider API token from stdin or remove it"
    )]
    System1Token {
        #[arg(
            help = "State directory (default: orbist/coordinator under $XDG_STATE_HOME, ~/.local/state or %LOCALAPPDATA%)"
        )]
        #[arg(long)]
        state: Option<PathBuf>,
        #[arg(help = "Provider API key name from system1-providers.json")]
        name: String,
        #[arg(help = "Remove the stored token instead of reading one from stdin")]
        #[arg(long)]
        remove: bool,
    },
    #[command(about = "Store an Orbist sign-in client secret from stdin or remove it")]
    OidcSecret {
        #[arg(long, help = "State directory of the local coordinator")]
        state: Option<PathBuf>,
        #[arg(value_parser = ["github", "google"], help = "Registered sign-in provider")]
        provider: String,
        #[arg(long, help = "Remove the client secret without reading stdin")]
        remove: bool,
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
    #[command(about = "Show each fleet member's health as seen by the running coordinator")]
    Status {
        #[arg(
            help = "State directory (default: orbist/coordinator under $XDG_STATE_HOME, ~/.local/state or %LOCALAPPDATA%)"
        )]
        #[arg(long)]
        state: Option<PathBuf>,
        #[arg(help = "Print machine-readable JSON instead of text")]
        #[arg(long)]
        json: bool,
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
        #[arg(help = "Relay to reach the home through when no direct path works (repeatable)")]
        #[arg(long = "relay", value_name = "ADDRESS=TOKEN")]
        relays: Vec<RelayArg>,
        #[arg(help = "Save the link with relays turned off")]
        #[arg(long)]
        no_relay: bool,
    },
    #[command(about = "Change the saved routes to the home computer")]
    RemoteRoutes {
        #[arg(help = "Directory that holds the remote key and home link")]
        #[arg(long)]
        state: PathBuf,
        #[command(flatten)]
        ssh: SshArgs,
        #[arg(help = "Relay that replaces the saved relays (repeatable)")]
        #[arg(long = "relay", value_name = "ADDRESS=TOKEN")]
        relays: Vec<RelayArg>,
        #[arg(help = "Turn the saved relays on or off")]
        #[arg(long)]
        relay_enabled: Option<bool>,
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
    #[command(about = "Set which folder, driver and account this worker uses for a project")]
    WorkerConfigure {
        #[arg(
            help = "State directory (default: orbist/coordinator under $XDG_STATE_HOME, ~/.local/state or %LOCALAPPDATA%)"
        )]
        #[arg(long)]
        state: Option<PathBuf>,
        #[arg(help = "Project folder on this computer")]
        #[arg(long)]
        folder: PathBuf,
        #[arg(help = "Project ID on the home computer")]
        #[arg(long)]
        project: u64,
        #[arg(help = "Agent driver that runs the work, such as codex or claude")]
        #[arg(long)]
        driver: String,
        #[arg(help = "Provider account the driver signs in with")]
        #[arg(long)]
        account: Option<String>,
        #[arg(help = "Repository identity the folder must match")]
        #[arg(long)]
        repository: Option<String>,
        #[arg(help = "Project revision this configuration applies to")]
        #[arg(long, default_value_t = 1)]
        revision: u64,
        #[arg(help = "Permission granted to runs in this folder (repeatable)")]
        #[arg(long = "grant")]
        grants: Vec<String>,
    },
    #[command(about = "Request enrollment with a home computer and claim it once approved")]
    Enroll(EnrollArgs),
    #[command(
        about = "Retire a worker or other machine from the fleet, removing its access, or revoke a lost one at once"
    )]
    Retire {
        #[command(subcommand)]
        action: RetireAction,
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
    #[command(after_help = LAN_HELP)]
    Worker {
        #[command(flatten)]
        node: NodeArgs,
        #[arg(help = "One-time LAN code, or - to read a code or pairing token from stdin")]
        #[arg(long, value_name = "CODE")]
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
pub(crate) struct EnrollArgs {
    #[arg(
        help = "State directory (default: orbist/coordinator under $XDG_STATE_HOME, ~/.local/state or %LOCALAPPDATA%)"
    )]
    #[arg(long)]
    pub state: Option<PathBuf>,
    #[arg(help = "Address of the home computer")]
    #[arg(long, value_name = "ADDRESS")]
    pub home: Option<SocketAddr>,
    #[arg(help = "Fingerprint of the home computer key")]
    #[arg(long, value_name = "FINGERPRINT")]
    pub pin: Option<String>,
    #[arg(help = "Name this computer enrolls as")]
    #[arg(long)]
    pub name: Option<String>,
    #[arg(help = "Role to request: standby, witness, worker or phone")]
    #[arg(long, value_parser = role, default_value = "worker")]
    pub role: Role,
    #[arg(help = "Report the state of a pending enrollment and stop")]
    #[arg(long)]
    pub status: bool,
    #[arg(help = "Claim an approved enrollment and save its credentials")]
    #[arg(long)]
    pub claim: bool,
    #[arg(help = "Forget a pending enrollment")]
    #[arg(long)]
    pub clear: bool,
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
    #[arg(help = "Relay that carries remote desktop traffic (repeatable)")]
    #[arg(long = "remote-relay", value_name = "ADDRESS=TOKEN")]
    pub remote_relays: Vec<RelayArg>,
    #[arg(help = "Address that accepts enrollment requests from new computers")]
    #[arg(long, value_name = "ADDRESS")]
    pub enroll_listen: Option<SocketAddr>,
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
    #[arg(help = "Check stable releases or both nightly and stable releases")]
    #[arg(long = "update-channel", default_value = "stable", value_parser = ["stable", "nightly"])]
    pub channel: String,
    #[arg(help = "Override the channel's update manifest URL")]
    #[arg(long = "update-manifest", value_name = "URL")]
    pub manifest: Option<String>,
    #[arg(help = "Override the built-in minisign public key")]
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
    #[command(about = "Show what retiring a machine would block or move")]
    Preview {
        #[arg(
            help = "State directory (default: orbist/coordinator under $XDG_STATE_HOME, ~/.local/state or %LOCALAPPDATA%)"
        )]
        #[arg(long)]
        state: Option<PathBuf>,
        #[arg(help = "Node key of the machine")]
        node: String,
    },
    #[command(
        about = "Start or resume retiring a worker or other machine, removing it from the fleet"
    )]
    Start {
        #[arg(
            help = "State directory (default: orbist/coordinator under $XDG_STATE_HOME, ~/.local/state or %LOCALAPPDATA%)"
        )]
        #[arg(long)]
        state: Option<PathBuf>,
        #[arg(help = "Node key of the machine")]
        node: String,
        #[arg(help = "How to treat active runs")]
        #[arg(long, value_enum, default_value_t = RetireModeArg::WaitForActiveRuns)]
        mode: RetireModeArg,
        #[arg(help = "Longest wait for active runs, in seconds")]
        #[arg(long, default_value_t = orbist_engine::personal_cloud::DEFAULT_RETIRE_WAIT_SECS)]
        wait_secs: u64,
        #[arg(help = "Report the stages without changing anything")]
        #[arg(long)]
        dry_run: bool,
        #[arg(help = "Keep the machine trusted after retirement")]
        #[arg(long)]
        keep_trust: bool,
        #[arg(help = "Keep the machine listed after retirement")]
        #[arg(long)]
        keep_machine: bool,
    },
    #[command(about = "Show the progress of a retirement")]
    Status {
        #[arg(
            help = "State directory (default: orbist/coordinator under $XDG_STATE_HOME, ~/.local/state or %LOCALAPPDATA%)"
        )]
        #[arg(long)]
        state: Option<PathBuf>,
        #[arg(help = "Node key of the machine")]
        node: String,
    },
    #[command(about = "Stop a retirement and resume new work on the machine")]
    Abort {
        #[arg(
            help = "State directory (default: orbist/coordinator under $XDG_STATE_HOME, ~/.local/state or %LOCALAPPDATA%)"
        )]
        #[arg(long)]
        state: Option<PathBuf>,
        #[arg(help = "Node key of the machine")]
        node: String,
    },
    #[command(
        about = "Remove a lost or compromised worker or machine and revoke its access immediately"
    )]
    EmergencyRevoke {
        #[arg(
            help = "State directory (default: orbist/coordinator under $XDG_STATE_HOME, ~/.local/state or %LOCALAPPDATA%)"
        )]
        #[arg(long)]
        state: Option<PathBuf>,
        #[arg(help = "Node key of the machine")]
        node: String,
        #[arg(help = "Why the machine is revoked")]
        #[arg(long)]
        reason: String,
    },
}
