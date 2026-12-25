//! top(1) §3a: the fields, in the order in which -O lists them, which is also the
//! order of their numbers in the settings file.

/// Room for a field, without the space after it.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Room {
    Fixed(usize),
    /// `X` adds to it.
    Grows(usize),
    /// A share of what the others leave.
    Rest,
}
use Room::{Fixed, Grows, Rest};

/// What a value is, for its place in the column and for a comparison.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Text,
    Number,
    /// KiB, which `e` scales.
    Memory,
    Counter,
}
use Kind::{Counter, Memory, Number, Text};

pub(super) struct Field {
    pub name: &'static str,
    /// For the screen of the fields, at most 20 cells.
    pub about: &'static str,
    pub room: Room,
    pub kind: Kind,
}
const fn field(name: &'static str, room: Room, kind: Kind, about: &'static str) -> Field {
    Field {
        name,
        about,
        room,
        kind,
    }
}

pub(super) const FIELDS: [Field; 78] = [
    field("PID", Fixed(7), Number, "Task ID"),
    field("PPID", Fixed(7), Number, "ID of the parent"),
    field("UID", Grows(5), Number, "Effective user ID"),
    field("USER", Grows(8), Text, "Effective user"),
    field("RUID", Grows(5), Number, "Real user ID"),
    field("RUSER", Grows(8), Text, "Real user"),
    field("SUID", Grows(5), Number, "Saved user ID"),
    field("SUSER", Grows(8), Text, "Saved user"),
    field("GID", Grows(5), Number, "Effective group ID"),
    field("GROUP", Grows(8), Text, "Effective group"),
    field("PGRP", Fixed(7), Number, "Process group ID"),
    field("TTY", Grows(8), Text, "Terminal"),
    field("TPGID", Fixed(7), Number, "Foreground group ID"),
    field("SID", Fixed(7), Number, "Session ID"),
    field("PR", Fixed(3), Number, "Priority"),
    field("NI", Fixed(3), Number, "Nice value"),
    field("nTH", Fixed(3), Number, "Count of threads"),
    field("P", Fixed(2), Number, "Last processor"),
    field("%CPU", Fixed(5), Number, "Processor use now"),
    field("TIME", Fixed(6), Number, "Processor time"),
    field("TIME+", Fixed(9), Number, "The same, to 1/100 s"),
    field("%MEM", Fixed(5), Number, "Share of memory, RES"),
    field("VIRT", Fixed(7), Memory, "Address space"),
    field("SWAP", Fixed(6), Memory, "Swapped out"),
    field("RES", Fixed(6), Memory, "Memory in use"),
    field("CODE", Fixed(6), Memory, "Program code"),
    field("DATA", Fixed(7), Memory, "Data and stack"),
    field("SHR", Fixed(6), Memory, "Part of RES, shared"),
    field("nMaj", Fixed(4), Counter, "Major page faults"),
    field("nMin", Fixed(4), Counter, "Minor page faults"),
    field("nDRT", Fixed(4), Number, "Dirty pages, always 0"),
    field("S", Fixed(1), Text, "State"),
    field("COMMAND", Rest, Text, "Name or command line"),
    field("WCHAN", Grows(10), Text, "Where it sleeps"),
    field("Flags", Fixed(8), Text, "Flags of the kernel"),
    field("CGROUPS", Rest, Text, "Control groups"),
    field("SUPGIDS", Rest, Text, "Other group IDs"),
    field("SUPGRPS", Rest, Text, "Other groups"),
    field("TGID", Fixed(7), Number, "Process of a thread"),
    field("OOMa", Fixed(5), Number, "Added to OOMs"),
    field("OOMs", Fixed(4), Number, "Out-of-memory score"),
    field("ENVIRON", Rest, Text, "Environment"),
    field("vMj", Fixed(3), Counter, "Major faults, new"),
    field("vMn", Fixed(3), Counter, "Minor faults, new"),
    field("USED", Fixed(6), Memory, "RES and SWAP"),
    field("nsIPC", Grows(10), Number, "IPC namespace"),
    field("nsMNT", Grows(10), Number, "Mount namespace"),
    field("nsNET", Grows(10), Number, "Network namespace"),
    field("nsPID", Grows(10), Number, "PID namespace"),
    field("nsUSER", Grows(10), Number, "User namespace"),
    field("nsUTS", Grows(10), Number, "Host name namespace"),
    field("LXC", Grows(8), Text, "LXC container"),
    field("RSan", Fixed(6), Memory, "Part of RES, private"),
    field("RSfd", Fixed(6), Memory, "Part of RES, files"),
    field("RSlk", Fixed(6), Memory, "Part of RES, locked"),
    field("RSsh", Fixed(6), Memory, "Part of RES, shmem"),
    field("CGNAME", Rest, Text, "Name of the cgroup"),
    field("NU", Fixed(2), Number, "Last memory node"),
    field("LOGID", Grows(5), Number, "Login user ID"),
    field("EXE", Rest, Text, "Path of the program"),
    field("RSS", Fixed(6), Memory, "RES, from smaps"),
    field("PSS", Fixed(6), Memory, "RSS, shares divided"),
    field("PSan", Fixed(6), Memory, "Part of PSS, private"),
    field("PSfd", Fixed(6), Memory, "Part of PSS, files"),
    field("PSsh", Fixed(6), Memory, "Part of PSS, shmem"),
    field("USS", Fixed(6), Memory, "RSS of no one else"),
    field("ioR", Fixed(6), Counter, "Bytes read"),
    field("ioRop", Fixed(5), Counter, "Calls to read"),
    field("ioW", Fixed(6), Counter, "Bytes written"),
    field("ioWop", Fixed(5), Counter, "Calls to write"),
    field("AGID", Fixed(5), Number, "Autogroup ID"),
    field("AGNI", Fixed(4), Number, "Autogroup nice value"),
    field("STARTED", Fixed(7), Number, "Start, after boot"),
    field("ELAPSED", Fixed(7), Number, "Time since the start"),
    field("%CUU", Fixed(6), Number, "%CPU since the start"),
    field("%CUC", Fixed(7), Number, "%CUU, with children"),
    field("nsCGROUP", Grows(10), Number, "Cgroup namespace"),
    field("nsTIME", Grows(10), Number, "Time namespace"),
];

/// The number of a field.
pub(super) fn named(raw: &[u8]) -> Option<usize> {
    FIELDS.iter().position(|f| f.name.as_bytes() == raw)
}
/// The field of a name in this program.
pub(super) fn index(name: &str) -> usize {
    named(name.as_bytes()).unwrap_or_default()
}
