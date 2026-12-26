//! --move-data: carry what a partition holds to where its new start is.
use super::*;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
};

/// The bytes that are carried in one step.
const STEP: usize = 1 << 20;

/// Data to be carried: SIZE sectors from sector FROM to sector TO.
pub struct Move {
    node: Vec<u8>,
    number: usize,
    from: usize,
    to: usize,
    size: usize,
    log: Option<PathBuf>,
}

impl Move {
    /// What the change of partition NUMBER from OLD to the one in T asks for. `None` is a
    /// partition that stays where it is. HELD tells that somebody uses it. LOG is the value of the option.
    pub fn new(
        path: &[u8],
        number: usize,
        old: &Partition,
        t: &Table,
        held: bool,
        log: Option<&OsStr>,
    ) -> Result<Option<Self>> {
        let Some(p) = t.slots.get(number - 1).and_then(Option::as_ref) else {
            return Ok(None);
        };
        if p.start == old.start {
            return Ok(None);
        }
        let refuse = |why: &str| Err(Error::other(why));
        if p.size < old.size {
            return refuse("--move-data: the new partition is smaller than the old one; nothing was changed");
        }
        if p.extended() {
            return refuse("--move-data: an extended partition does not move");
        }
        // The chain of boot records is read once more when the table is written.
        if t.chain.iter().any(|at| (p.start..p.start + old.size).contains(at)) {
            return refuse("--move-data: a boot record of a logical partition is in the way; nothing was changed");
        }
        let node = node(path, number);
        // Whoever writes to the old place while the data moves loses what is written.
        if held {
            return refuse("--move-data: the partition is in use; nothing was changed");
        }
        let name = Path::new(OsStr::from_bytes(&node)).file_name().unwrap_or_default().to_owned();
        let log = match log {
            None => None,
            Some(prefix) => {
                let mut file = match prefix == "@default" {
                    false => prefix.to_owned(),
                    true => match std::env::var_os("HOME") {
                        Some(home) => PathBuf::from(home).join("sfdisk").into(),
                        None => return refuse("--move-data: $HOME is not set"),
                    },
                };
                file.push("-");
                file.push(name);
                file.push(".move");
                Some(PathBuf::from(file))
            }
        };
        Ok(Some(Self { node, number, from: old.start, to: p.start, size: old.size, log }))
    }

    /// Tell what is to be moved.
    pub fn show(&self, out: &mut impl Write, no_act: bool) -> Result<()> {
        writeln!(out, "\nData move:{}", if no_act { " (--no-act)" } else { "" })?;
        if let Some(log) = &self.log {
            write!(out, " typescript file: ")?;
            out.write_all(log.as_os_str().as_bytes())?;
            writeln!(out)?
        }
        writeln!(
            out,
            "  start sector: (from/to) {} / {}\n  sectors: {}\n  step size: {STEP} bytes\n",
            self.from, self.to, self.size
        )
    }

    /// Carry the data. Where the two places overlap, no step may write what a later one
    /// is to read, so a move to a higher place begins at the end.
    pub fn carry(&self, f: &mut File) -> Result<()> {
        self.steps(f).map_err(|e| {
            let node = String::from_utf8_lossy(&self.node);
            Error::other(format!("{node}: failed to move data: {}", bu_diag::file_error(&e)))
        })
    }

    fn steps(&self, f: &mut File) -> Result<()> {
        let [from, to, size] = [self.from, self.to, self.size].map(|n| n as u64 * 512);
        let step = STEP as u64;
        let mut log = match &self.log {
            None => None,
            Some(path) => Some(File::create(path).map_err(|e| {
                let why = bu_diag::file_error(&e);
                Error::other(format!("cannot open {}: {why}", path.display()))
            })?),
        };
        if let Some(log) = &mut log {
            write!(
                log,
                "# sfdisk: Wonderland {}\n# Partition: {}\n# Operation: move data\n# Sector size: 512\n\
                 # Original start offset (sectors/bytes): {}/{from}\n# New start offset (sectors/bytes): {}/{to}\n\
                 # Area size (sectors/bytes): {}/{size}\n# Step size (sectors/bytes): {}/{STEP}\n# Steps: {}\n#\n\
                 # <step>: <from> <to> (step offsets in bytes)\n",
                env!("CARGO_PKG_VERSION"),
                self.number,
                self.from,
                self.to,
                self.size,
                STEP / 512,
                size.div_ceil(step),
            )?;
        }
        let mut data = vec![0; STEP];
        let count = size.div_ceil(step);
        for n in 0..count {
            // Counted from the start, or back from the end.
            let done = n * step;
            let bytes = step.min(size - done);
            let at = if to > from { size - done - bytes } else { done };
            if let Some(log) = &mut log {
                writeln!(log, "{:05}: {:>12} {:>12}", n + 1, from + at, to + at)?;
            }
            let data = &mut data[..bytes as usize];
            f.seek(SeekFrom::Start(from + at))?;
            f.read_exact(data)?;
            f.seek(SeekFrom::Start(to + at))?;
            f.write_all(data)?;
        }
        f.sync_all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_that_overlaps_its_new_place_arrives_whole() {
        let name = std::env::temp_dir().join(format!("sfdisk-shift-{}", std::process::id()));
        let open = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&name);
        let mut f = open.unwrap();
        std::fs::remove_file(&name).unwrap();
        // Three steps and a part of one, in sectors.
        let size = 7 * STEP / 1024;
        let data: Vec<u8> = (0..size * 512).map(|i| (i * 31 + i / 512) as u8).collect();
        f.seek(SeekFrom::Start(512 * 100)).unwrap();
        f.write_all(&data).unwrap();
        for (from, to) in [(100, 101), (101, 2500), (2500, 2499), (2499, 7)] {
            Move { node: Vec::new(), number: 1, from, to, size, log: None }.carry(&mut f).unwrap();
            let mut now = vec![0; data.len()];
            f.seek(SeekFrom::Start(512 * to as u64)).unwrap();
            f.read_exact(&mut now).unwrap();
            assert!(now == data, "{from} to {to}");
        }
    }
}
