//! What perf_event_open(2) counts: struct perf_event_attr.
use crate::show::{Record, Show};
use bu_calls::*;

/// The size that every kernel with this call takes, and the one that is known here.
const FIRST: usize = 64;
const KNOWN: usize = 136;

/// The members of one bit, from the lowest. precise_ip has two bits, 15 and 16.
const BITS: [&str; 38] = [
    "disabled",
    "inherit",
    "pinned",
    "exclusive",
    "exclude_user",
    "exclude_kernel",
    "exclude_hv",
    "exclude_idle",
    "mmap",
    "comm",
    "freq",
    "inherit_stat",
    "enable_on_exec",
    "task",
    "watermark",
    "precise_ip",
    "",
    "mmap_data",
    "sample_id_all",
    "exclude_host",
    "exclude_guest",
    "exclude_callchain_kernel",
    "exclude_callchain_user",
    "mmap2",
    "comm_exec",
    "use_clockid",
    "context_switch",
    "write_backward",
    "namespaces",
    "ksymbol",
    "bpf_event",
    "aux_output",
    "cgroup",
    "text_poke",
    "build_id",
    "inherit_thread",
    "remove_on_exec",
    "sigtrap",
];
const FREQ: u64 = 1 << 10;
const WATERMARK: u64 = 1 << 14;
const USE_CLOCKID: u64 = 1 << 25;

const HARDWARE: u32 = 0;
const SOFTWARE: u32 = 1;
const TRACEPOINT: u32 = 2;
const CACHE: u32 = 3;
const BREAKPOINT: u32 = 5;

fn attributes(show: &mut Show<'_>, address: u64) {
    let size = show
        .get_u32(address.wrapping_add(4))
        .filter(|_| address != 0);
    // What the caller gave, which the kernel may have changed.
    let given = if show.given == 0 {
        size
    } else {
        Some(show.given as u32)
    };
    let length = given.map_or(0, |given| if given == 0 { FIRST } else { given as usize });
    let mut bytes = [0; KNOWN];
    let known = &mut bytes[..length.min(KNOWN)];
    if !show.follow || length < FIRST || show.read(address, known) < known.len() {
        return show.pointer(address);
    }
    show.put("{");
    members(
        show,
        Record(&bytes),
        given.unwrap_or(0),
        size.unwrap_or(0),
        length,
    );
    show.put("}");
}
/// All arguments, when the call has ended: the kernel writes the size that it knows where it doesn't take one.
pub fn open(show: &mut Show<'_>) -> bool {
    let address = show.arguments[0];
    if show.outcome.is_none() {
        show.given = show
            .get_u32(address.wrapping_add(4))
            .filter(|_| address != 0)
            .unwrap_or(0)
            .into();
        return false;
    }
    let [_, process, processor, group, flags, _] = show.arguments;
    attributes(show, address);
    show.next();
    show.signed(i64::from(process as i32));
    show.next();
    show.signed(i64::from(processor as i32));
    show.next();
    show.fd(group as i32);
    show.next();
    show.flags(PERF_FLAG, flags, "PERF_FLAG_???");
    true
}

