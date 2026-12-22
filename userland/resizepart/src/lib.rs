//! resizepart(8): tell the kernel a partition's new length, with BLKPG's
//! resize request (Breenix need K42). The request carries the partition's
//! start, which the reference reads from sysfs. Breenix has no sysfs, so the
//! start comes from the disk's own table (bu-part); Breenix refuses a resize
//! that would move the start (EINVAL), so a table that disagrees with the
//! kernel is refused rather than acted on. A disk that is not a block device
//! has no kernel partitions, which is reported as the reference does. The
//! disk itself is not written. Messages follow util-linux 2.41.5's
//! resizepart as captured in the pinned image.
#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use bu_part::list;
use bu_sys::{
    disk::Block,
    storage::{self, Partition},
};
use std::{
    ffi::OsString,
    fs::File,
    os::{fd::AsFd, unix::fs::FileTypeExt},
    process::ExitCode,
};

const OPTIONS: &[Spec] = &[
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

const HELP: &str = "Usage: resizepart DISK NUMBER LENGTH
Tell the kernel that partition NUMBER of DISK is now LENGTH sectors long
(512-byte sectors), keeping its start. The disk is not written.
  -h, --help     show this help and exit
  -V, --version  show the version and exit
";

/// Partition `number`'s start in bytes, from the table on the block device.
fn start(file: &mut File, number: i32) -> Result<i64, String> {
    let missing = || "No such file or directory".to_string();
    let block = file.metadata().is_ok_and(|m| m.file_type().is_block_device());
    if !block {
        return Err("Success".into());
    }
    let size = Block::Size.apply(file.as_fd()).map_err(|e| bu_diag::file_error(&e))?;
    let sector = Block::Sector.apply(file.as_fd()).map_err(|e| bu_diag::file_error(&e))?.max(512);
    let listing = list::read(file, sector, size / sector, None)
        .map_err(|e| bu_diag::file_error(&e))?
        .ok_or_else(missing)?;
    let entry = listing
        .entries
        .iter()
        .find(|e| i64::from(e.number) == i64::from(number))
        .ok_or_else(missing)?;
    i64::try_from(entry.start * sector).map_err(|_| missing())
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("resizepart");
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    // The first of -h and -V answers alone.
    if let Some(o) = parsed.options.first() {
        return match o.name {
            "help" => diag.help(HELP, 0),
            _ => diag.version(env!("CARGO_PKG_VERSION"), 0),
        };
    }
    let [disk, part, length] = parsed.operands[..] else {
        return diag.usage("not enough arguments", 1);
    };
    let mut file = match File::open(disk) {
        Ok(f) => f,
        Err(e) => {
            return diag.error(
                format_args!("cannot open {}: {}", disk.to_string_lossy(), bu_diag::file_error(&e)),
                1,
            )
        }
    };
    let Some(part) = part.to_str().and_then(|s| s.parse::<i32>().ok()) else {
        return diag.error(
            format_args!("invalid partition number argument: '{}'", part.to_string_lossy()),
            1,
        );
    };
    let start = match start(&mut file, part) {
        Ok(s) => s,
        Err(why) => {
            return diag.plain_operand(
                disk,
                format_args!("failed to get start of the partition number {part}: {why}"),
            )
        }
    };
    let Some(length) = length.to_str().and_then(|s| s.parse::<i64>().ok()).and_then(|n| n.checked_mul(512)) else {
        return diag.error(
            format_args!("invalid length argument: '{}'", length.to_string_lossy()),
            1,
        );
    };
    match storage::partition(&file, Partition::Resize, part, start, length) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => diag.error(
            format_args!("failed to resize partition: {}", bu_diag::file_error(&e)),
            1,
        ),
    }
}
