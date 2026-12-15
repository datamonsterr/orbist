pub mod access;
mod args;
pub mod enroll;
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

pub fn start_with_cloud(
    service_prefix: &[&str],
    arguments: impl IntoIterator<Item = OsString>,
    open_cloud: OpenCloud,
) -> ExitCode {
    let mut arguments: Vec<OsString> = arguments.into_iter().collect();
    let standalone = service_prefix.is_empty();
    let service_prefix = if standalone && arguments.get(1).is_some_and(|arg| arg == "--headless") {
        arguments.remove(0);
        arguments[0] = "orbist --headless".into();
        if arguments.len() == 1 {
            arguments.push("coordinator".into());
        }
        &["--headless"][..]
    } else {
        service_prefix
    };
    if let Some(code) = dispatch(&arguments, None) {
        return code;
    }
    let restart = update::Restart::new(service_prefix, &arguments, standalone);
    let cli = args::Cli::parse_from(arguments);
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
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
