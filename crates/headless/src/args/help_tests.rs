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
