//! The file that says which fields -c and -C show.
use bu_sys::ScratchFile;
use std::{
    ffi::OsStr,
    fs,
    io::{self, Write},
    path::PathBuf,
};

const TEXT: &str = "\
# Fields for pmap -c and pmap -C.
#
# Take the # away before each field that is to be shown. The address always is. The
# kernel names the fields in /proc/PID/smaps, and one that it does not have is passed over.

[Fields Display]

#Perm
#Offset
#Device
#Inode
#Size
#KernelPageSize
#MMUPageSize
#Rss
#Pss
#Pss_Dirty
#Shared_Clean
#Shared_Dirty
#Private_Clean
#Private_Dirty
#Referenced
#Anonymous
#KSM
#LazyFree
#AnonHugePages
#ShmemPmdMapped
#FilePmdMapped
#Shared_Hugetlb
#Private_Hugetlb
#Swap
#SwapPss
#Locked
#THPeligible
#VmFlags
#Mapping

[Mapping]

# This shows the whole path of each file.
#ShowPath
";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    fields: Vec<String>,
    pub path: bool,
}
impl Config {
    pub fn has(&self, name: &[u8]) -> bool {
        self.fields.iter().any(|field| field.as_bytes() == name)
    }

    /// What comes before a line that is wrong counts, and that line is named.
    pub fn parse(text: &str) -> (Self, Option<String>) {
        let mut config = Self::default();
        let mut section = "";
        for (line, number) in text.lines().zip(1..) {
            let line = line.split('#').next().unwrap_or_default().trim_ascii();
            let wrong = |what| Some(format!("line {number} of the configuration file: {what}"));
            if line.starts_with('[') {
                section = match line {
                    "[Fields Display]" | "[Mapping]" => line,
                    _ => return (config, wrong("unknown section")),
                };
            } else if line.contains(|c: char| c.is_ascii_whitespace()) {
                return (config, wrong("expected one word"));
            } else if !line.is_empty() {
                match section {
                    "" => return (config, wrong("expected a section")),
                    "[Mapping]" => config.path |= line == "ShowPath",
                    _ => config.fields.push(line.to_owned()),
                }
            }
        }
        (config, None)
    }
}

/// The path of a file, and its name in messages.
fn path(file: Option<&OsStr>) -> io::Result<(PathBuf, String)> {
    if let Some(file) = file {
        return Ok((file.into(), bu_diag::option_value(file).to_string()));
    }
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty());
    let home = home.ok_or_else(|| io::Error::other("HOME is not set"))?;
    Ok((PathBuf::from(home).join(".pmaprc"), "~/.pmaprc".into()))
}

pub fn read(file: Option<&OsStr>) -> io::Result<(Config, Option<String>)> {
    let (path, name) = path(file)?;
    let text = fs::read(path).map_err(|e| bu_diag::labeled(format!("cannot read {name}"), e))?;
    Ok(Config::parse(&String::from_utf8_lossy(&text)))
}

/// Write a file with every field, and return its name. One that is there stays, and one
/// that did not become whole goes.
pub fn create(file: Option<&OsStr>) -> io::Result<String> {
    let (path, name) = path(file)?;
    let file = ScratchFile::create_with_mode(path, 0o666);
    let done = file.and_then(|(new, mut file)| {
        file.write_all(TEXT.as_bytes())?;
        new.keep()
    });
    done.map_err(|e| bu_diag::labeled(format!("cannot write {name}"), e))?;
    Ok(name)
}
