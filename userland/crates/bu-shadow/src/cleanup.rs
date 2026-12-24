//! An uncatchable signal skips destructors. Fork before acquiring the
//! process-local mutex, and let a pipe close notify a second lock holder.
//! The single-threaded command sends a one-byte completion signal.
use super::*;
use bu_sys::shell::{self, Fork};
use std::io::{self, Read, Write};

fn watch(root: &Path, mut reader: io::PipeReader, staged: Option<&str>) -> Result<()> {
    if reader.read(&mut [0]).map_err(ioerr)? != 0 {
        return Ok(());
    }
    // Writer exited without disarming. Serialize with any subsequent writer
    // before touching its scratch names. Leave the record-lock inode in place.
    // The lock also ends the journal of the writer, or fails and leaves it.
    let _lock = ac::Lock::acquire_prefix(root)?;
    if let Some(name) = staged {
        match fs::remove_file(root.join("etc").join(format!("{name}+"))) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(ioerr(e).into()),
            _ => {}
        }
    }
    fs::File::open(root.join("etc"))
        .and_then(|f| f.sync_all())
        .map_err(|e| ioerr(e).into())
}

/// For an operation that replaces one file under etc, which is not a database,
/// without a journal. The cleaner removes its staged copy. Those of the databases
/// can be another program's.
pub fn guarded(root: &Path, file: &str, operation: impl FnOnce() -> Result<()>) -> Result<()> {
    with_cleaner(root, operation, Some(file))
}

/// For an operation with a journal, which also accounts for the staged files.
pub fn journaled(root: &Path, operation: impl FnOnce() -> Result<()>) -> Result<()> {
    with_cleaner(root, operation, None)
}

fn with_cleaner(
    root: &Path,
    operation: impl FnOnce() -> Result<()>,
    staged: Option<&str>,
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
        .ok_or("missing account cleanup status")?;
    // After a failed operation, its own error says more.
    result?;
    if !status.success() {
        return Err("account cleanup failed".into());
    }
    Ok(())
}
