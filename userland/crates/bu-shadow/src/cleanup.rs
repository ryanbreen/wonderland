//! An uncatchable signal skips destructors. Fork before acquiring the
//! process-local mutex, and let a pipe close notify a second lock holder.
//! The single-threaded command sends a one-byte completion signal.
use super::*;
use bu_sys::shell::{self, Fork};
use std::io::{self, Read, Write};

fn watch(root: &Path, mut reader: io::PipeReader, staged: &[PathBuf]) -> Result<()> {
    if reader.read(&mut [0]).map_err(ioerr)? != 0 {
        return Ok(());
    }
    // Writer exited without disarming. Serialize with any subsequent writer
    // before touching its scratch names. Leave the record-lock inode in place.
    // The lock also ends the journal of the writer, or fails and leaves it.
    let _lock = ac::Lock::acquire_prefix(root)?;
    for path in staged {
        match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(ioerr(e).into()),
            _ => {}
        }
    }
    fs::File::open(root.join("etc"))
        .and_then(|f| ac::flush(&f))
        .map_err(|e| ioerr(e).into())
}

/// For an operation that replaces files under etc, which are not databases,
/// without a journal. The cleaner removes their staged copies, which have names of
/// their own.
pub fn guarded(root: &Path, files: &[&str], operation: impl FnOnce() -> Result<()>) -> Result<()> {
    let staged = |file: &&str| ac::staged(root, file, std::process::id());
    with_cleaner(root, operation, &files.iter().map(staged).collect::<Vec<_>>())
}

/// For an operation with a journal, which also accounts for the staged files.
pub fn journaled(root: &Path, operation: impl FnOnce() -> Result<()>) -> Result<()> {
    with_cleaner(root, operation, &[])
}

fn with_cleaner(
    root: &Path,
    operation: impl FnOnce() -> Result<()>,
    staged: &[PathBuf],
) -> Result<()> {
    let (reader, mut writer) = io::pipe().map_err(ioerr)?;
    let pid = match shell::fork().map_err(ioerr)? {
        Fork::Child => {
            drop(writer);
            std::process::exit(i32::from(watch(root, reader, staged).is_err()))
        }
        Fork::Parent(pid) => pid,
    };
    drop(reader);
    // A foreground process group signal must not kill the cleaner alongside
    // the writer. Establish its group before the first scratch creation.
    let ready = shell::set_group(pid, 0).map_err(|e| ioerr(e).into());
    let result = ready.and_then(|_| operation());
    if result.is_ok() {
        let _ = writer.write_all(b".");
    }
    drop(writer);
    let (_, status) = shell::wait(pid, true, false)
        .map_err(ioerr)?
        .ok_or_else(|| tr!("missing account cleanup status"))?;
    // After a failed operation, its own error says more.
    result?;
    if !status.success() {
        return Err(tr!("account cleanup failed").into());
    }
    Ok(())
}
