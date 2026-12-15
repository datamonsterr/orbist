pub mod access;
mod args;
mod local;
mod loopback;
mod mcp;
mod phone;
pub mod proxy;
mod proxy_service;
mod remote;
mod run;
mod service;
mod settings;
mod staged;
mod standalone;
pub use service::cloud::{Runtime as CloudRuntime, recovery::Unlocked as UnlockedRecovery};
pub use standalone::dispatch;
mod state;
pub mod system1;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod tools;
mod update;
mod view;

use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::ExitCode;

use clap::Parser;

pub fn desktop_key(directory: &Path) -> io::Result<String> {
    remote::fingerprint(directory)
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

fn normalize_standalone(arguments: &mut Vec<OsString>) -> &'static [&'static str] {
    if arguments.get(1).is_some_and(|arg| arg == "--headless") {
        arguments.remove(0);
        arguments[0] = "orbist --headless".into();
        if arguments.len() == 1 || (arguments.len() == 2 && arguments[1] == "--debug") {
            arguments.push("coordinator".into());
        }
        &["--headless"]
    } else if arguments.get(1).is_some_and(|arg| arg == "--debug")
        && arguments.get(2).is_some_and(|arg| arg == "--headless")
    {
        arguments.remove(2);
        arguments[0] = "orbist --headless".into();
        if arguments.len() == 2 {
            arguments.push("coordinator".into());
        }
        &["--headless"]
    } else {
        &[]
    }
}

const fn command_mode(command: &args::Command) -> &'static str {
    match command {
        args::Command::Coordinator { .. } => "coordinator",
        args::Command::Mcp { .. } => "mcp",
        args::Command::RequestDesktop { .. } => "request-desktop",
        args::Command::AllowDesktop { .. } => "allow-desktop",
        args::Command::ForgetDesktop { .. } => "forget-desktop",
        args::Command::RemoteKey { .. } => "remote-key",
        args::Command::RemoteJoin { .. } => "remote-join",
        args::Command::RemoteLeave { .. } => "remote-leave",
        args::Command::Remote { .. } => "remote",
        args::Command::Standby(_) => "standby",
        args::Command::Witness(_) => "witness",
        args::Command::ServiceUnit { .. } => "service-unit",
        args::Command::Worker { .. } => "worker",
    }
}

pub fn start_with_cloud(
    service_prefix: &[&str],
    arguments: impl IntoIterator<Item = OsString>,
    open_cloud: OpenCloud,
) -> ExitCode {
    let mut arguments: Vec<OsString> = arguments.into_iter().collect();
    let standalone = service_prefix.is_empty();
    let service_prefix = if standalone {
        normalize_standalone(&mut arguments)
    } else {
        service_prefix
    };
    if let Some(code) = dispatch(&arguments, None) {
        return code;
    }
    let restart = update::Restart::new(service_prefix, &arguments, standalone);
    let cli = args::Cli::parse_from(arguments);
    let mode = command_mode(&cli.command);
    let _trace = if cli.debug {
        match orbist_trace::start(mode) {
            Ok(guard) => Some(guard),
            Err(error) => {
                eprintln!("Cannot start debug trace: {error}");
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
        .map_err(|error| error.to_string())
        .and_then(|runtime| {
            runtime
                .block_on(run::run(cli, service_prefix, restart, open_cloud))
                .map_err(|error| error.to_string())
        });
    match ran {
        Ok(()) => {
            orbist_trace::event!("headless.finished", "command": mode);
            ExitCode::SUCCESS
        }
        Err(error) => {
            orbist_trace::event!("headless.failed", "command": mode, "error": &error);
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn normalizes_standalone_headless_and_debug_flags() {
        let mut plain = os(&["orbist-headless", "--debug", "coordinator"]);
        assert!(normalize_standalone(&mut plain).is_empty());
        assert_eq!(plain, os(&["orbist-headless", "--debug", "coordinator"]));

        let mut headless_only = os(&["orbist-headless", "--headless"]);
        assert_eq!(normalize_standalone(&mut headless_only), &["--headless"]);
        assert_eq!(headless_only, os(&["orbist --headless", "coordinator"]));

        let mut headless_debug = os(&["orbist-headless", "--headless", "--debug"]);
        assert_eq!(normalize_standalone(&mut headless_debug), &["--headless"]);
        assert_eq!(
            headless_debug,
            os(&["orbist --headless", "--debug", "coordinator"])
        );

        let mut debug_headless = os(&["orbist-headless", "--debug", "--headless"]);
        assert_eq!(normalize_standalone(&mut debug_headless), &["--headless"]);
        assert_eq!(
            debug_headless,
            os(&["orbist --headless", "--debug", "coordinator"])
        );

        let mut service_tail = os(&[
            "orbist-headless",
            "--headless",
            "service-unit",
            "--platform",
            "linux",
            "coordinator",
            "--debug",
        ]);
        assert_eq!(normalize_standalone(&mut service_tail), &["--headless"]);
        assert_eq!(
            service_tail,
            os(&[
                "orbist --headless",
                "service-unit",
                "--platform",
                "linux",
                "coordinator",
                "--debug",
            ])
        );
    }

    #[test]
    fn parses_debug_without_consuming_service_unit_tail() {
        let parsed = args::Cli::try_parse_from([
            "orbist-headless",
            "--debug",
            "service-unit",
            "--platform",
            "linux",
            "coordinator",
        ]);
        assert!(parsed.is_ok());
        if let Ok(cli) = parsed {
            assert!(cli.debug);
            assert!(matches!(
                cli.command,
                args::Command::ServiceUnit { ref arguments, .. }
                    if arguments == &["coordinator"]
            ));
        }

        let tail = args::Cli::try_parse_from([
            "orbist-headless",
            "service-unit",
            "--platform",
            "linux",
            "coordinator",
            "--debug",
        ]);
        assert!(tail.is_ok());
        if let Ok(cli) = tail {
            assert!(!cli.debug);
            assert!(matches!(
                cli.command,
                args::Command::ServiceUnit { ref arguments, .. }
                    if arguments == &["coordinator", "--debug"]
            ));
        }
    }
}
