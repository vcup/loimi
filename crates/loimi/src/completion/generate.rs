//! clap_complete 4.6 stops Fish at depth two and omits positional values.
//! Its PowerShell and Elvish generators treat positionals as subcommands and
//! have no value completions. Bash needs to distinguish positional indexes
//! and option values from actual subcommands. Derive all candidates from Clap.
use super::Shell;
use clap::{Arg, Command, ValueHint};
use std::{
    collections::BTreeSet,
    io::{self, Write},
};

fn walk(command: &Command, emit: &mut impl FnMut(&Command) -> io::Result<()>) -> io::Result<()> {
    emit(command)?;
    for sub in command.get_subcommands().filter(|s| !s.is_hide_set()) {
        walk(sub, emit)?;
    }
    Ok(())
}

fn flags(arg: &Arg) -> impl Iterator<Item = String> {
    arg.get_short()
        .map(|s| format!("-{s}"))
        .into_iter()
        .chain(arg.get_long().map(|l| format!("--{l}")))
}

fn values(arg: &Arg) -> Vec<String> {
    arg.get_possible_values()
        .into_iter()
        .filter(|v| !v.is_hide_set())
        .map(|v| v.get_name().to_owned())
        .collect()
}

// Each command maps to its children and flags. Command + flag or #position
// maps to the allowed values. Empty rows still consume one option value.
pub(super) fn table(root: &Command, shell: Shell, out: &mut Vec<u8>) -> io::Result<()> {
    let template = match shell {
        Shell::Powershell => include_str!("powershell.ps1"),
        Shell::Elvish => include_str!("elvish.elv"),
        Shell::Bash => include_str!("bash.bash"),
        _ => unreachable!(),
    };
    let (before, after) = template.split_once("@TABLE@").unwrap();
    write!(out, "{before}")?;
    let mut row = |key: &str, items: &[String]| {
        let escape = if shell == Shell::Bash { "'\\''" } else { "''" };
        let quote = |s: &str| format!("'{}'", s.replace('\'', escape));
        let list = items.iter().map(|s| quote(s)).collect::<Vec<_>>();
        match shell {
            Shell::Powershell => writeln!(out, "        {} = @({})", quote(key), list.join(", ")),
            Shell::Elvish => writeln!(out, "        &{}=[{}]", quote(key), list.join(" ")),
            Shell::Bash => writeln!(out, "        {}) items=({}) ;;", quote(key), list.join(" ")),
            _ => unreachable!(),
        }
    };
    walk(root, &mut |cmd| {
        let name = cmd.get_bin_name().unwrap();
        let mut items: Vec<_> = cmd
            .get_subcommands()
            .filter(|s| !s.is_hide_set())
            .map(|s| s.get_name().to_owned())
            .collect();
        for arg in cmd.get_arguments().filter(|a| !a.is_hide_set()) {
            let choices = match arg.get_value_hint() {
                ValueHint::FilePath | ValueHint::AnyPath => vec![":file".into()],
                ValueHint::DirPath => vec![":dir".into()],
                _ => values(arg),
            };
            if let Some(index) = arg.get_index() {
                if !choices.is_empty() {
                    row(&format!("{name} #{index}"), &choices)?;
                }
            } else {
                for flag in flags(arg) {
                    if arg.get_action().takes_values() {
                        row(&format!("{name} {flag}"), &choices)?;
                    }
                    items.push(flag);
                }
            }
        }
        row(name, &items)
    })?;
    writeln!(out, "{after}")
}

pub(super) fn fish(root: &Command, out: &mut Vec<u8>) -> io::Result<()> {
    let mut options = BTreeSet::new();
    walk(root, &mut |cmd| {
        options.extend(cmd.get_opts().flat_map(flags));
        Ok(())
    })?;
    let options = options.into_iter().collect::<Vec<_>>().join(" ");
    writeln!(
        out,
        "{}",
        include_str!("context.fish").replace("@OPTIONS@", &options)
    )?;
    let help = |text: &clap::builder::StyledStr| {
        text.to_string()
            .replace('\\', "\\\\")
            .replace('\'', "\\'")
            .replace('\n', " ")
    };
    walk(root, &mut |cmd| {
        let name = cmd.get_bin_name().unwrap();
        let base = |index| format!("complete -c loimi -n '__loimi_at {index} {name}'");
        for sub in cmd.get_subcommands().filter(|s| !s.is_hide_set()) {
            writeln!(
                out,
                "{} -f -a {} -d '{}'",
                base(1),
                sub.get_name(),
                help(sub.get_about().unwrap_or_default())
            )?;
        }
        for arg in cmd.get_arguments().filter(|a| !a.is_hide_set()) {
            let choices = values(arg);
            if arg.is_positional() && choices.is_empty() {
                continue;
            }
            write!(out, "{}", base(arg.get_index().unwrap_or(0)))?;
            if let Some(s) = arg.get_short() {
                write!(out, " -s {s}")?;
            }
            if let Some(l) = arg.get_long() {
                write!(out, " -l {l}")?;
            }
            if let Some(desc) = arg.get_help() {
                write!(out, " -d '{}'", help(desc))?;
            }
            if !arg.is_positional() && arg.get_action().takes_values() {
                write!(out, " -r")?;
            }
            if !choices.is_empty() {
                write!(out, " -f -a '{}'", choices.join(" "))?;
            } else {
                match arg.get_value_hint() {
                    ValueHint::FilePath | ValueHint::AnyPath => write!(out, " -F")?,
                    ValueHint::DirPath => write!(out, " -f -a '(__fish_complete_directories)'")?,
                    _ => write!(out, " -f")?,
                }
            }
            writeln!(out)?;
        }
        Ok(())
    })
}
