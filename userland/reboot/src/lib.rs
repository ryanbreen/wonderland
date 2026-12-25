//! halt(8), reboot(8), and poweroff(8). On Breenix they ask init to stop the system.
//! On Linux they start shutdown(8), or stop the machine themselves when init has done
//! its part or -f asks for it. On macOS and FreeBSD no init takes the request, so it
//! fails, and the system keeps running.
#![forbid(unsafe_code)]
use std::{
    ffi::OsString,
    io::{self, Write},
    process::ExitCode,
};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(test)]
mod tests;

/// Where the machine is stopped from here, more options say how.
const LINUX: bool = cfg!(target_os = "linux");

#[derive(Clone, Debug, PartialEq)]
struct Plan {
    /// "halt", "poweroff", or "reboot".
    action: &'static str,
    /// Only write the record.
    only: bool,
    force: bool,
    record: bool,
    sync: bool,
    interfaces: bool,
    standby: bool,
    kexec: bool,
    message: Option<Vec<u8>>,
}
impl Plan {
    fn new(action: &'static str) -> Self {
        Self {
            action,
            only: false,
            force: false,
            record: true,
            sync: true,
            interfaces: false,
            standby: false,
            kexec: false,
            message: None,
        }
    }
}

/// An operand or an option the command does not take: print the usage.
#[derive(Debug, PartialEq)]
struct Usage;

fn plan(action: &'static str, words: &[&[u8]]) -> Result<Plan, Usage> {
    let mut plan = Plan::new(action);
    let mut words = words.iter();
    while let Some(word) = words.next() {
        // `--` and `-` are operands here, which the command does not take.
        let Some(opts) = word
            .strip_prefix(b"-")
            .filter(|o| !o.is_empty() && *o != b"-")
        else {
            return Err(Usage);
        };
        for (i, flag) in opts.iter().enumerate() {
            match flag {
                b'f' => plan.force = true,
                b'p' => {
                    if plan.action == "halt" {
                        plan.action = "poweroff"
                    }
                }
                b'w' => plan.only = true,
                b'd' => plan.record = false,
                b'n' => (plan.record, plan.sync) = (false, false),
                b'i' if LINUX => plan.interfaces = true,
                b'h' if LINUX => plan.standby = true,
                b'k' if LINUX => plan.kexec = true,
                b'm' if LINUX => {
                    let text = match &opts[i + 1..] {
                        [] => words.next().ok_or(Usage)?,
                        rest => rest,
                    };
                    plan.message = Some(text.to_vec());
                    // shutdown takes no such text, so this stops the machine itself.
                    plan.force = true;
                    break;
                }
                _ => return Err(Usage),
            }
        }
    }
    Ok(plan)
}

/// The help text. --help prints it on stdout; a usage error prints it on
/// stderr and exits 1, as the reference does with its own usage.
fn usage(name: &str) -> Vec<u8> {
    format!(
        "Usage: {name} [-fpwdn] [-hik] [-m TEXT]
Ask init to {name}. Use -f to do it without init, -p to power off on halt,
-w to record only, -d to omit wtmp, or -n to omit user sync and wtmp.
On Linux, just before the end, -i takes the network down, and -h stops the disks.
To restart, -k starts the kernel that kexec loaded, and -m gives TEXT to the firmware.
"
    )
    .into_bytes()
}

/// Writing a record or stopping the system requires root. A request that
/// only records and omits the record (`-w` with `-d` or `-n`) changes no state.
fn needs_root(plan: &Plan) -> bool {
    !plan.only || plan.record
}

#[cfg(target_os = "breenix")]
fn kernel_check() -> io::Result<()> {
    let code = bu_sys::reboot_probe();
    Err(io::Error::other(if code == -1 {
        "permission denied".into()
    } else {
        format!("kernel check returned {code}")
    }))
}

/// halt, reboot or poweroff; `version` is the command's own.
pub fn run(name: &'static str, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    if args == ["--help"] {
        return bu_sys::finish(name, bu_sys::stdout().write_all(&usage(name)));
    }
    if args == ["--version"] {
        return bu_sys::finish(name, bu_diag::print_version(name, version));
    }
    #[cfg(target_os = "breenix")]
    if args == ["--kernel-check"] {
        return bu_sys::finish(name, kernel_check());
    }
    let words: Vec<_> = args.iter().map(|a| a.as_encoded_bytes()).collect();
    let Ok(plan) = plan(name, &words) else {
        let _ = io::stderr().write_all(&usage(name));
        return ExitCode::FAILURE;
    };
    if needs_root(&plan) && bu_sys::user_ids().1 != 0 {
        return bu_sys::finish(name, Err(io::Error::other("must be superuser.")));
    }
    if plan.only {
        let result = if plan.record {
            bu_initctl::records().shutdown()
        } else {
            Ok(())
        };
        return bu_sys::finish(name, result);
    }
    #[cfg(target_os = "linux")]
    return linux::stop(name, &plan);
    #[cfg(not(target_os = "linux"))]
    bu_sys::finish(name, ask(name, &plan))
}

#[cfg(not(target_os = "linux"))]
fn ask(name: &str, plan: &Plan) -> io::Result<()> {
    #[cfg(target_os = "breenix")]
    if plan.sync {
        bu_sys::sync_storage()
    }
    let mut line = format!("shutdown {}", plan.action);
    if plan.force {
        line.push_str(" force")
    }
    if !plan.record {
        line.push_str(" no-wtmp")
    }
    bu_initctl::send(&line)?;
    writeln!(bu_sys::stdout(), "{name}: shutdown accepted")
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    run("reboot", env!("CARGO_PKG_VERSION"), argv)
}
