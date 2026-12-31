//! The commands, and what `help` says of them.
use crate::{kind, unit, words::find};
use std::io::{self, Write};

pub struct Command {
    pub name: &'static str,
    words: &'static str,
    about: &'static str,
    more: &'static str,
}

const fn command(
    name: &'static str,
    words: &'static str,
    about: &'static str,
    more: &'static str,
) -> Command {
    Command { name, words, about, more }
}

pub const LABELS: [&str; 10] = ["amiga", "atari", "bsd", "dvh", "gpt", "loop", "mac", "msdos", "pc98", "sun"];

pub const COMMANDS: [Command; 19] = [
    command(
        "align-check",
        "min|opt N",
        "tell whether partition N is aligned",
        "min asks for the least that the disk needs, and opt for what it is fastest with. A script\ngets the answer as the exit status.",
    ),
    command("help", "[COMMAND]", "list the commands, or explain one", ""),
    command(
        "mklabel",
        "KIND",
        "write a new, empty partition table",
        "All partitions of the old table are gone then. KIND is gpt or msdos, or that of a computer\nthat is no PC: amiga, atari, bsd, dvh for SGI, mac, pc98, or sun. loop is a disk without a table.",
    ),
    command("mktable", "KIND", "the same as mklabel", ""),
    command(
        "mkpart",
        "[NAME|TYPE] [FS] START END",
        "make a partition",
        "On a gpt, amiga, mac, or pc98 disk the first word is the name of the partition. On an msdos,\natari, or dvh disk it is primary, extended, or logical. On a bsd or sun disk there is none. FS\nonly chooses the type of the partition: make the file system with mkfs(1).",
    ),
    command("name", "N NAME", "name partition N", "Quote a name with blanks twice on the command line of a shell. The partitions of msdos, atari,\nbsd, and sun disks have no names. On a dvh disk, the files in the volume header have some."),
    command(
        "print",
        "[devices|free|list|all|N]",
        "show the partition table",
        "devices shows the disks, free also shows the free parts, list and all show the tables of all\ndisks, and a number only asks whether there is such a partition.",
    ),
    command("quit", "", "leave", ""),
    command(
        "rescue",
        "START END",
        "find a file system that no partition has",
        "It searches from START to END, and offers a partition for what it finds.",
    ),
    command(
        "resizepart",
        "N END",
        "move the end of partition N",
        "The file system in it keeps its size. Make it smaller first, or larger afterwards.",
    ),
    command("rm", "N", "delete partition N", ""),
    command("select", "DISK", "work on another disk", ""),
    command("disk_set", "FLAG on|off", "set or clear a flag of the disk", "A gpt disk has the flag pmbr_boot."),
    command("disk_toggle", "FLAG", "turn a flag of the disk over", "A gpt disk has the flag pmbr_boot."),
    command("set", "N FLAG on|off", "set or clear a flag of partition N", ""),
    command("toggle", "N FLAG", "turn a flag of partition N over", ""),
    command(
        "type",
        "N ID",
        "set the type of partition N",
        "ID is a UUID on a gpt disk, and a hexadecimal number up to 0xff on an msdos disk.",
    ),
    command("unit", "UNIT", "show and read numbers in this unit", ""),
    command("version", "", "show the version", ""),
];

pub fn names() -> impl Iterator<Item = &'static str> {
    COMMANDS.iter().map(|c| c.name)
}

/// The words that can follow a command, for the completion.
pub fn follows(command: &str) -> Vec<&'static str> {
    match find(names(), command) {
        Some("align-check") => vec!["minimal", "optimal"],
        Some("help") => names().collect(),
        Some("mklabel" | "mktable") => LABELS.to_vec(),
        Some("mkpart") => {
            let own = ["primary", "logical", "extended"].into_iter();
            own.chain(kind::systems()).collect()
        }
        Some("print") => vec!["devices", "free", "list", "all"],
        Some("disk_set" | "disk_toggle") => vec!["pmbr_boot", "on", "off"],
        Some("set" | "toggle") => kind::names().into_iter().chain(["on", "off"]).collect(),
        Some("unit") => unit::UNITS.iter().map(|(name, _)| *name).collect(),
        _ => Vec::new(),
    }
}

/// List the commands.
pub fn list(out: &mut impl Write) -> io::Result<()> {
    for c in &COMMANDS {
        let start = format!("{} {}", c.name, c.words);
        writeln!(out, "  {:<34}{}", start.trim_end(), c.about)?;
    }
    Ok(())
}

/// Explain a command.
pub fn explain(name: &str, out: &mut impl Write) -> io::Result<()> {
    let Some(c) = COMMANDS.iter().find(|c| c.name == name) else {
        return Ok(());
    };
    writeln!(out, "  {:<34}{}", format!("{} {}", c.name, c.words).trim_end(), c.about)?;
    if !c.more.is_empty() {
        writeln!(out, "\n{}", c.more)?;
    }
    let list = |out: &mut dyn Write, what: &str, words: Vec<&str>| {
        let mut line = format!("\n{what}:");
        for word in words {
            if line.len() - line.rfind('\n').unwrap_or(0) + word.len() > 78 {
                line.push('\n');
            }
            line.push(' ');
            line.push_str(word);
        }
        writeln!(out, "{line}")
    };
    match name {
        "mkpart" => list(out, "FS is one of", kind::systems()),
        "set" | "toggle" => list(out, "The flags are, as far as the table has them", kind::names()),
        "unit" => list(out, "UNIT is one of", unit::UNITS.iter().map(|(name, _)| *name).collect()),
        _ => Ok(()),
    }
}
