use clap::{Command, CommandFactory};

use super::Cli;

fn missing(command: &Command, path: &str, found: &mut Vec<String>) {
    for argument in command.get_arguments() {
        let id = argument.get_id().as_str();
        if argument.is_hide_set() || id == "help" || id == "version" {
            continue;
        }
        if argument.get_help().is_none() {
            found.push(format!("{path} argument {id}"));
        }
    }
    for sub in command.get_subcommands() {
        let name = sub.get_name();
        if sub.is_hide_set() || name == "help" {
            continue;
        }
        let here = format!("{path} {name}");
        if sub.get_about().is_none() {
            found.push(format!("{here} subcommand"));
        }
        missing(sub, &here, found);
    }
}

#[test]
fn every_subcommand_and_argument_has_help() {
    let root = <Cli as CommandFactory>::command();
    assert!(
        root.get_about().is_some(),
        "the top-level command has no about"
    );
    let mut found = Vec::new();
    missing(&root, root.get_name(), &mut found);
    assert!(found.is_empty(), "missing help: {found:#?}");
}

#[test]
fn update_channel_defaults_to_stable_and_accepts_nightly_with_an_override()
-> Result<(), Box<dyn std::error::Error>> {
    use clap::Parser;
    let parse = |flags: &[&str]| -> Result<_, Box<dyn std::error::Error>> {
        let base = [
            "orbist-headless",
            "coordinator",
            "--node",
            "loopback",
            "--name",
            "desk",
            "--tailnet",
            "acme",
        ];
        let cli = Cli::try_parse_from(base.into_iter().chain(flags.iter().copied()))?;
        let super::Command::Coordinator { node, .. } = cli.command else {
            return Err("expected coordinator".into());
        };
        Ok(node.update)
    };
    let defaults = parse(&[])?;
    assert_eq!(defaults.channel, "stable");
    assert_eq!(defaults.interval, 21600);
    assert!(!defaults.automatic);
    assert!(defaults.manifest.is_none());
    let url = "https://example.invalid/manifest.json";
    let custom = parse(&[
        "--update-channel",
        "nightly",
        "--update-manifest",
        url,
        "--update-automatic",
    ])?;
    assert_eq!(custom.channel, "nightly");
    assert_eq!(custom.manifest.as_deref(), Some(url));
    assert!(custom.automatic);
    assert!(parse(&["--update-channel", "invalid"]).is_err());
    Ok(())
}
