//! The folder that names start from, which a window or a tab page can have for itself: Vim's
//! reference manual, :cd, :lcd, and :tcd.
use super::{
    coming::{facts, Coming},
    commands::trimmed,
    value::Value,
    Editor, Result, MODIFIED,
};
use std::{
    ffi::OsStr,
    io::Write,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

/// A folder of a window's own, or of a page's, and the one before it, for the argument -.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Folder {
    own: Option<PathBuf>,
    before: Option<PathBuf>,
}

/// What has the folder that a command goes to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Reach {
    All,
    Page,
    Window,
}

impl Reach {
    /// What events call it.
    fn name(self) -> &'static str {
        match self {
            Self::All => "global",
            Self::Page => "tabpage",
            Self::Window => "window",
        }
    }
}

impl Folder {
    pub(crate) fn own(&self) -> Option<&PathBuf> {
        self.own.as_ref()
    }
}

impl Editor {
    pub(crate) fn go_to_folder(
        &mut self,
        reach: Reach,
        args: &[u8],
        force: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        if !force && self.buffer.modified() && !self.name.starts_with(b"/") {
            return Err(MODIFIED);
        }
        let path = match trimmed(args) {
            b"" => std::env::var_os("HOME").ok_or("HOME is unset")?,
            b"-" => {
                let before = match reach {
                    Reach::All => &self.last_folder,
                    Reach::Page => &self.page_folder.before,
                    Reach::Window => &self.folder.before,
                };
                let before = before.clone().ok_or("No previous directory")?;
                before.into_os_string()
            }
            path => OsStr::from_bytes(&self.filename(path)?).to_owned(),
        };
        let before = std::env::current_dir().ok();
        let whole = std::path::absolute(&path).ok();
        let changes = whole.is_some() && whole != before && Path::new(&path).is_dir();
        let tells = changes && (self.awaits("DirChangedPre") || self.awaits("DirChanged"));
        if let Some(whole) = whole.filter(|_| tells) {
            let folder = Value::Text(whole.as_os_str().as_bytes().to_vec());
            let coming = Coming {
                event: "DirChangedPre",
                file: whole.as_os_str().as_bytes().to_vec(),
                about: Some(reach.name().into()),
                number: self.number,
                values: vec![facts([("directory", folder)])],
            };
            self.run_coming(out)?;
            self.run_with(&coming, out)?;
        }
        self.enter_folder(reach, &path, force)?;
        let here = std::env::current_dir().ok();
        if let Some(here) = here {
            if tells {
                self.tell_of(Coming {
                    event: "DirChanged",
                    file: here.as_os_str().as_bytes().to_vec(),
                    about: Some(reach.name().into()),
                    number: self.number,
                    values: Vec::new(),
                });
            }
            if self.ask {
                self.note = here.display().to_string();
            }
        }
        Ok(())
    }
    pub(crate) fn enter_folder(&mut self, reach: Reach, path: &OsStr, force: bool) -> Result<()> {
        let before = std::env::current_dir().ok();
        // LOCPATH can be relative to the directory of the start.
        bu_nls::own_places();
        self.change_folder(path, force)?;
        let here = std::env::current_dir().ok();
        if reach != Reach::All && self.common_folder.is_none() {
            self.common_folder.clone_from(&before);
        }
        self.folder.own = None;
        match reach {
            Reach::All => {
                self.page_folder.own = None;
                self.last_folder = before;
                self.common_folder.clone_from(&here);
            }
            Reach::Page => {
                self.page_folder.before = before;
                self.page_folder.own.clone_from(&here);
            }
            Reach::Window => {
                self.folder.before = before;
                self.folder.own.clone_from(&here);
            }
        }
        Ok(())
    }
    /// The folder of the windows that have none of their own.
    pub(crate) fn shared_folder(&self) -> Option<PathBuf> {
        let common = self.common_folder.clone();
        common.or_else(|| std::env::current_dir().ok())
    }
    /// Whether the window has a folder of its own, or else its page has one.
    pub(crate) fn folder_reach(&self) -> Option<Reach> {
        match (&self.folder.own, &self.page_folder.own) {
            (Some(_), _) => Some(Reach::Window),
            (_, Some(_)) => Some(Reach::Page),
            _ => None,
        }
    }

    /// Go to the folder of the window that is entered, or of its page.
    pub fn settle_folder(&mut self) {
        let own = self.folder.own.as_ref().or(self.page_folder.own.as_ref());
        let folder = match own {
            None if self.flag("autochdir") => return,
            own => own.or(self.common_folder.as_ref()).cloned(),
        };
        let folder = folder.filter(|folder| std::env::current_dir().ok().as_ref() != Some(folder));
        if let Some(folder) = folder {
            // A folder that is gone stays where it is not.
            let _ = self.change_folder(folder.as_os_str(), true);
        }
    }
}
