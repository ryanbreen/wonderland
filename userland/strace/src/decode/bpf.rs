//! What bpf(2) is given: the members of union bpf_attr of linux/bpf.h that each command takes.
//!
//! The union grows with the kernel, and the caller says how long its own is. A layout therefore has groups of members,
//! each of which is shown if the caller's structure reaches it.
use crate::show::{Record, Show};
use bu_calls::*;

/// The longest structure that is taken, the most of one that is known, and the same for what tells of an object.
const LONGEST: u64 = 4096;
const KNOWN: usize = 160;
const KNOWN_OF_OBJECT: usize = 256;

#[derive(Clone, Copy)]
enum Kind {
    Number,
    LongNumber,
    /// In hexadecimal, 32 and 64 bits.
    Hex,
    LongHex,
    Address,
    Fd,
    /// A string, cut as -s says, and a whole path.
    Text,
    Path,
    /// A name of at most 15 characters.
    Name,
    Interface,
    Choice(Set, &'static str),
    LongChoice(Set, &'static str),
    Flags(Set, &'static str),
    LongFlags(Set, &'static str),
    /// A number that the call may change: 0 => 5.
    Changed,
    /// Anything else, with its name.
    Own(fn(&mut Show<'_>, &Given<'_>, usize)),
}
use Kind::*;

type Member = (&'static str, usize, Kind);

struct Layout {
    /// The name of the member of the union that is a structure of its own, or nothing.
    name: &'static str,
    /// Where each group begins, and its members.
    groups: &'static [(usize, &'static [Member])],
    /// How long all of them are.
    length: usize,
}

/// One structure, before the call and after it, and the one of the two that is shown.
struct Given<'b> {
    shown: Record<'b>,
    before: Record<'b>,
    after: Record<'b>,
    /// What the pointer to the information about an object pointed to before the call.
    object: &'b [u8],
}

const ATTACH: Kind = Choice(BPF_ATTACH, "BPF_???");
const FILE_FLAGS: Kind = Flags(BPF_F_FILE, "BPF_F_???");
const ELEMENT: Kind = LongFlags(BPF_F_ELEMENT, "BPF_???");

const CREATE_MAP: Layout = Layout {
    name: "",
    groups: &[
        (
            0,
            &[
                ("map_type", 0, Choice(BPF_MAP_TYPE, "BPF_MAP_TYPE_???")),
                ("key_size", 4, Number),
                ("value_size", 8, Number),
                ("max_entries", 12, Number),
            ],
        ),
        (16, &[("map_flags", 16, Flags(BPF_F_MAP, "BPF_F_???"))]),
        (20, &[("inner_map_fd", 20, Fd)]),
        (24, &[("numa_node", 24, Own(node))]),
        (28, &[("map_name", 28, Name)]),
        (44, &[("map_ifindex", 44, Interface)]),
        (
            48,
            &[
                ("btf_fd", 48, Fd),
                ("btf_key_type_id", 52, Number),
                ("btf_value_type_id", 56, Number),
            ],
        ),
        (60, &[("btf_vmlinux_value_type_id", 60, Number)]),
        (64, &[("map_extra", 64, LongNumber)]),
    ],
    length: 72,
};
const LOOK_UP: Layout = Layout {
    name: "",
    groups: &[
        (
            0,
            &[
                ("map_fd", 0, Fd),
                ("key", 8, Address),
                ("value", 16, Address),
            ],
        ),
        (24, &[("flags", 24, ELEMENT)]),
    ],
    length: 32,
};
const UPDATE: Layout = Layout {
    name: "",
    groups: &[(
        0,
        &[
            ("map_fd", 0, Fd),
            ("key", 8, Address),
            ("value", 16, Address),
            ("flags", 24, LongChoice(BPF_UPDATE, "BPF_???")),
        ],
    )],
    length: 32,
};
const DELETE: Layout = Layout {
    name: "",
    groups: &[(0, &[("map_fd", 0, Fd), ("key", 8, Address)])],
    length: 16,
};
const NEXT_KEY: Layout = Layout {
    name: "",
    groups: &[(
        0,
        &[
            ("map_fd", 0, Fd),
            ("key", 8, Address),
            ("next_key", 16, Address),
        ],
    )],
    length: 24,
};
const LOAD: Layout = Layout {
    name: "",
    groups: &[
        (
            0,
            &[
                ("prog_type", 0, Choice(BPF_PROG_TYPE, "BPF_PROG_TYPE_???")),
                ("insn_cnt", 4, Number),
                ("insns", 8, Own(program)),
                ("license", 16, Text),
            ],
        ),
        (
            24,
            &[
                ("log_level", 24, Number),
                ("log_size", 28, Number),
                ("log_buf", 32, Text),
            ],
        ),
        (40, &[("kern_version", 40, Own(version))]),
        (44, &[("prog_flags", 44, Flags(BPF_F_PROG, "BPF_F_???"))]),
        (48, &[("prog_name", 48, Name)]),
        (64, &[("prog_ifindex", 64, Interface)]),
        (68, &[("expected_attach_type", 68, ATTACH)]),
        (
            72,
            &[
                ("prog_btf_fd", 72, Fd),
                ("func_info_rec_size", 76, Number),
                ("func_info", 80, Address),
                ("func_info_cnt", 88, Number),
                ("line_info_rec_size", 92, Number),
                ("line_info", 96, Address),
                ("line_info_cnt", 104, Number),
            ],
        ),
        (108, &[("attach_btf_id", 108, Number)]),
        (112, &[("attach_prog_fd", 112, Fd)]),
        (120, &[("fd_array", 120, Address)]),
    ],
    length: 128,
};
const FILE: Layout = Layout {
    name: "",
    groups: &[
        (0, &[("pathname", 0, Path), ("bpf_fd", 8, Fd)]),
        (12, &[("file_flags", 12, FILE_FLAGS)]),
        (16, &[("path_fd", 16, Own(directory))]),
    ],
    length: 20,
};
const ATTACH_PROGRAM: Layout = Layout {
    name: "",
    groups: &[
        (
            0,
            &[
                ("target_fd", 0, Fd),
                ("attach_bpf_fd", 4, Fd),
                ("attach_type", 8, ATTACH),
                ("attach_flags", 12, Flags(BPF_F_ATTACH, "BPF_F_???")),
            ],
        ),
        (16, &[("replace_bpf_fd", 16, Fd)]),
    ],
    length: 20,
};
const DETACH_PROGRAM: Layout = Layout {
    name: "",
    groups: &[(0, &[("target_fd", 0, Fd), ("attach_type", 8, ATTACH)])],
    length: 12,
};
const TEST_RUN: Layout = Layout {
    name: "test",
    groups: &[
        (
            0,
            &[
                ("prog_fd", 0, Fd),
                ("retval", 4, Changed),
                ("data_size_in", 8, Number),
                ("data_size_out", 12, Changed),
                ("data_in", 16, Address),
                ("data_out", 24, Address),
                ("repeat", 32, Number),
                ("duration", 36, Changed),
            ],
        ),
        (
            40,
            &[
                ("ctx_size_in", 40, Number),
                ("ctx_size_out", 44, Changed),
                ("ctx_in", 48, Address),
                ("ctx_out", 56, Address),
            ],
        ),
        (
            64,
            &[
                ("flags", 64, Flags(BPF_F_TEST_RUN, "BPF_F_???")),
                ("cpu", 68, Number),
            ],
        ),
        (72, &[("batch_size", 72, Number)]),
    ],
    length: 76,
};
const NEXT_ID: Layout = Layout {
    name: "",
    groups: &[
        (0, &[("start_id", 0, Number), ("next_id", 4, Changed)]),
        (8, &[("open_flags", 8, FILE_FLAGS)]),
    ],
    length: 12,
};
const PROGRAM_BY_ID: Layout = Layout {
    name: "",
    groups: &[
        (0, &[("prog_id", 0, Number), ("next_id", 4, Number)]),
        (8, &[("open_flags", 8, FILE_FLAGS)]),
    ],
    length: 12,
};
const MAP_BY_ID: Layout = Layout {
    name: "",
    groups: &[
        (0, &[("map_id", 0, Number), ("next_id", 4, Number)]),
        (8, &[("open_flags", 8, FILE_FLAGS)]),
    ],
    length: 12,
};
const TYPES_BY_ID: Layout = Layout {
    name: "",
    groups: &[(0, &[("btf_id", 0, Number)])],
    length: 4,
};
const LINK_BY_ID: Layout = Layout {
    name: "",
    groups: &[(0, &[("link_id", 0, Number)])],
    length: 4,
};
const FREEZE: Layout = Layout {
    name: "",
    groups: &[(0, &[("map_fd", 0, Fd)])],
    length: 4,
};
const INFORMATION: Layout = Layout {
    name: "info",
    groups: &[(
        0,
        &[
            ("bpf_fd", 0, Fd),
            ("info_len", 4, Changed),
            ("info", 8, Own(object)),
        ],
    )],
    length: 16,
};
const QUERY: Layout = Layout {
    name: "query",
    groups: &[(
        0,
        &[
            ("target_fd", 0, Fd),
            ("attach_type", 4, ATTACH),
            ("query_flags", 8, Flags(BPF_F_QUERY, "BPF_F_QUERY_???")),
            ("attach_flags", 12, Flags(BPF_F_ATTACH, "BPF_F_???")),
            ("prog_ids", 16, Own(program_ids)),
            ("prog_cnt", 24, Changed),
        ],
    )],
    length: 28,
};
const TRACEPOINT: Layout = Layout {
    name: "raw_tracepoint",
    groups: &[
        (0, &[("name", 0, Text), ("prog_fd", 8, Fd)]),
        (23, &[("cookie", 16, LongHex)]),
    ],
    length: 24,
};
const LOAD_TYPES: Layout = Layout {
    name: "",
    groups: &[(
        0,
        &[
            ("btf", 0, Own(types)),
            ("btf_log_buf", 8, Address),
            ("btf_size", 16, Number),
            ("btf_log_size", 20, Number),
            ("btf_log_level", 24, Number),
        ],
    )],
    length: 28,
};
const TASK_QUERY: Layout = Layout {
    name: "task_fd_query",
    groups: &[(
        0,
        &[
            ("pid", 0, Own(process)),
            ("fd", 4, Fd),
            ("flags", 8, Number),
            ("buf_len", 12, Changed),
            ("buf", 16, Text),
            ("prog_id", 24, Changed),
            ("fd_type", 28, Choice(BPF_FD_TYPE, "BPF_FD_TYPE_???")),
            ("probe_offset", 32, LongHex),
            ("probe_addr", 40, LongHex),
        ],
    )],
    length: 48,
};
const LOOK_UP_BATCH: Layout = Layout {
    name: "batch",
    groups: &[(
        0,
        &[
            ("in_batch", 0, Address),
            ("out_batch", 8, Address),
            ("keys", 16, Address),
            ("values", 24, Address),
            ("count", 32, Number),
            ("map_fd", 36, Fd),
            ("elem_flags", 40, ELEMENT),
            ("flags", 48, LongHex),
        ],
    )],
    length: 56,
};
const UPDATE_BATCH: Layout = Layout {
    name: "batch",
    groups: &[(
        0,
        &[
            ("keys", 16, Address),
            ("values", 24, Address),
            ("count", 32, Number),
            ("map_fd", 36, Fd),
            ("elem_flags", 40, ELEMENT),
            ("flags", 48, LongHex),
        ],
    )],
    length: 56,
};
const DELETE_BATCH: Layout = Layout {
    name: "batch",
    groups: &[(
        0,
        &[
            ("keys", 16, Address),
            ("count", 32, Number),
            ("map_fd", 36, Fd),
            ("elem_flags", 40, ELEMENT),
            ("flags", 48, LongHex),
        ],
    )],
    length: 56,
};
/// A link has members of its own for some of the places that it can be attached to.
const LINK_HEAD: (usize, &[Member]) = (
    0,
    &[
        ("prog_fd", 0, Fd),
        ("target_fd", 4, Fd),
        ("attach_type", 8, ATTACH),
        ("flags", 12, Hex),
    ],
);
const LINK: Layout = Layout {
    name: "link_create",
    groups: &[LINK_HEAD],
    length: 16,
};
const LINK_TO_TYPE: Layout = Layout {
    name: "link_create",
    groups: &[LINK_HEAD, (16, &[("target_btf_id", 16, Number)])],
    length: 20,
};
const LINK_TO_ITERATOR: Layout = Layout {
    name: "link_create",
    groups: &[
        LINK_HEAD,
        (
            16,
            &[("iter_info", 16, Address), ("iter_info_len", 24, Number)],
        ),
    ],
    length: 28,
};
const LINK_TO_EVENT: Layout = Layout {
    name: "link_create",
    groups: &[LINK_HEAD, (16, &[("perf_event", 16, Own(event_cookie))])],
    length: 24,
};
const LINK_TO_PROBES: Layout = Layout {
    name: "link_create",
    groups: &[LINK_HEAD, (16, &[("kprobe_multi", 16, Own(probes))])],
    length: 48,
};
const UPDATE_LINK: Layout = Layout {
    name: "link_update",
    groups: &[(
        0,
        &[
            ("link_fd", 0, Fd),
            ("new_prog_fd", 4, Fd),
            ("flags", 8, Flags(BPF_F_ATTACH, "BPF_F_???")),
            ("old_prog_fd", 12, Own(replaced)),
        ],
    )],
    length: 16,
};
const STATISTICS: Layout = Layout {
    name: "enable_stats",
    groups: &[(0, &[("type", 0, Choice(BPF_STATS, "BPF_STATS_???"))])],
    length: 4,
};
const ITERATOR: Layout = Layout {
    name: "iter_create",
    groups: &[(0, &[("link_fd", 0, Fd), ("flags", 4, Hex)])],
    length: 8,
};
const DETACH_LINK: Layout = Layout {
    name: "link_detach",
    groups: &[(0, &[("link_fd", 0, Fd)])],
    length: 4,
};
const BIND: Layout = Layout {
    name: "prog_bind_map",
    groups: &[(
        0,
        &[("prog_fd", 0, Fd), ("map_fd", 4, Fd), ("flags", 8, Hex)],
    )],
    length: 12,
};
const TOKEN: Layout = Layout {
    name: "token_create",
    groups: &[(0, &[("flags", 0, Hex), ("bpffs_fd", 4, Fd)])],
    length: 8,
};

/// struct bpf_map_info and struct bpf_prog_info.
const MAP: Layout = Layout {
    name: "",
    groups: &[
        (
            0,
            &[
                ("type", 0, Choice(BPF_MAP_TYPE, "BPF_MAP_TYPE_???")),
                ("id", 4, Number),
                ("key_size", 8, Number),
                ("value_size", 12, Number),
                ("max_entries", 16, Number),
                ("map_flags", 20, Flags(BPF_F_MAP, "BPF_F_???")),
            ],
        ),
        (24, &[("name", 24, Name)]),
        (
            40,
            &[
                ("ifindex", 40, Interface),
                ("btf_vmlinux_value_type_id", 44, Number),
                ("netns_dev", 48, Own(device)),
                ("netns_ino", 56, LongNumber),
            ],
        ),
        (
            64,
            &[
                ("btf_id", 64, Number),
                ("btf_key_type_id", 68, Number),
                ("btf_value_type_id", 72, Number),
            ],
        ),
    ],
    length: 88,
};
const PROGRAM: Layout = Layout {
    name: "",
    groups: &[
        (
            0,
            &[
                ("type", 0, Choice(BPF_PROG_TYPE, "BPF_PROG_TYPE_???")),
                ("id", 4, Number),
                ("tag", 8, Own(tag)),
                ("jited_prog_len", 16, Changed),
                ("jited_prog_insns", 24, Own(machine_code)),
                ("xlated_prog_len", 20, Changed),
                ("xlated_prog_insns", 32, Own(checked_program)),
            ],
        ),
        (
            40,
            &[
                ("load_time", 40, Own(load_time)),
                ("created_by_uid", 48, Number),
                ("nr_map_ids", 52, Changed),
                ("map_ids", 56, Own(map_ids)),
                ("name", 64, Name),
            ],
        ),
        (
            80,
            &[
                ("ifindex", 80, Interface),
                ("gpl_compatible", 84, Own(is_compatible)),
                ("netns_dev", 88, Own(device)),
                ("netns_ino", 96, LongNumber),
            ],
        ),
        (
            104,
            &[
                ("nr_jited_ksyms", 104, Changed),
                ("nr_jited_func_lens", 108, Changed),
                ("jited_ksyms", 112, Address),
                ("jited_func_lens", 120, Address),
            ],
        ),
        (
            128,
            &[
                ("btf_id", 128, Number),
                ("func_info_rec_size", 132, Changed),
                ("func_info", 136, Address),
                ("nr_func_info", 144, Changed),
                ("nr_line_info", 148, Changed),
                ("line_info", 152, Address),
                ("jited_line_info", 160, Address),
                ("nr_jited_line_info", 168, Changed),
                ("line_info_rec_size", 172, Changed),
                ("jited_line_info_rec_size", 176, Changed),
                ("nr_prog_tags", 180, Changed),
                ("prog_tags", 184, Address),
            ],
        ),
        (
            192,
            &[
                ("run_time_ns", 192, LongNumber),
                ("run_cnt", 200, LongNumber),
            ],
        ),
        (208, &[("recursion_misses", 208, LongNumber)]),
        (216, &[("verified_insns", 216, Number)]),
    ],
    length: 220,
};

/// What a command takes, and whether the end of the call has something to add.
fn layout(command: u32, given: Record<'_>) -> Option<(&'static Layout, bool)> {
    let layout = match command {
        0 => &CREATE_MAP,
        1 | 21 => &LOOK_UP,
        2 => &UPDATE,
        3 => &DELETE,
        4 => &NEXT_KEY,
        5 => &LOAD,
        6 | 7 => &FILE,
        8 => &ATTACH_PROGRAM,
        9 => &DETACH_PROGRAM,
        10 => return Some((&TEST_RUN, true)),
        11 | 12 | 23 | 31 => return Some((&NEXT_ID, true)),
        13 => &PROGRAM_BY_ID,
        14 => &MAP_BY_ID,
        15 => return Some((&INFORMATION, true)),
        16 => return Some((&QUERY, true)),
        17 => &TRACEPOINT,
        18 => &LOAD_TYPES,
        19 => &TYPES_BY_ID,
        20 => return Some((&TASK_QUERY, true)),
        22 => &FREEZE,
        24 | 25 => return Some((&LOOK_UP_BATCH, true)),
        26 => return Some((&UPDATE_BATCH, true)),
        27 => return Some((&DELETE_BATCH, true)),
        28 => link(given.u32(8), given.u32(16)),
        29 => &UPDATE_LINK,
        30 => &LINK_BY_ID,
        32 => &STATISTICS,
        33 => &ITERATOR,
        34 => &DETACH_LINK,
        35 => &BIND,
        36 => &TOKEN,
        _ => return None,
    };
    Some((layout, false))
}
fn link(place: u32, type_id: u32) -> &'static Layout {
    if place == 0 && type_id != 0 {
        return &LINK_TO_TYPE;
    }
    match BPF_ATTACH
        .iter()
        .find(|known| known.1 == u64::from(place))
        .map(|known| known.0)
    {
        Some("BPF_TRACE_ITER") => &LINK_TO_ITERATOR,
        Some("BPF_PERF_EVENT") => &LINK_TO_EVENT,
        Some("BPF_TRACE_KPROBE_MULTI") => &LINK_TO_PROBES,
        _ => &LINK,
    }
}

/// The structure and its size, which are the last two arguments of bpf(2).
pub fn attributes(show: &mut Show<'_>) -> bool {
    let [command, address, size, ..] = show.arguments;
    let (command, size) = (command as u32, size & 0xffff_ffff);
    let begins = show.outcome.is_none();
    if begins {
        show.put(", ");
    } else {
        // Those that return a new map, program, or link, or one that is found by its number.
        show.is_descriptor = matches!(
            command,
            0 | 5 | 7 | 13 | 14 | 17..=19 | 28 | 30 | 32 | 33 | 36
        );
        // All has been shown unless something was kept for the end.
        if show.kept.is_empty() {
            return true;
        }
    }
    let mut now = [0; KNOWN];
    let part = (size as usize).min(KNOWN);
    let is_there = address != 0
        && size != 0
        && size <= LONGEST
        && show.follow
        && show.read(address, &mut now[..part]) == part;
    match layout(command, Record(&now)).filter(|_| is_there) {
        Some((_, true)) if begins => {
            show.kept = now.to_vec();
            if command == 15 {
                let object = information_before(show, Record(&now));
                show.kept.extend(object);
            }
            return false;
        }
        Some((layout, _)) => {
            let kept = std::mem::take(&mut show.kept);
            let (before, object) = kept.split_at_checked(KNOWN).unwrap_or((&now, &[]));
            let given = Given {
                shown: Record(before),
                before: Record(before),
                after: Record(&now),
                object,
            };
            show.put("{");
            if !layout.name.is_empty() {
                show.field(layout.name);
                show.put("{");
            }
            members(show, layout, &given, size as usize);
            if !layout.name.is_empty() {
                show.put("}");
            }
            more(show, address, layout.length, size);
            show.put("}");
            let count = |record: Record<'_>| record.u32(32);
            if matches!(command, 24..=27) && count(given.before) != count(given.after) {
                show.put(" => {batch={count=");
                show.number(count(given.after).into());
                show.put("}}");
            }
        }
        None => show.pointer(address),
    }
    show.put(", ");
    show.number(size);
    !begins
}

/// What the caller gave beyond the members that are known, unless it is all zero.
fn more(show: &mut Show<'_>, address: u64, from: usize, size: u64) {
    let from = from as u64;
    if from >= size {
        return;
    }
    let mut bytes = vec![0; (size - from) as usize];
    let count = show.read(address.wrapping_add(from), &mut bytes);
    if bytes[..count].iter().all(|&byte| byte == 0) {
        return;
    }
    if show.short {
        return show.rest();
    }
    show.field("extra_data");
    show.all_in_hex(&bytes);
    show.write(format_args!(" /* bytes {from}..{} */", size - 1));
}

fn members(show: &mut Show<'_>, layout: &Layout, given: &Given<'_>, size: usize) {
    for (begin, members) in layout.groups {
        if size <= *begin {
            break;
        }
        for &(name, at, kind) in *members {
            if name == "numa_node" && given.shown.u32(16) & 4 == 0
                || name == "old_prog_fd" && given.shown.u32(8) & 4 == 0
            {
                continue;
            }
            show.field(name);
            member(show, given, at, kind);
        }
    }
}
fn member(show: &mut Show<'_>, given: &Given<'_>, at: usize, kind: Kind) {
    let (word, long) = (given.shown.u32(at).into(), given.shown.u64(at));
    match kind {
        Number => show.number(word),
        LongNumber => show.number(long),
        Hex => show.hex(word),
        LongHex => show.hex(long),
        Address => show.pointer(long),
        Fd => show.fd(word as i32),
        Text => show.string(long),
        Path => show.path(long),
        Name => {
            let bytes = given.shown.bytes(at, 16);
            let end = bytes.iter().position(|&byte| byte == 0);
            show.quoted(&bytes[..end.unwrap_or(15).min(bytes.len())]);
            if end.is_none() && bytes.len() == 16 {
                show.put("...");
            }
        }
        Interface => super::sockets::interface(show, word as u32),
        Choice(set, unknown) => show.choice(set, word, unknown),
        LongChoice(set, unknown) => show.choice(set, long, unknown),
        Flags(set, unknown) => show.flags(set, word, unknown),
        LongFlags(set, unknown) => show.flags(set, long, unknown),
        Changed => {
            let (before, after) = (given.before.u32(at), given.after.u32(at));
            show.number(before.into());
            if before != after {
                show.put(" => ");
                show.number(after.into());
            }
        }
        Own(write) => write(show, given, at),
    }
}

// Members of their own.

fn node(show: &mut Show<'_>, given: &Given<'_>, at: usize) {
    show.number(given.shown.u32(at).into());
}
fn replaced(show: &mut Show<'_>, given: &Given<'_>, at: usize) {
    show.fd(given.shown.i32(at));
}
fn directory(show: &mut Show<'_>, given: &Given<'_>, at: usize) {
    show.directory(given.shown.i32(at));
}
fn process(show: &mut Show<'_>, given: &Given<'_>, at: usize) {
    show.pid(given.shown.i32(at));
}
fn version(show: &mut Show<'_>, given: &Given<'_>, at: usize) {
    let value = given.shown.u32(at);
    show.kinds(value.into(), |show, _| {
        show.write(format_args!(
            "KERNEL_VERSION({}, {}, {})",
            value >> 16,
            value >> 8 & 255,
            value & 255
        ));
    });
}
fn program(show: &mut Show<'_>, given: &Given<'_>, at: usize) {
    if show.short {
        return show.pointer(given.shown.u64(at));
    }
    // The most that a program without privileges can have, and more than anybody reads.
    const MOST: u64 = 4096;
    let count = given.shown.u32(4).into();
    show.array::<8>(given.shown.u64(at), MOST.min(count), |show, step, _| {
        instruction(show, step)
    });
    if count > MOST && show.text.ends_with(b"}]") {
        show.text.pop();
        show.put(", ...]");
    }
}
fn types(show: &mut Show<'_>, given: &Given<'_>, at: usize) {
    show.data(given.shown.u64(at), given.shown.u32(16).into());
}
fn program_ids(show: &mut Show<'_>, given: &Given<'_>, at: usize) {
    let count = given.before.u32(24).min(given.after.u32(24));
    identities(show, given.shown.u64(at), count);
}
fn map_ids(show: &mut Show<'_>, given: &Given<'_>, at: usize) {
    let count = given.before.u32(52).min(given.after.u32(52));
    identities(show, given.shown.u64(at), count);
}
fn identities(show: &mut Show<'_>, address: u64, count: u32) {
    if show.failed() && count != 0 {
        return show.pointer(address);
    }
    show.array::<4>(address, count.into(), |show, id, _| {
        show.number(id.u32(0).into())
    });
}
fn event_cookie(show: &mut Show<'_>, given: &Given<'_>, at: usize) {
    show.put("{bpf_cookie=");
    show.hex(given.shown.u64(at));
    show.put("}");
}
fn probes(show: &mut Show<'_>, given: &Given<'_>, at: usize) {
    show.put("{flags=");
    show.flags(
        BPF_F_KPROBE_MULTI,
        given.shown.u32(at).into(),
        "BPF_F_KPROBE_MULTI_???",
    );
    show.field("cnt");
    show.number(given.shown.u32(at + 4).into());
    for (index, name) in ["syms", "addrs", "cookies"].iter().enumerate() {
        show.field(name);
        show.pointer(given.shown.u64(at + 8 + index * 8));
    }
    show.put("}");
}

// What the kernel tells of a map or of a program.

/// The layout that the kind of the descriptor gives the information.
fn kind_of(show: &Show<'_>, fd: i32) -> Option<&'static Layout> {
    let link = std::fs::read_link(format!("/proc/{}/fd/{fd}", show.thread)).ok()?;
    match link.to_str()? {
        "anon_inode:bpf-map" => Some(&MAP),
        "anon_inode:bpf-prog" => Some(&PROGRAM),
        _ => None,
    }
}
fn information_before(show: &mut Show<'_>, given: Record<'_>) -> Vec<u8> {
    let mut object = vec![0; KNOWN_OF_OBJECT.min(given.u32(4) as usize)];
    if show.short || show.read(given.u64(8), &mut object) < object.len() {
        object.clear();
    }
    object
}
fn object(show: &mut Show<'_>, given: &Given<'_>, at: usize) {
    let (address, length) = (given.shown.u64(at), given.after.u32(4));
    let mut now = [0; KNOWN_OF_OBJECT];
    let part = (length as usize).min(KNOWN_OF_OBJECT);
    if show.short || address == 0 || length == 0 || u64::from(length) > LONGEST {
        return show.pointer(address);
    }
    let Some(layout) = kind_of(show, given.shown.i32(0)) else {
        return show.pointer(address);
    };
    if show.read(address, &mut now[..part]) < part {
        return show.pointer(address);
    }
    let of = Given {
        shown: Record(&now),
        before: Record(given.object),
        after: Record(&now),
        object: &[],
    };
    show.put("{");
    members(show, layout, &of, length as usize);
    more(show, address, layout.length, length.into());
    show.put("}");
}
fn tag(show: &mut Show<'_>, given: &Given<'_>, at: usize) {
    show.all_in_hex(&given.shown.bytes(at, 8));
}
fn device(show: &mut Show<'_>, given: &Given<'_>, at: usize) {
    show.device(given.shown.u64(at));
}
fn is_compatible(show: &mut Show<'_>, given: &Given<'_>, at: usize) {
    show.number((given.shown.u32(at) & 1).into());
}
/// How much of what a pointer of the caller has room for was filled.
fn filled(given: &Given<'_>, at: usize) -> u64 {
    given.before.u32(at).min(given.after.u32(at)).into()
}
fn machine_code(show: &mut Show<'_>, given: &Given<'_>, at: usize) {
    if show.failed() {
        return show.pointer(given.shown.u64(at));
    }
    show.data_in_hex(given.shown.u64(at), filled(given, 16));
}
fn checked_program(show: &mut Show<'_>, given: &Given<'_>, at: usize) {
    if show.failed() {
        return show.pointer(given.shown.u64(at));
    }
    show.array::<8>(
        given.shown.u64(at),
        filled(given, 20) / 8,
        |show, step, _| instruction(show, step),
    );
}
/// The time since the machine started, in nanoseconds, and the date that it was.
fn load_time(show: &mut Show<'_>, given: &Given<'_>, at: usize) {
    let time = given.shown.u64(at);
    show.number(time);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    if let (Ok(now), Ok(up)) = (now, bu_sys::klog::boot_time()) {
        let up = i128::from(up.tv_sec) * 1_000_000_000 + i128::from(up.tv_nsec);
        let then = now.as_nanos() as i128 - up + i128::from(time);
        if show.names != crate::options::Names::Raw {
            show.when((then / 1_000_000_000) as i64, 0);
        }
    }
}

// Programs.

const CLASS: Set = &[
    ("BPF_LD", 0),
    ("BPF_LDX", 1),
    ("BPF_ST", 2),
    ("BPF_STX", 3),
    ("BPF_ALU", 4),
    ("BPF_JMP", 5),
    ("BPF_JMP32", 6),
    ("BPF_ALU64", 7),
];
const SIZE: Set = &[
    ("BPF_W", 0),
    ("BPF_H", 8),
    ("BPF_B", 0x10),
    ("BPF_DW", 0x18),
];
const MODE: Set = &[
    ("BPF_IMM", 0),
    ("BPF_ABS", 0x20),
    ("BPF_IND", 0x40),
    ("BPF_MEM", 0x60),
    ("BPF_MEMSX", 0x80),
    ("BPF_XADD", 0xc0),
];
const SOURCE: Set = &[("BPF_K", 0), ("BPF_X", 8)];
const ARITHMETIC: Set = &[
    ("BPF_ADD", 0),
    ("BPF_SUB", 0x10),
    ("BPF_MUL", 0x20),
    ("BPF_DIV", 0x30),
    ("BPF_OR", 0x40),
    ("BPF_AND", 0x50),
    ("BPF_LSH", 0x60),
    ("BPF_RSH", 0x70),
    ("BPF_NEG", 0x80),
    ("BPF_MOD", 0x90),
    ("BPF_XOR", 0xa0),
    ("BPF_MOV", 0xb0),
    ("BPF_ARSH", 0xc0),
    ("BPF_END", 0xd0),
];
const JUMP: Set = &[
    ("BPF_JA", 0),
    ("BPF_JEQ", 0x10),
    ("BPF_JGT", 0x20),
    ("BPF_JGE", 0x30),
    ("BPF_JSET", 0x40),
    ("BPF_JNE", 0x50),
    ("BPF_JSGT", 0x60),
    ("BPF_JSGE", 0x70),
    ("BPF_CALL", 0x80),
    ("BPF_EXIT", 0x90),
    ("BPF_JLT", 0xa0),
    ("BPF_JLE", 0xb0),
    ("BPF_JSLT", 0xc0),
    ("BPF_JSLE", 0xd0),
    ("BPF_JCOND", 0xe0),
];
const REGISTER: Set = &[
    ("BPF_REG_0", 0),
    ("BPF_REG_1", 1),
    ("BPF_REG_2", 2),
    ("BPF_REG_3", 3),
    ("BPF_REG_4", 4),
    ("BPF_REG_5", 5),
    ("BPF_REG_6", 6),
    ("BPF_REG_7", 7),
    ("BPF_REG_8", 8),
    ("BPF_REG_9", 9),
    ("BPF_REG_10", 10),
];

/// One instruction of the virtual machine, as the kernel's documentation has it (bpf/standardization/instruction-set).
fn instruction(show: &mut Show<'_>, step: Record<'_>) {
    let code = u64::from(step.u8(0));
    show.put("{");
    show.field("code");
    show.choice(CLASS, code & 7, "");
    let mut part = |set: Set, value: u64| {
        show.put("|");
        show.choice(set, value, "BPF_???");
    };
    match code & 7 {
        0..=3 => {
            part(SIZE, code & 0x18);
            part(MODE, code & 0xe0);
        }
        4 | 7 => {
            part(SOURCE, code & 8);
            part(ARITHMETIC, code & 0xf0);
        }
        5 => {
            part(SOURCE, code & 8);
            part(JUMP, code & 0xf0);
        }
        _ if code & 0xf8 != 0 => part(&[], code & 0xf8),
        _ => {}
    }
    let registers = u64::from(step.u8(1));
    let (target, source) = if cfg!(target_endian = "little") {
        (registers & 15, registers >> 4)
    } else {
        (registers >> 4, registers & 15)
    };
    for (name, register) in [("dst_reg", target), ("src_reg", source)] {
        show.field(name);
        show.choice(REGISTER, register, "BPF_REG_???");
    }
    show.field("off");
    show.signed(step.i16(2).into());
    show.field("imm");
    show.hex(step.u32(4).into());
    show.put("}");
}