fn members(show: &mut Show<'_>, attr: Record<'_>, given: u32, now: u32, length: usize) {
    let kind = attr.u32(0);
    let number = |show: &mut Show<'_>, name: &str, value: u64| {
        show.field(name);
        show.number(value);
    };
    let hex = |show: &mut Show<'_>, name: &str, value: u64| {
        show.field(name);
        show.hex(value);
    };
    show.field("type");
    show.choice(PERF_TYPE, u64::from(kind), "PERF_TYPE_???");
    show.field("size");
    show.choice(PERF_ATTR_SIZE, u64::from(given), "PERF_ATTR_SIZE_???");
    if now != given {
        show.put(" => ");
        show.choice(PERF_ATTR_SIZE, u64::from(now), "PERF_ATTR_SIZE_???");
    }
    show.field("config");
    event(show, kind, attr.u64(8));
    let bits = attr.u64(40);
    number(
        show,
        if bits & FREQ != 0 {
            "sample_freq"
        } else {
            "sample_period"
        },
        attr.u64(16),
    );
    let samples = attr.u64(24);
    show.field("sample_type");
    show.flags(PERF_SAMPLE, samples, "PERF_SAMPLE_???");
    show.field("read_format");
    show.flags(PERF_FORMAT, attr.u64(32), "PERF_FORMAT_???");
    for (bit, name) in BITS.iter().enumerate() {
        let value = bits >> bit & 1;
        match bit {
            15 => precision(show, bits >> 15 & 3),
            16 => {}
            _ if value != 0 || !show.short => number(show, name, value),
            _ => {}
        }
    }
    let rest = bits >> BITS.len();
    if rest != 0 {
        hex(show, "__reserved_1", rest);
        show.put(" /* Bits 63..38 */");
    }
    if show.short {
        return show.rest();
    }
    number(
        show,
        if bits & WATERMARK != 0 {
            "wakeup_watermark"
        } else {
            "wakeup_events"
        },
        u64::from(attr.u32(48)),
    );
    if kind == BREAKPOINT {
        show.field("bp_type");
        show.choice(
            HW_BREAKPOINT,
            u64::from(attr.u32(52)),
            if attr.u32(52) < 8 {
                "HW_BREAKPOINT_INVALID"
            } else {
                "HW_BREAKPOINT_???"
            },
        );
        hex(show, "bp_addr", attr.u64(56));
    } else {
        hex(show, "config1", attr.u64(56));
    }
    if length > 64 {
        match kind {
            BREAKPOINT => number(show, "bp_len", attr.u64(64)),
            _ => hex(show, "config2", attr.u64(64)),
        }
    }
    if length > 72 && samples & 1 << 11 != 0 {
        show.field("branch_sample_type");
        show.flags(PERF_SAMPLE_BRANCH, attr.u64(72), "PERF_SAMPLE_BRANCH_???");
    }
    if length > 80 {
        hex(show, "sample_regs_user", attr.u64(80));
    }
    if length > 88 && samples & 1 << 13 != 0 {
        hex(show, "sample_stack_user", u64::from(attr.u32(88)));
    }
    if length > 92 && bits & USE_CLOCKID != 0 {
        show.field("clockid");
        show.choice32(CLOCK, u64::from(attr.u32(92)), "CLOCK_???");
    }
    if length > 96 {
        hex(show, "sample_regs_intr", attr.u64(96));
    }
    if length > 104 {
        number(show, "aux_watermark", u64::from(attr.u32(104)));
    }
    if length > 108 {
        number(show, "sample_max_stack", u64::from(attr.u16(108)));
        if length > 110 && attr.u16(110) != 0 {
            show.write(format_args!(" /* bytes 110..111: {:#x} */", attr.u16(110)));
        }
    }
    if length > 112 {
        number(show, "aux_sample_size", u64::from(attr.u32(112)));
    }
    if length > 116 {
        let action = u64::from(attr.u32(116));
        for (bit, name) in ["aux_start_paused", "aux_pause", "aux_resume"]
            .iter()
            .enumerate()
        {
            number(show, name, action >> bit & 1);
        }
        if action >> 3 != 0 {
            hex(show, "__reserved_3", action >> 3);
            show.put(" /* Bits 931..959 */");
        }
    }
    if length > 120 {
        hex(show, "sig_data", attr.u64(120));
    }
    if length > 128 {
        hex(show, "config3", attr.u64(128));
    }
    if length > KNOWN {
        show.rest();
    }
}

/// How far a sample may be from the instruction that caused it.
fn precision(show: &mut Show<'_>, value: u64) {
    const MEANS: [&str; 4] = [
        "arbitrary skid",
        "constant skid",
        "requested to have 0 skid",
        "must have 0 skid",
    ];
    show.field("precise_ip");
    show.write(format_args!("{value} /* {} */", MEANS[value as usize & 3]));
}

/// What is counted, which the type gives its meaning.
fn event(show: &mut Show<'_>, kind: u32, config: u64) {
    match kind {
        // The upper half names one of several kinds of processors.
        HARDWARE if config >> 32 != 0 => {
            show.hex(config >> 32);
            show.put("<<32|");
            show.choice(PERF_COUNT_HW, config & 0xffff_ffff, "PERF_COUNT_HW_???");
        }
        HARDWARE => show.choice(PERF_COUNT_HW, config, "PERF_COUNT_HW_???"),
        SOFTWARE => show.choice(PERF_COUNT_SW, config, "PERF_COUNT_SW_???"),
        TRACEPOINT => show.number(config),
        CACHE => {
            if config >> 32 != 0 {
                show.hex(config >> 32);
                show.put("<<32|");
            }
            if config >> 24 & 255 != 0 {
                show.hex(config >> 24 & 255);
                show.put("<<24|");
            }
            show.choice(
                PERF_COUNT_HW_CACHE_RESULT,
                config >> 16 & 255,
                "PERF_COUNT_HW_CACHE_RESULT_???",
            );
            show.put("<<16|");
            show.choice(
                PERF_COUNT_HW_CACHE_OP,
                config >> 8 & 255,
                "PERF_COUNT_HW_CACHE_OP_???",
            );
            show.put("<<8|");
            show.choice(PERF_COUNT_HW_CACHE, config & 255, "PERF_COUNT_HW_CACHE_???");
        }
        _ => show.hex(config),
    }
}
