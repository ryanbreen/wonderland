//! Stopping the machine itself with reboot(2), for the last command of a shutdown.
use crate::procctl::{self, reboot};
use std::{
    ffi::{c_char, CStr},
    fs::File,
    io::{self, ErrorKind},
    os::fd::AsRawFd,
};

/// What the kernel does once every process has ended.
#[derive(Clone, Copy, Debug)]
pub enum Stop<'a> {
    Halt,
    PowerOff,
    Restart,
    /// Start the kernel that kexec_load(2) prepared.
    Kexec,
    /// Restart, and give this text to the firmware.
    Tell(&'a CStr),
}

// Linux system call numbers, and the commands of reboot(2), from the libc crate.
#[cfg(target_arch = "x86_64")]
const SYS_REBOOT: i64 = 169;
#[cfg(target_arch = "aarch64")]
const SYS_REBOOT: i64 = 142;
const RESTART: u32 = 0x0123_4567;
const HALT: u32 = 0xcdef_0123;
const POWER_OFF: u32 = 0x4321_fedc;
const RESTART2: u32 = 0xa1b2_c3d4;
const KEXEC: u32 = 0x4558_4543;
/// No command. The kernel refuses it with EINVAL, and first with EPERM a caller that may
/// not stop the machine.
const NOTHING: u32 = 1;

/// Whether the kernel lets this process stop the machine. Root in a container often may not.
pub fn allowed() -> io::Result<()> {
    let refusal = call(NOTHING, c"");
    match refusal.kind() {
        ErrorKind::InvalidInput => Ok(()),
        _ => Err(refusal),
    }
}

/// Stop the machine at once, without a sync. This returns only when the kernel
/// refuses. In a PID namespace of its own, only the namespace ends.
pub fn stop(how: Stop) -> io::Error {
    let mut text = c"";
    let command = match how {
        Stop::Halt => HALT,
        Stop::PowerOff => POWER_OFF,
        Stop::Restart => RESTART,
        Stop::Kexec => KEXEC,
        Stop::Tell(message) => {
            text = message;
            RESTART2
        }
    };
    if matches!(how, Stop::Halt | Stop::PowerOff) {
        // Ctrl-Alt-Del restarts a halted machine. A PID namespace has no such switch.
        let _ = procctl::set_ctrl_alt_del(true);
    }
    call(command, text)
}

fn call(command: u32, text: &CStr) -> io::Error {
    extern "C" {
        fn syscall(number: i64, ...) -> i64;
    }
    // SAFETY: the magic numbers and the command are integers, and the last argument
    // is a NUL-terminated text that outlives the call. Std has no reboot(2).
    let result = unsafe {
        syscall(
            SYS_REBOOT,
            reboot::MAGIC1,
            reboot::MAGIC2,
            command,
            text.as_ptr(),
        )
    };
    if result < 0 {
        io::Error::last_os_error()
    } else {
        ErrorKind::Other.into()
    }
}

/// Have an ATA disk write its cache and stop its motor.
pub fn standby(disk: &File) -> io::Result<()> {
    // HDIO_DRIVE_CMD of ioctl_list(2). Its four bytes are the ATA command STANDBY
    // IMMEDIATE, the sector count, the feature, and the sectors to read back.
    const DRIVE_COMMAND: usize = 0x031f;
    extern "C" {
        fn ioctl(fd: i32, request: usize, ...) -> i32;
    }
    let mut command = [0xe0u8, 0, 0, 0];
    // SAFETY: the request reads and writes the four live bytes, and asks for no
    // sectors after them. Std has no drive commands.
    let result = unsafe {
        ioctl(
            disk.as_raw_fd(),
            DRIVE_COMMAND,
            command.as_mut_ptr().cast::<c_char>(),
        )
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
