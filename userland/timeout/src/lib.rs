//! timeout(1), signal(7). Only the supervisor blocks signals.
#![forbid(unsafe_code)]
use bu_run::*;
use bu_sys::{launch, process::kill, signal::*};
use std::{
    ffi::OsStr,
    io::{self, Write},
    process::ExitCode,
    time::{Duration, Instant},
};
/// Longer than anyone waits, and short enough for every kind of clock.
const FOREVER: Duration = Duration::from_secs(i32::MAX as u64);
fn duration(a: &OsStr) -> Duration {
    let parse = || {
        let numbers = bu_nls::Numbers::current();
        let s = numbers.plain(a.to_str()?.trim_start());
        let (n, unit) = if let Some((n, used)) = bu_fmt::hex_prefix(&s) {
            (n, &s[used..])
        } else {
            let num = s.strip_suffix(['s', 'm', 'h', 'd']).unwrap_or(&s);
            (num.parse::<f64>().ok()?, &s[num.len()..])
        };
        let scale = match unit {
            "" | "s" => 1.,
            "m" => 60.,
            "h" => 3600.,
            "d" => 86400.,
            _ => return None,
        };
        let time = Duration::try_from_secs_f64(n * scale).unwrap_or(FOREVER);
        // Zero is no limit, so a time that is too short to tell from it is not zero.
        let least = Duration::from_nanos((n > 0.).into());
        (n >= 0.).then(|| time.clamp(least, FOREVER))
    };
    parse().unwrap_or_else(|| {
        let reason = format!("invalid time interval {}", bu_quote::locale(a));
        usage("timeout", reason)
    })
}
fn signal(a: &OsStr) -> i32 {
    let s = a.as_encoded_bytes().to_ascii_uppercase();
    let s = s.strip_prefix(b"SIG").unwrap_or(&s);
    match s {
        b"IOT" => SIGABRT,
        b"CLD" => SIGCHLD,
        b"POLL" => SIGIO,
        b"EXIT" => 0,
        _ => std::str::from_utf8(s)
            .ok()
            .and_then(|s| s.parse().ok())
            // Also the status that a signal gives, such as 137 for KILL.
            .map(|n: i32| if n >= 128 { n - 128 } else { n })
            .filter(|n| (0..=64).contains(n))
            .or_else(|| {
                (SIGHUP..=LAST_NAMED)
                    .find(|&n| signame(n).as_bytes().strip_prefix(b"SIG") == Some(s))
            })
            .unwrap_or_else(|| {
                let reason = format!("{}: invalid signal", bu_quote::locale(a));
                usage("timeout", reason)
            }),
    }
}
fn run(argv: impl Iterator<Item = std::ffi::OsString>) -> io::Result<i32> {
    let args: Vec<_> = argv.skip(1).collect();
    const HELP:&str="[-fpv] [-s SIGNAL] [-k GRACE] TIME COMMAND [ARG]...\nSend TERM or SIGNAL after TIME (s, m, h, d), then KILL after GRACE. Zero disables a timer. -f targets only COMMAND, -p keeps its status, -v reports signals.";
    let p = options(
        "timeout",
        env!("CARGO_PKG_VERSION"),
        &args,
        [
            Spec::new("foreground", Some('f'), Flag),
            Spec::new("preserve-status", Some('p'), Flag),
            Spec::new("verbose", Some('v'), Flag),
            Spec::new("kill-after", Some('k'), Required),
            Spec::new("signal", Some('s'), Required),
        ],
        HELP,
    );
    let (mut foreground, mut preserve, mut verbose) = (false, false, false);
    let mut grace = Duration::ZERO;
    let mut sig = SIGTERM;
    for o in p.options {
        match o.name {
            "foreground" => foreground = true,
            "preserve-status" => preserve = true,
            "verbose" => verbose = true,
            "kill-after" => grace = duration(o.value.unwrap()),
            _ => sig = signal(o.value.unwrap()),
        }
    }
    // The reference does not say what is missing.
    let Some((time, words)) = p
        .operands
        .split_first()
        .filter(|(_, words)| !words.is_empty())
    else {
        bu_sys::eprintln!("Try 'timeout --help' for more information.");
        std::process::exit(125)
    };
    let mut limit = duration(time);
    let mut cmd = command("timeout", words);
    bu_sys::default_sigchld()?;
    let mask = [SIGCHLD, SIGINT, SIGQUIT, SIGHUP, SIGTERM, SIGALRM, sig]
        .into_iter()
        .filter(|&n| {
            // Linux kill(2) can send real-time signals that the runtime
            // reserves. Leave those out of the supervisor's wait mask.
            #[cfg(target_os = "linux")]
            if n > SIGSYS && matches!(sigaction(n, None, None), Err(e) if e.kind() == io::ErrorKind::InvalidInput) {
                return false;
            }
            n != 0 && n != SIGKILL && n != SIGSTOP
        })
        .fold(0u64, |m, n| m | (1u64 << (n - 1)));
    let restore = launch::monitor(&mut cmd, mask, foreground)?;
    let mut child = match bu_sys::preserve_sigpipe(&mut cmd).spawn() {
        Ok(child) => child,
        Err(e) => {
            restore();
            launch_error("timeout", &cmd, e)
        }
    };
    let pid = child.id() as i32;
    let target = if foreground { pid } else { -pid };
    let mut start = Instant::now();
    let mut expired = false;
    loop {
        if let Some(result) = child.try_wait()? {
            restore();
            let code = status(result);
            return Ok(if expired && !preserve && code != 128 + SIGKILL {
                124
            } else {
                code
            });
        }
        let remaining = (!limit.is_zero()).then(|| limit.saturating_sub(start.elapsed()));
        let (send, deadline) = match launch::wait_signal(mask, remaining) {
            Ok(Some(SIGCHLD)) => continue,
            Ok(None) | Ok(Some(SIGALRM)) => {
                expired = true;
                (sig, true)
            }
            Ok(Some(n)) => (n, false),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                restore();
                return Err(e);
            }
        };
        if verbose {
            let label = signame(send).trim_start_matches("SIG");
            let _ = io::stderr().lock().write_all(
                &[
                    format!("timeout: sending signal {label} to command ").as_bytes(),
                    bu_quote::marks("‘").as_bytes(),
                    words[0].as_encoded_bytes(),
                    bu_quote::marks("’").as_bytes(),
                    b"\n",
                ]
                .concat(),
            );
        }
        // An unreaped child pins its ID through delivery.
        if let Err(e) = kill(target, send) {
            if e.raw_os_error() != Some(bu_sys::errno::ESRCH) {
                return Err(e);
            } // ESRCH, kill(2)
        }
        if !foreground && !matches!(send, SIGSTOP | SIGKILL) {
            let _ = kill(target, SIGCONT);
        }
        if deadline || !grace.is_zero() {
            start = Instant::now();
            limit = grace;
            grace = Duration::ZERO;
            sig = SIGKILL;
        }
    }
}
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    bu_sys::restore_sigpipe();
    ExitCode::from(run(argv).unwrap_or_else(|e| fail("timeout", file_error(&e), 125)) as u8)
}
