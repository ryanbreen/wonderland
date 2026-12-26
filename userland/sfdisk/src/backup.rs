//! --backup and --backup-pt-sectors: the sectors of a table, each part of it in a file of its
//! own, which dd(1) can put back.
use super::*;
use std::{
    fs::OpenOptions,
    io::{Read, Seek, SeekFrom},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
};

/// What the parts of a table are called, and where they are, in bytes.
fn parts(f: &mut std::fs::File, t: &Table) -> Result<Vec<(&'static str, usize, usize)>> {
    if !t.gpt {
        let records = t.chain.iter().map(|&at| ("EBR", at * 512, 512));
        return Ok([("MBR", 0, 512)].into_iter().chain(records).collect());
    }
    let (end, width) = (t.sectors, t.low() - 2);
    // The headers say where the entries are, but for a damaged one.
    let mut entries = |header: usize, usual: usize| -> Result<usize> {
        let mut h = [0; 512];
        f.seek(SeekFrom::Start(header as u64 * 512))?;
        f.read_exact(&mut h)?;
        let at = u64::from_le_bytes(h[72..80].try_into().unwrap()) as usize;
        let fine = &h[..8] == b"EFI PART" && at < end - width;
        Ok(if fine { at } else { usual } * 512)
    };
    Ok(vec![
        ("PMBR", 0, 512),
        ("GPT Header", 512, 512),
        ("GPT Entries", entries(1, 2)?, width * 512),
        ("GPT Backup Entries", entries(end - 1, end - 1 - width)?, width * 512),
        ("GPT Backup Header", (end - 1) * 512, 512),
    ])
}

/// Copy the sectors of the table that is on the disk. A file is named after PREFIX, the
/// disk, and the offset. The result is a status.
pub fn save(
    name: &str,
    path: &OsStr,
    f: &mut std::fs::File,
    t: &Table,
    prefix: Option<&OsStr>,
    quiet: bool,
    out: &mut impl Write,
) -> Result<u8> {
    if bu_probe::sector(f)? != 512 {
        return Err(Error::other("only 512-byte sectors are supported"));
    }
    let mut start = match prefix {
        Some(prefix) => prefix.to_owned(),
        None => match std::env::var_os("HOME") {
            Some(home) => PathBuf::from(home).join("sfdisk").into(),
            None => {
                report(name, &[b"failed to create a backup file, $HOME undefined"])?;
                return Ok(1);
            }
        },
    };
    start.push("-");
    start.push(Path::new(path).file_name().unwrap_or_default());
    let mut lines = b"Backup files:\n".to_vec();
    for (what, at, size) in parts(f, t)? {
        let mut file = start.clone();
        file.push(format!("-0x{at:08x}.bak"));
        let mut data = vec![0; size];
        f.seek(SeekFrom::Start(at as u64))?;
        f.read_exact(&mut data)?;
        let mut new = OpenOptions::new();
        let new = new.write(true).create(true).truncate(true).mode(0o600);
        if new.open(&file).and_then(|mut new| new.write_all(&data)).is_err() {
            report(name, &[path.as_bytes(), b": failed to create a backup"])?;
            return Ok(1);
        }
        write!(lines, "{what:>12} (offset {at:>5}, size {size:>5}): ")?;
        lines.extend_from_slice(file.as_bytes());
        lines.push(b'\n');
    }
    if !quiet {
        lines.push(b'\n');
        out.write_all(&lines)?;
        out.flush()?;
    }
    Ok(0)
}
