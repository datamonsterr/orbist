mod args;
mod loopback;
mod run;
mod state;

use std::ffi::OsString;
use std::process::ExitCode;

use clap::Parser;

pub fn start(service_prefix: &[&str], arguments: impl IntoIterator<Item = OsString>) -> ExitCode {
    let cli = args::Cli::parse_from(arguments);
    let ran = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())
        .and_then(|runtime| {
            runtime
                .block_on(run::run(cli, service_prefix))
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
