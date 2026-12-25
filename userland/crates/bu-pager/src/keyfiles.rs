//! Where key bindings come from: the files that lesskey(1) and less(1) name,
//! and the options that give one more.
use super::{layout::printable, options::Options, secure::Feature};
use std::{
    env,
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

type Text = Vec<u8>;

/// An environment variable that says something.
fn named(name: &str) -> Option<OsString> {
    env::var_os(name).filter(|value| !value.is_empty())
}

/// The file that a variable names, or the first one of the usual places.
fn first(variable: &str, places: Vec<PathBuf>) -> Option<(PathBuf, Vec<u8>)> {
    let places = match env::var_os(variable) {
        Some(path) => vec![path.into()],
        None => places,
    };
    places.into_iter().find_map(|path| {
        let text = path.is_file().then(|| std::fs::read(&path).ok())??;
        Some((path, text))
    })
}

impl Options {
    /// Read the system's bindings and then the user's, which go before them.
    pub(super) fn standard_keys(&mut self) -> Vec<Text> {
        let mut faults = Vec::new();
        let system = |name: &str| {
            let folders = ["/usr/local/etc", "/etc"];
            folders.map(|folder| Path::new(folder).join(name)).to_vec()
        };
        let source = first("LESSKEYIN_SYSTEM", system("syslesskey"));
        self.one_of(source, "LESSKEY_SYSTEM", system("sysless"), &mut faults);
        self.keys.is_system();

        let home = named("HOME").map(PathBuf::from);
        let at_home = |name: &str| home.iter().map(|home| home.join(name)).collect::<Vec<_>>();
        let mut places = Vec::new();
        places.extend(named("XDG_CONFIG_HOME").map(|folder| Path::new(&folder).join("lesskey")));
        places.extend(at_home(".config/lesskey"));
        places.extend(at_home(".lesskey"));
        let source = first("LESSKEYIN", places);
        self.one_of(source, "LESSKEY", at_home(".less"), &mut faults);

        if let Some(text) = named("LESSKEY_CONTENT") {
            if let Err(what) = self.load_keys(b"lesskey-content", text.as_bytes(), true) {
                faults.push(what)
            }
        }
        faults
    }

    /// Take the bindings of a source file, or of a compiled one if there is none.
    fn one_of(
        &mut self,
        source: Option<(PathBuf, Vec<u8>)>,
        variable: &str,
        compiled: Vec<PathBuf>,
        faults: &mut Vec<Text>,
    ) {
        if let Some((path, text)) = source {
            let name = path.as_os_str().as_bytes();
            faults.extend(self.load_keys(name, &text, false).err());
        } else if let Some((_, bytes)) = first(variable, compiled) {
            // A file of some other kind is no bindings.
            if let Ok(entries) = lesskey::decode(&bytes) {
                self.keys.load(entries)
            }
        }
    }

    fn load_keys(&mut self, name: &[u8], text: &[u8], inline: bool) -> Result<(), Text> {
        let mut source = text.to_vec();
        if inline {
            let mut slash = false;
            for c in &mut source {
                if !slash && *c == b';' {
                    *c = b'\n'
                }
                slash = !slash && *c == b'\\';
            }
        }
        // A file with an error in it changes no key.
        let faults = match lesskey::parse(&source) {
            Ok(entries) => {
                self.keys.load(entries);
                return Ok(());
            }
            Err(faults) => faults,
        };
        let name = printable(name);
        let lines = faults.iter().map(|lesskey::Fault { line, what }| {
            let place = format!(": line {line}: ");
            [
                name.as_slice(),
                place.as_bytes(),
                printable(what).as_slice(),
            ]
            .concat()
        });
        Err(lines.collect::<Vec<_>>().join(b"\n".as_slice()))
    }
    pub(super) fn key_file(&mut self, v: &[u8]) -> Result<(), Text> {
        let refused = || {
            [
                b"Cannot use lesskey file \"",
                printable(v).as_slice(),
                b"\"",
            ]
            .concat()
        };
        if self.closed.has(Feature::Lesskey) {
            return Err(refused());
        }
        let bytes = std::fs::read(OsStr::from_bytes(v)).map_err(|_| refused())?;
        self.keys
            .load(lesskey::decode(&bytes).map_err(|_| refused())?);
        Ok(())
    }
    pub(super) fn key_source(&mut self, v: &[u8]) -> Result<(), Text> {
        let refused = || {
            [
                b"Cannot use lesskey source file \"",
                printable(v).as_slice(),
                b"\"",
            ]
            .concat()
        };
        if self.closed.has(Feature::Lesskey) {
            return Err(refused());
        }
        let text = std::fs::read(OsStr::from_bytes(v)).map_err(|_| refused())?;
        self.load_keys(v, &text, false)
            .map_err(|e| [e.as_slice(), b"\n", &refused()].concat())
    }
    pub(super) fn key_content(&mut self, v: &[u8]) -> Result<(), Text> {
        let refused = b"Error in lesskey content".as_slice();
        if self.closed.has(Feature::Lesskey) {
            return Err(refused.to_vec());
        }
        self.load_keys(b"lesskey-content", v, true)
            .map_err(|e| [e.as_slice(), b"\n", refused].concat())
    }
}
