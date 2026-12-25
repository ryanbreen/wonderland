//! --train and its relatives: read samples, and write the dictionary.
use crate::options::{refuse, Options, Output, Refusal};
use bu_sys::ScratchFile;
use bu_zstd::{learned, train, Training, SMALLEST};
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions, Permissions},
    io::{self, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, PermissionsExt},
    },
    path::PathBuf,
};

/// The start of a file that serves as its sample without -B.
const SAMPLE: usize = 128 << 10;
/// The most sample data to load without -M.
const LOADED: u64 = 2 << 30;

pub fn run(o: &Options, t: &Training) -> Result<u8, Refusal> {
    let size = if o.job == 0 { SAMPLE } else { o.job };
    let most = if o.memory == 0 { LOADED } else { o.memory };
    let mut left = most;
    let mut samples: Vec<Vec<u8>> = Vec::new();
    let mut inputs = Vec::new();
    for file in &o.files {
        // Only a regular file is a sample.
        let Some(meta) = fs::metadata(file).ok().filter(|m| m.is_file()) else {
            continue;
        };
        inputs.push((meta.dev(), meta.ino()));
        let mut read = || {
            let mut open = File::open(file)?;
            loop {
                let mut sample = Vec::new();
                let most = left.min(size as u64);
                let n = Read::take(&mut open, most).read_to_end(&mut sample)?;
                left -= n as u64;
                if n != 0 {
                    samples.push(sample);
                }
                // Without -B, the rest of a long file is not used.
                if n < size || o.job == 0 {
                    return Ok(());
                }
            }
        };
        read().map_err(|e: io::Error| {
            let reason = format!(": {}\n", bu_diag::file_error(&e));
            refuse(1, [b"zstd: ", file.as_bytes(), reason.as_bytes()].concat())
        })?;
    }
    if left == 0 && o.display >= 1 {
        bu_sys::eprintln!("zstd: reached the memory limit; training on the first {most} bytes");
    }
    let say = |text: &str| {
        if o.display >= 2 {
            bu_sys::eprintln!("{text}");
        }
    };
    if samples.len() < 5 {
        say("!  Warning : nb of samples too low for proper processing ! ");
        say("!  Please provide _one file per sample_. ");
        say("!  Alternatively, split files into fixed-size blocks representative of samples, with -B# ");
        return Err(refuse(14, "Error 14 : nb of samples too low\n"));
    }
    if (most - left) / 8 < t.size as u64 {
        say("!  Warning : data size of samples too small for target dictionary size ");
        say("!  Samples should be about 100x larger than target dictionary size ");
    }
    let failed = |why: &str| refuse(1, format!("dictionary training failed : {why} \n"));
    if t.size < SMALLEST {
        return Err(failed(&format!(
            "the dictionary needs at least {SMALLEST} bytes"
        )));
    }
    let valid = t.split <= 100
        && t.k.is_none_or(|k| k >= t.d.unwrap_or(6))
        && t.d.is_none_or(|d| (4..=16).contains(&d))
        && (1..=31).contains(&t.table)
        && (1..=10).contains(&t.stride);
    if !valid {
        return Err(failed("Parameter is out of bound"));
    }
    let samples: Vec<&[u8]> = samples.iter().map(|s| &s[..]).collect();
    let source = learned(&samples, t);
    if o.display >= 1 && source < t.size.saturating_mul(10) {
        let ratio = source as f64 / t.size as f64;
        bu_sys::eprintln!(
            "WARNING: The maximum dictionary size {} is too large compared to the source size \
             {source}! size(source)/size(dictionary) = {ratio:.6}, but it should be >= 10! This may \
             lead to a subpar dictionary! We recommend training on sources at least 10x, and \
             preferably 100x the size of the dictionary! ",
            t.size
        );
    }
    let made = train(&samples, t).map_err(|e| failed(&bu_diag::file_error(&e)))?;
    let made = made.ok_or_else(|| failed("the segments are larger than the dictionary"))?;
    if t.k.is_none() || t.d.is_none() {
        say(&format!(
            "k={}\nd={}\nsteps={}\nsplit={}",
            made.k, made.d, t.steps, t.split
        ));
    }
    let name = match &o.output {
        Output::File(path) => path.as_os_str(),
        Output::Stdout => OsStr::new("/*stdout*\\"),
        Output::Beside => OsStr::new("dictionary"),
    };
    let unmade = |e: io::Error| {
        let reason = format!(": {}\n", bu_diag::file_error(&e));
        let head = b"Error 3 : cannot write ";
        refuse(3, [head, name.as_bytes(), reason.as_bytes()].concat())
    };
    if matches!(o.output, Output::Stdout) {
        io::stdout().write_all(&made.data).map_err(unmade)?;
    } else if !place(name, &made.data, &inputs).map_err(unmade)? {
        let text = b" is a sample; not overwritten\n";
        return Err(refuse(1, [b"zstd: ", name.as_bytes(), text].concat()));
    }
    if o.display >= 2 {
        let head = format!("Save dictionary of size {} into file ", made.data.len());
        let _ = io::stderr().write_all(&[head.as_bytes(), name.as_bytes(), b" \n"].concat());
    }
    Ok(0)
}

/// Write a dictionary under a temporary name, and then give it its own. An older
/// one stays whole until then, since files can depend on it. False means that
/// the name leads to one of the samples.
fn place(name: &OsStr, data: &[u8], samples: &[(u64, u64)]) -> io::Result<bool> {
    let mut path = PathBuf::from(name);
    let mut mode = None;
    match OpenOptions::new().write(true).open(name) {
        Ok(mut old) => {
            let m = old.metadata()?;
            if samples.contains(&(m.dev(), m.ino())) {
                return Ok(false);
            }
            // A device or a pipe takes the data itself.
            if !m.is_file() {
                return old.write_all(data).map(|()| true);
            }
            path = fs::canonicalize(name)?;
            mode = Some(m.mode() & 0o777);
        }
        // A link that leads to no file yet stays, and its target is made.
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            path = crate::landing(&path);
        }
        Err(e) => return Err(e),
    }
    let temp = path.with_file_name(format!(".zstd-{}", std::process::id()));
    let (guard, mut file) = ScratchFile::create_with_mode(temp, mode.unwrap_or(0o666))?;
    let own = file.metadata()?;
    // The cleanup would remove a dictionary that has the temporary name.
    if fs::symlink_metadata(&path).is_ok_and(|m| (m.dev(), m.ino()) == (own.dev(), own.ino())) {
        return Err(io::Error::other("reserved temporary path"));
    }
    file.write_all(data)?;
    if let Some(mode) = mode {
        file.set_permissions(Permissions::from_mode(mode))?;
    }
    file.sync_all()?;
    fs::rename(guard.path(), &path)?;
    Ok(true)
}
