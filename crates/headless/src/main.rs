use std::process::ExitCode;

fn main() -> ExitCode {
    orbist_headless::start(&[], std::env::args_os())
}
