//! ipcrm(1)
#![forbid(unsafe_code)]
use bu_sys::sysinfo::{ipc_ctl, ipc_entries, ipc_key, ipc_key_bits, Ipc, Query};
fn kind(tag: &str) -> Ipc {
    match tag {
        "msg" => Ipc::Queue,
        "shm" => Ipc::Memory,
        "sem" => Ipc::Semaphore,
        _ => unreachable!(),
    }
}
use bu_opt::{Arg::*, Spec};
use std::{ffi::OsString, io::Write};
pub fn main(argv: impl Iterator<Item = OsString>) -> std::process::ExitCode {
    bu_sys::quiet_sigpipe();
    let mut out = bu_diag::Reports::default();
    let status = if let Err(e) = run(argv, &mut out) {
        let _ = std::io::stderr()
            .lock()
            .write_all(&[b"ipcrm: " as &[u8], e.as_encoded_bytes(), b"\n"].concat());
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    };
    out.finish(&bu_diag::Diagnostics(env!("CARGO_PKG_NAME")), status)
}
fn run(argv: impl Iterator<Item = OsString>, out: &mut bu_diag::Reports) -> Result<(), OsString> {
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = bu_opt::parse_native(
        &[
            Spec::new("shmem-id", Some('m'), Required),
            Spec::new("queue-id", Some('q'), Required),
            Spec::new("semaphore-id", Some('s'), Required),
            Spec::new("shmem-key", Some('M'), Required),
            Spec::new("queue-key", Some('Q'), Required),
            Spec::new("semaphore-key", Some('S'), Required),
            Spec::new("all", Some('a'), Optional),
            Spec::new("verbose", Some('v'), Flag),
            Spec::new("help", Some('h'), Flag),
            Spec::new("version", Some('V'), Flag),
        ],
        &args,
        false,
        |_| false,
    )?;
    for opt in &parsed.options {
        match opt.name {
            "help" => {
                out.line(format_args!("Usage: ipcrm [-v] [-m ID] [-q ID] [-s ID] [-M KEY] [-Q KEY] [-S KEY] [-a[=shm|msg|sem]]\nRemove System V shared memory, queues or semaphore sets."));
                return Ok(());
            }
            "version" => {
                out.line(format_args!(
                    "{}",
                    bu_diag::version_line("ipcrm", env!("CARGO_PKG_VERSION"))
                ));
                return Ok(());
            }
            _ => {}
        }
    }
    let verbose = parsed.options.iter().any(|o| o.name == "verbose");
    if args.is_empty() {
        return Err("bad usage\nTry 'ipcrm --help' for more information.".into());
    }
    let mut failed = false;
    if !parsed.operands.is_empty() {
        let tag = parsed.operands[0].to_str().ok_or("invalid resource")?;
        if !matches!(tag, "msg" | "shm" | "sem")
            || parsed.operands.len() < 2
            || !parsed.options.is_empty()
        {
            return Err("invalid arguments".into());
        }
        for arg in &parsed.operands[1..] {
            failed |= !remove(out, verbose, tag, parse(arg, id(arg))?);
        }
    }
    for o in parsed.options {
        match o.name {
            "verbose" => (),
            "all" => {
                let tags = if let Some(v) = o.value {
                    match v.to_str() {
                        Some(t @ ("msg" | "shm" | "sem")) => vec![t],
                        _ => return Err("invalid resource for --all".into()),
                    }
                } else {
                    vec!["shm", "msg", "sem"]
                };
                for t in tags {
                    for (id, _) in ipc_entries(kind(t)).map_err(|e| bu_diag::file_error(&e))? {
                        failed |= !remove(out, verbose, t, id);
                    }
                }
            }
            s => {
                let tag = match s.split_once('-').unwrap().0 {
                    "queue" => "msg",
                    "shmem" => "shm",
                    _ => "sem",
                };
                let value = o.value.unwrap();
                let object = if s.ends_with("-key") {
                    let bits = ipc_key_bits(kind(tag));
                    let n = parse(value, key(value, bits))?;
                    if n == 0 {
                        return Err("illegal key (0)".into());
                    }
                    let Some((id, _)) = ipc_entries(kind(tag))
                        .map_err(|e| bu_diag::file_error(&e))?
                        .into_iter()
                        .find(|(_, r)| ipc_key(r) == n as u64 & u64::MAX >> (64 - bits))
                    else {
                        bu_sys::eprintln!("ipcrm: invalid key ({n})");
                        failed = true;
                        continue;
                    };
                    id
                } else {
                    parse(value, id(value))?
                };
                failed |= !remove(out, verbose, tag, object);
            }
        }
    }
    if failed {
        std::process::exit(1)
    }
    Ok(())
}
fn remove(out: &mut bu_diag::Reports, verbose: bool, tag: &str, id: i32) -> bool {
    if verbose {
        out.line(format_args!("removing {tag} id `{id}'"))
    }
    if let Err(e) = ipc_ctl(kind(tag), id, Query::Remove) {
        if bu_sys::sysinfo::ipc_missing(&e) {
            bu_sys::eprintln!("ipcrm: invalid id ({id})")
        } else {
            bu_sys::eprintln!("ipcrm: {id}: {}", bu_diag::file_error(&e))
        }
        false
    } else {
        true
    }
}
fn id(arg: &std::ffi::OsStr) -> Option<i32> {
    arg.to_str()?.parse().ok()
}

/// A key of 32 or 64 bits, with its sign. ipcs(1) prints the bits in
/// hexadecimal, so those may be a negative number's.
fn key(arg: &std::ffi::OsStr, bits: u32) -> Option<i64> {
    let s = arg.to_str()?;
    let unused = 64 - bits;
    let (digits, radix) = if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        (h, 16)
    } else if s.starts_with('0') {
        (s, 8)
    } else {
        return s.parse().ok().filter(|n: &i64| n << unused >> unused == *n);
    };
    let n = u64::from_str_radix(digits, radix).ok()?;
    (n <= u64::MAX >> unused).then_some((n << unused) as i64 >> unused)
}

fn parse<T>(arg: &std::ffi::OsStr, number: Option<T>) -> Result<T, OsString> {
    number.ok_or_else(|| {
        let mut m = OsString::from("failed to parse argument: '");
        m.push(arg);
        m.push("'");
        m
    })
}

#[test]
fn keys_are_whole() {
    let key = |s: &str, bits| key(s.as_ref(), bits);
    for bits in [32, 64] {
        assert_eq!(key("42", bits), Some(42));
        assert_eq!(key("0x2a", bits), Some(42));
        assert_eq!(key("052", bits), Some(42));
        assert_eq!(key("-1", bits), Some(-1));
        assert_eq!(key("0x1ffffffffffffffff", bits), None);
    }
    assert_eq!(key("0xfffffffe", 32), Some(-2));
    assert_eq!(key("0xfffffffe", 64), Some(0xffff_fffe));
    assert_eq!(key("0xfffffffffffffffe", 64), Some(-2));
    // The low half of a wide key is another key, not this one.
    for wide in ["0x10000002a", "4294967338"] {
        assert_eq!(key(wide, 32), None);
        assert_eq!(key(wide, 64), Some(0x1_0000_002a));
    }
}
