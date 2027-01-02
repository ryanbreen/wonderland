use super::{Backup, Overwrite};
use std::{ffi::OsStr, io};

const UPDATE: bu_choice::Choices = &[&["all"], &["none"], &["none-fail"], &["older"]];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Update {
    #[default]
    All,
    Older,
    None,
    NoneFail,
}

/// What cp, mv, ln, and install do with a file that is there already, from all of
/// their options about that together. The rules are what Debian 13's do with
/// every sequence of up to three of these options:
///
/// - The last of --force, --interactive, and --no-clobber counts. Only mv and ln pass
///   their --force on, because cp's leaves the other two as they are.
/// - The last --update counts, wherever it stands among the others.
/// - --no-clobber comes before --update, and --update=none and none-fail come before
///   --interactive.
/// - -b and a bare --backup keep the kind of backup that an earlier option chose.
#[derive(Default)]
pub struct Replacing<'a> {
    last: Overwrite,
    update: Update,
    backup: bool,
    kind: Option<&'a OsStr>,
    suffix: Option<&'a OsStr>,
}

impl<'a> Replacing<'a> {
    pub fn force(&mut self) {
        self.last = Overwrite::Replace
    }
    pub fn interactive(&mut self) {
        self.last = Overwrite::Interactive
    }
    pub fn no_clobber(&mut self) {
        self.last = Overwrite::NoClobber
    }
    /// Err has the message for a word that is none of the choices.
    pub fn update(&mut self, when: Option<&str>) -> Result<(), bu_messages::Message> {
        self.update = match bu_choice::choose("--update", when.unwrap_or("older"), UPDATE)? {
            "all" => Update::All,
            "none" => Update::None,
            "none-fail" => Update::NoneFail,
            _ => Update::Older,
        };
        Ok(())
    }
    pub fn backup(&mut self, kind: Option<&'a OsStr>) {
        self.backup = true;
        self.kind = kind.or(self.kind)
    }
    pub fn suffix(&mut self, suffix: Option<&'a OsStr>) {
        self.backup = true;
        self.suffix = suffix
    }

    pub fn overwrite(&self) -> Overwrite {
        match (self.last, self.update) {
            (Overwrite::NoClobber, _) | (_, Update::None) => Overwrite::NoClobber,
            (_, Update::NoneFail) => Overwrite::Refuse,
            (last, _) => last,
        }
    }
    /// Whether only an older file gives way.
    pub fn older(&self) -> bool {
        self.update == Update::Older
    }
    /// Whether an option asked for backups, even if for none of them.
    pub fn backs_up(&self) -> bool {
        self.backup
    }
    pub fn backups(&self) -> io::Result<Backup> {
        match self.backup {
            true => Backup::from_env(self.kind, self.suffix),
            false => Ok(Backup::None),
        }
    }
}
