//! How the functions are read, as -A and -O choose it (pcilib(7)).
use crate::{lookup, read};
use std::{
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq)]
pub enum Method {
    Kernel,
    /// A file, as -F has it.
    Dump,
}

pub struct Access {
    pub method: Method,
    pub source: read::Source,
    dump: Option<PathBuf>,
    /// The domain of the names on the network.
    pub domain: String,
    /// The file of the names that were found there, with ~ for the home folder.
    kept: String,
}

impl Access {
    pub fn new(root: &Path) -> Self {
        let kept = match env::var("XDG_CACHE_HOME") {
            Ok(folder) if !folder.is_empty() => format!("{folder}/pci-ids"),
            _ => "~/.cache/pci-ids".into(),
        };
        Self {
            method: Method::Kernel,
            source: read::Source {
                method: read::Method::Any,
                root: root.to_owned(),
                proc: root.join("proc/bus/pci"),
                sys: root.join("sys/bus/pci"),
                map: None,
            },
            dump: None,
            domain: lookup::DOMAIN.into(),
            kept,
        }
    }

    /// The file that holds the functions, unless the kernel lists them.
    pub fn file(&self) -> Option<&Path> {
        self.dump.as_deref().filter(|_| self.method == Method::Dump)
    }

    pub fn kept(&self) -> Option<PathBuf> {
        match self.kept.strip_prefix("~/") {
            Some(rest) => {
                let home = env::var_os("HOME").filter(|home| !home.is_empty())?;
                Some(Path::new(&home).join(rest))
            }
            None => Some(self.kept.clone().into()).filter(|_| !self.kept.is_empty()),
        }
    }

    pub fn dump(&mut self, file: &OsStr) -> Result<(), String> {
        (self.method, self.dump) = (Method::Dump, Some(file.into()));
        Ok(())
    }

    pub fn way(&mut self, name: &str) -> Result<(), String> {
        self.method = Method::Kernel;
        match name {
            "linux-proc" => self.source.method = read::Method::Proc,
            "linux-sysfs" => self.source.method = read::Method::Sys,
            "dump" => self.method = Method::Dump,
            "intel-conf1" | "intel-conf2" | "mmio-conf1" | "mmio-conf1-ext" | "ecam" => {
                return Err(format!(
                    "{name} reads the registers past the kernel, which this lspci never does"
                ));
            }
            _ => return Err(format!("{name}: No such way to read, see -A help")),
        }
        Ok(())
    }

    pub fn set(&mut self, text: &str) -> Result<(), String> {
        let Some((name, value)) = text.split_once('=') else {
            return Err(format!("{text}: Not of the form NAME=VALUE"));
        };
        match name {
            "dump.name" => self.dump = Some(value.into()),
            // The hardware database of udev is never read, so this asks for nothing.
            "hwdb.disable" => {}
            "net.cache_name" => self.kept = value.into(),
            "net.domain" => self.domain = value.into(),
            "proc.path" => self.source.proc = value.into(),
            "sysfs.path" => self.source.sys = value.into(),
            _ => return Err(format!("{name}: No such parameter, see -O help")),
        }
        Ok(())
    }

    pub fn help(&self, ways: bool) -> String {
        if ways {
            return "Ways to read the functions:
  linux-sysfs  the files of the kernel in /sys/bus/pci
  linux-proc   the files of the kernel in /proc/bus/pci
  dump         a file that -F or -O dump.name= names
Without -A, it is /proc/bus/pci with what /sys/bus/pci adds.
"
            .into();
        }
        let dump = self.dump.as_deref().unwrap_or(Path::new(""));
        format!(
            "Parameters, and what they are now:
  dump.name       the file that -A dump reads ({})
  hwdb.disable    accepted: names never come from the database of udev (1)
  net.cache_name  the file that keeps the names from the network ({})
  net.domain      the domain to ask for names in ({})
  proc.path       the folder that -A linux-proc reads ({})
  sysfs.path      the folder that -A linux-sysfs reads ({})
",
            dump.display(),
            self.kept,
            self.domain,
            self.source.proc.display(),
            self.source.sys.display()
        )
    }
}
