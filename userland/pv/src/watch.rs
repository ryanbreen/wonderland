//! -d: how far another process is in the files it has open, from /proc.
use crate::{
    display::{Layout, Reading},
    options::{Options, Watch},
};
use std::{
    fs,
    io::{self, Seek, SeekFrom, Write},
    os::unix::fs::FileTypeExt,
    path::PathBuf,
    time::Instant,
};

struct Target {
    name: Vec<u8>,
    link: PathBuf,
    /// What the descriptor led to at the start.
    file: PathBuf,
    info: PathBuf,
    total: Option<u64>,
    position: u64,
}

impl Target {
    fn new(pid: u32, fd: u32, alone: bool) -> Result<Self, String> {
        let link = PathBuf::from(format!("/proc/{pid}/fd/{fd}"));
        let info = PathBuf::from(format!("/proc/{pid}/fdinfo/{fd}"));
        let at = |e: io::Error| format!("pid {pid}: fd {fd}: {}", bu_diag::file_error(&e));
        let file = fs::read_link(&link).map_err(at)?;
        let kind = fs::metadata(&link).map_err(at)?.file_type();
        if !kind.is_file() && !kind.is_block_device() {
            let file = file.display();
            return Err(format!(
                "pid {pid}: fd {fd}: {file}: not a regular file or block device"
            ));
        }
        let base = file.file_name().unwrap_or(file.as_os_str());
        let mut target = Self {
            name: if alone {
                Vec::new()
            } else {
                [format!("{fd}:").as_bytes(), base.as_encoded_bytes()].concat()
            },
            link,
            file,
            info,
            total: None,
            position: 0,
        };
        let (position, reads) = target
            .read()
            .ok_or_else(|| format!("pid {pid}: fd {fd}: its position cannot be read"))?;
        target.position = position;
        // What is being written has no size to go by.
        target.total = reads.then(|| target.size()).flatten().filter(|&n| n > 0);
        Ok(target)
    }

    fn size(&self) -> Option<u64> {
        let meta = fs::metadata(&self.link).ok()?;
        if meta.is_file() {
            return Some(meta.len());
        }
        fs::File::open(&self.link).ok()?.seek(SeekFrom::End(0)).ok()
    }

    /// The position, and whether the file is open for reading only. None
    /// once the descriptor is closed or leads elsewhere.
    fn read(&self) -> Option<(u64, bool)> {
        if fs::read_link(&self.link).ok()? != self.file {
            return None;
        }
        let text = fs::read_to_string(&self.info).ok()?;
        let field = |name: &str| {
            let line = text.lines().find_map(|line| line.strip_prefix(name));
            line.map(str::trim)
        };
        let position = field("pos:")?.parse().ok()?;
        let flags = u32::from_str_radix(field("flags:")?, 8).ok()?;
        Some((position, flags & 3 == 0))
    }
}

pub fn run(o: &Options, layout: &Layout, show: bool) -> Result<u8, String> {
    let mut targets = Vec::new();
    for watch in &o.watch {
        match watch {
            Watch::One(pid, fd) => {
                exists(*pid)?;
                targets.push(Target::new(*pid, *fd, o.watch.len() == 1)?);
            }
            Watch::All(pid) => {
                exists(*pid)?;
                let list = fs::read_dir(format!("/proc/{pid}/fd"))
                    .map_err(|e| format!("pid {pid}: {}", bu_diag::file_error(&e)))?;
                let mut fds: Vec<u32> = list
                    .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
                    .collect();
                fds.sort_unstable();
                targets.extend(
                    fds.iter()
                        .filter_map(|fd| Target::new(*pid, *fd, false).ok()),
                );
            }
        }
    }
    let start = Instant::now();
    let origin: Vec<u64> = targets.iter().map(|t| t.position).collect();
    let mut last = start;
    let mut steps = 0;
    let mut error = bu_sys::messages();
    loop {
        std::thread::sleep(o.interval);
        let mut lines = Vec::new();
        let interval = last.elapsed().as_secs_f64();
        last = Instant::now();
        steps += 1;
        let mut open = false;
        for (target, origin) in targets.iter_mut().zip(&origin) {
            let read = target.read();
            open |= read.is_some();
            let position = read.map_or(target.position, |(position, _)| position);
            let moved = position.saturating_sub(target.position);
            target.position = position;
            let elapsed = start.elapsed();
            let average = position.saturating_sub(*origin) as f64 / elapsed.as_secs_f64();
            let name = if target.name.is_empty() {
                o.name.as_deref()
            } else {
                Some(&target.name[..])
            };
            let reading = Reading {
                name,
                done: read.is_none(),
                moved: position,
                total: target.total,
                elapsed,
                rate: moved as f64 / interval,
                average,
                steps,
                ..Reading::default()
            };
            let mut line = if o.numeric {
                layout.numbers(&reading).into_bytes()
            } else {
                layout.line(&reading)
            };
            line.extend_from_slice(if o.numeric { b"\n" } else { b"\x1b[K\n" });
            lines.extend(line);
        }
        if show && open {
            if !o.numeric && steps > 1 {
                // Go back over the lines drawn before.
                lines.splice(0..0, format!("\x1b[{}A", targets.len()).into_bytes());
            }
            let _ = error.write_all(&lines);
        }
        if !open {
            return Ok(0);
        }
    }
}

fn exists(pid: u32) -> Result<(), String> {
    if !fs::exists("/proc/self/fdinfo").unwrap_or(false) {
        return Err("-d: this system does not show the positions of open files".into());
    }
    if fs::exists(format!("/proc/{pid}")).unwrap_or(false) {
        return Ok(());
    }
    Err(format!("pid {pid}: No such process"))
}
