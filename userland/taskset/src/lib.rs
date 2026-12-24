//! taskset(1)
#![forbid(unsafe_code)]
use bu_opt::{Arg::*, Spec};
use bu_sched::{execute, number, threads};
use bu_sys::klog::*;
use std::ffi::OsStr;
use std::{ffi::OsString, io::Write};
pub fn main(argv: impl Iterator<Item = OsString>) -> std::process::ExitCode {
    bu_sys::restore_sigpipe();
    let mut out = bu_diag::Reports::default();
    let status = if let Err(e) = run(argv, &mut out) {
        let _ = std::io::stderr()
            .lock()
            .write_all(&[b"taskset: " as &[u8], e.as_encoded_bytes(), b"\n"].concat());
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
            Spec::new("all-tasks", Some('a'), Flag),
            Spec::new("cpu-list", Some('c'), Flag),
            Spec::new("pid", Some('p'), Flag),
            Spec::new("help", Some('h'), Flag),
            Spec::new("version", Some('V'), Flag),
        ],
        &args,
        true,
        |_| false,
    )?;
    for opt in &parsed.options {
        match opt.name {
            "help" => {
                out.line(format_args!("Usage: taskset [-c] MASK COMMAND [ARG...]\n       taskset [-ac] -p [MASK] PID\n--cpu-list (-c) accepts ranges such as 0-6:2,9. Otherwise use a hex mask.\n--pid (-p) queries or changes a running task. --all-tasks (-a) includes each thread.\n-h, --help shows usage. -V, --version reports the version."));
                return Ok(());
            }
            "version" => {
                out.line(format_args!(
                    "{}",
                    bu_diag::version_line("taskset", env!("CARGO_PKG_VERSION"))
                ));
                return Ok(());
            }
            _ => {}
        }
    }
    let has = |s| parsed.options.iter().any(|o| o.name == s);
    let list = has("cpu-list");
    let all = has("all-tasks");
    let args = parsed.operands;
    if has("pid") {
        if !(1..=2).contains(&args.len()) {
            return Err("expected [mask] pid".into());
        }
        let pid = number(args[args.len() - 1])?;
        let mask = if args.len() == 2 {
            Some(parse(args[0], list)?)
        } else {
            None
        };
        for tid in threads(pid, all)? {
            let id = if all { tid } else { pid };
            report(out, id, tid, list, "current")?;
            if let Some(m) = mask {
                set(tid, m)?;
                report(out, id, tid, list, "new")?
            }
        }
        Ok(())
    } else {
        if args.len() < 2 {
            return Err("expected mask and command".into());
        }
        let m = parse(args[0], list)?;
        set(0, m)?;
        execute(env!("CARGO_PKG_NAME"), &args[1..])
    }
}
fn set(tid: u32, mask: u64) -> Result<(), OsString> {
    let id = if tid == 0 { std::process::id() } else { tid };
    let error =
        |reason: &str| OsString::from(format!("failed to set pid {id}'s affinity: {reason}"));
    // sched_setaffinity(2) rejects an empty set, including after intersection.
    if mask == 0 {
        return Err(error("Invalid argument"));
    }
    sched_setaffinity(tid, &mask.to_ne_bytes()).map_err(|e| error(&bu_diag::file_error(&e)))
}
// sched_setaffinity(2): Breenix exposes one native word.
fn parse(arg: &OsStr, list: bool) -> Result<u64, OsString> {
    let err = || {
        let mut e = OsString::from(if list {
            "failed to parse CPU list: "
        } else {
            "failed to parse CPU mask: "
        });
        e.push(arg);
        e
    };
    let s = arg.to_str().ok_or_else(err)?;
    // from_str_radix accepts a leading plus, unlike taskset(1) masks.
    if s.contains('+') {
        return Err(err());
    }
    if !list {
        let s = s
            .strip_prefix("0x")
            .or_else(|| s.strip_prefix("0X"))
            .unwrap_or(s);
        let mut words = s.split(',');
        let first = words.next().ok_or_else(err)?;
        let mut mask = u64::from_str_radix(first, 16).map_err(|_| err())?;
        for word in words {
            if mask > u32::MAX.into() || word.len() > 8 {
                return Err(err());
            }
            mask = (mask << 32) | u64::from(u32::from_str_radix(word, 16).map_err(|_| err())?)
        }
        return Ok(mask);
    }
    // A CPU past the native word is left out of the set, as the kernel leaves
    // out one the machine lacks; a set left empty fails in set().
    bu_sched::cpu_list(arg, false).map(|cpus| cpus.mask).ok_or_else(err)
}
fn report(
    out: &mut bu_diag::Reports,
    id: u32,
    tid: u32,
    list: bool,
    when: &str,
) -> Result<(), OsString> {
    // sched_getaffinity(2) refuses a buffer shorter than the kernel's own mask,
    // so there is room for 8192 processors, the most that Linux takes.
    let mut bytes = [0; 1024];
    let len = sched_getaffinity(tid, &mut bytes).map_err(|e| bu_diag::file_error(&e))?;
    let text = show(&bytes[..len], list);
    let what = if list { "list" } else { "mask" };
    out.line(format_args!("pid {id}'s {when} affinity {what}: {text}"));
    Ok(())
}
/// The kernel's mask, an array of native words, as a list or in hexadecimal.
fn show(bytes: &[u8], list: bool) -> String {
    let words: Vec<_> = bytes
        .chunks_exact(8)
        .map(|b| u64::from_ne_bytes(b.try_into().unwrap()))
        .collect();
    if list {
        let mut spans = vec![];
        let mut iter = (0..words.len() * 64)
            .filter(|i| words[i / 64] & (1u64 << (i % 64)) != 0)
            .peekable();
        while let Some(start) = iter.next() {
            let mut end = start;
            while iter.peek() == Some(&(end + 1)) {
                end += 1;
                iter.next();
            }
            spans.push(if start == end {
                start.to_string()
            } else {
                format!("{start}-{end}")
            })
        }
        return spans.join(",");
    }
    let high = words.iter().rposition(|&w| w != 0).unwrap_or(0);
    let mut text = format!("{:x}", words.get(high).unwrap_or(&0));
    for word in words[..high].iter().rev() {
        text.push_str(&format!("{word:016x}"));
    }
    text
}

#[test]
fn a_mask_past_64_processors() {
    let bytes = |words: &[u64]| -> Vec<u8> { words.iter().flat_map(|w| w.to_ne_bytes()).collect() };
    let one = bytes(&[0x255, 0]);
    assert_eq!((show(&one, true).as_str(), show(&one, false).as_str()), ("0,2,4,6,9", "255"));
    let all = bytes(&[u64::MAX, u64::MAX, 0]);
    assert_eq!(show(&all, true), "0-127");
    assert_eq!(show(&all, false), "f".repeat(32));
    let high = bytes(&[2, 1 << 36]);
    assert_eq!(show(&high, true), "1,100");
    assert_eq!(show(&high, false), "10000000000000000000000002");
    assert_eq!((show(&bytes(&[0]), true).as_str(), show(&bytes(&[0]), false).as_str()), ("", "0"));
}

#[test]
fn mask_syntax() {
    assert!(parse(OsStr::new("+1"), false).is_err());
    assert_eq!(
        parse(OsStr::new("0x1,00000001"), false).unwrap(),
        (1 << 32) | 1
    );
    assert_eq!(parse(OsStr::new("0-6:2,9"), true).unwrap(), 0x255);
    assert!(parse(OsStr::new("+1"), true).is_err());
}
