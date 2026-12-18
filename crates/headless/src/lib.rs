pub mod access;
mod account_sign_in;
mod args;
mod config;
mod copies;
mod credentials;
mod enroll;
mod integrations;
mod local;
mod loopback;
mod mcp;
mod peers;
pub use peers::LOCK as SERVICE_LOCK;
mod phone;
pub mod proxy;
mod proxy_service;
mod remote;
pub mod removal;
mod run;
mod service;
mod settings;
mod staged;
mod standalone;
#[cfg(unix)]
pub use local::socket::local_socket;
mod status;
pub use phone::diagnostics::{FlushOutcome, flush as flush_phone_diagnostics};
pub use service::cloud::{
    LockedWorkspace, Runtime as CloudRuntime, recovery::Unlocked as UnlockedRecovery,
};
pub use standalone::dispatch;
mod state;
pub mod system1;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod tools;
mod transfer;
mod update;
mod view;
mod worker;

use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::ExitCode;

use clap::Parser;

pub fn desktop_key(directory: &Path) -> io::Result<String> {
    remote::fingerprint(directory)
}

#[must_use]
pub fn linked_to(directory: &Path, host: &Path) -> bool {
    orbist_trace::skip!("Compare pinned host identity without logging device keys");
    remote::saved_routes(directory)
        .is_ok_and(|routes| remote::fingerprint(host).is_ok_and(|pin| pin == routes.pin))
}

pub fn join_home(directory: &Path, link: &str) -> io::Result<()> {
    remote::join(directory, link, None)
}

pub fn leave_home(directory: &Path) -> io::Result<()> {
    remote::leave(directory)
}

#[must_use]
pub fn joined_home(directory: &Path) -> bool {
    remote::joined(directory)
}

pub fn start(service_prefix: &[&str], arguments: impl IntoIterator<Item = OsString>) -> ExitCode {
    start_with_cloud(service_prefix, arguments, CloudRuntime::open)
}

pub type OpenCloud = fn(&Path) -> io::Result<CloudRuntime>;

const IMPLIED_NOTICE: &str = "No subcommand given; starting the coordinator. Run 'orbist --headless --help' to see the subcommands.";

pub fn headless_command(arguments: &mut Vec<OsString>) -> Option<usize> {
    orbist_trace::skip!("Argument parsing precedes trace startup and may include credentials");
    let (command, implied) = rewrite(arguments)?;
    if implied {
        orbist_trace::err!("{IMPLIED_NOTICE}");
    }
    Some(command)
}

fn rewrite(arguments: &mut Vec<OsString>) -> Option<(usize, bool)> {
    orbist_trace::skip!("Pure argument rewrite that runs before trace startup");
    let flag = 1 + usize::from(arguments.get(1).is_some_and(|arg| arg == "--debug"));
    if arguments.get(flag)? != "--headless" {
        return None;
    }
    arguments.remove(flag);
    arguments[0] = "orbist --headless".into();
    let command = 1 + usize::from(arguments.get(1).is_some_and(|arg| arg == "--debug"));
    let implied = arguments.len() == command;
    if implied {
        arguments.push("coordinator".into());
    }
    Some((command, implied))
}

pub fn start_with_cloud(
    service_prefix: &[&str],
    arguments: impl IntoIterator<Item = OsString>,
    open_cloud: OpenCloud,
) -> ExitCode {
    let mut arguments: Vec<OsString> = arguments.into_iter().collect();
    let standalone = service_prefix.is_empty();
    let service_prefix = if standalone && headless_command(&mut arguments).is_some() {
        &["--headless"][..]
    } else {
        service_prefix
    };
    if let Some(code) = dispatch(&arguments, None) {
        return code;
    }
    let restart = update::Restart::new(service_prefix, &arguments, standalone);
    let cli = args::Cli::parse_from(arguments);
    let mode: &'static str = (&cli.command).into();
    let _trace = if cli.debug {
        match orbist_trace::start(mode) {
            Ok(guard) => Some(guard),
            Err(error) => {
                orbist_trace::err!("Cannot start debug trace: {error}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };
    orbist_trace::event!("headless.started", "command": mode, "standalone": standalone);
    let ran = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| ("runtime", error.to_string()))
        .and_then(|runtime| {
            runtime
                .block_on(run::run(cli, service_prefix, restart, open_cloud))
                .map_err(|error| ((&error).into(), error.to_string()))
        });
    match ran {
        Ok(()) => {
            orbist_trace::event!("headless.finished", "command": mode);
            ExitCode::SUCCESS
        }
        Err((category, error)) => {
            orbist_trace::event!("headless.failed", "command": mode, "error": category);
            orbist_trace::err!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[test]
fn recognizes_only_leading_headless_and_debug_flags() {
    let mut plain = vec!["orbist".into(), "--debug".into()];
    assert_eq!(headless_command(&mut plain), None);
    for flags in [["--debug", "--headless"], ["--headless", "--debug"]] {
        let mut args = vec!["orbist".into(), flags[0].into(), flags[1].into()];
        assert_eq!(rewrite(&mut args), Some((2, true)));
        assert_eq!(args, ["orbist --headless", "--debug", "coordinator"]);
    }
    let mut named = vec!["orbist".into(), "--headless".into(), "worker".into()];
    assert_eq!(rewrite(&mut named), Some((1, false)));
    assert_eq!(named, ["orbist --headless", "worker"]);
}
