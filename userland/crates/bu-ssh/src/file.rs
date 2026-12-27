//! The file of a private key, and what opens it when a passphrase locks it.
use super::{
    derive::Maker,
    host::kind,
    key::{Key, Shut},
    Sealed,
};
use std::{
    fmt,
    fs::Metadata,
    os::unix::fs::{MetadataExt, PermissionsExt},
};

const BAR: &str = "@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@";
/// What to say about a key of the user that others can read, or None for one that they cannot.
pub fn open_to_others(status: &Metadata, name: &str) -> Option<[String; 6]> {
    if status.uid() != bu_sys::user_ids().0 || status.mode() & 0o77 == 0 {
        return None;
    }
    let mode = status.permissions().mode() & 0o777;
    Some(
        [
            BAR,
            "@         WARNING: UNPROTECTED PRIVATE KEY FILE!          @",
            BAR,
            &format!("Permissions {mode:04o} for '{name}' are too open."),
            "It is required that your private key files are NOT accessible by others.",
            "This private key will be ignored.",
        ]
        .map(str::to_owned),
    )
}

/// Why a file gives no key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stuck {
    /// It has no key of a known form.
    Form,
    /// It needs a passphrase, or another one.
    Passphrase,
    /// It cannot be opened here, whatever the passphrase is.
    Never(String),
}
impl fmt::Display for Stuck {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Form => "invalid format",
            Self::Passphrase => "incorrect passphrase supplied to decrypt private key",
            Self::Never(why) => why,
        })
    }
}

/// The text of a file, which does not stay in memory after this.
pub struct File {
    text: Vec<u8>,
    sealed: Option<Sealed>,
    maker: Option<Maker>,
}
impl Drop for File {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.text);
    }
}
impl File {
    pub fn new(text: Vec<u8>) -> Self {
        Self {
            sealed: Sealed::read(&text),
            text,
            maker: None,
        }
    }
    /// The key of a file that nothing locks.
    pub fn key(&self) -> Result<Key, Stuck> {
        Key::read(&self.text, None).map_err(|why| match (why, &self.sealed) {
            (Shut::Form, _) => Stuck::Form,
            (Shut::Locked, _) => Stuck::Passphrase,
            (Shut::Sealed, Some(sealed)) if kind(sealed.public()).is_some() => Stuck::Passphrase,
            (Shut::Sealed, None) => {
                Stuck::Never("it is encrypted in a way that is not supported".into())
            }
            (Shut::Kind | Shut::Sealed, _) => {
                Stuck::Never("the key is of a kind that is not supported".into())
            }
        })
    }
    /// Find what the passphrase needs, before anyone types one.
    pub fn ready(&mut self) -> Result<(), Stuck> {
        if let (Some(sealed), None) = (&self.sealed, &self.maker) {
            self.maker = Some(Maker::new(sealed.wants()).map_err(Stuck::Never)?);
        }
        Ok(())
    }
    /// Open it with a passphrase, once it is ready for one.
    pub fn open(&self, password: &[u8]) -> Result<Key, Stuck> {
        let (Some(sealed), Some(maker)) = (&self.sealed, &self.maker) else {
            return Key::read(&self.text, Some(password)).map_err(|_| Stuck::Passphrase);
        };
        if password.is_empty() {
            // No key of this form was ever locked with that.
            return Err(Stuck::Passphrase);
        }
        let mut made = maker.make(sealed.wants(), password).map_err(Stuck::Never)?;
        let key = sealed.open(&made);
        bu_sys::wipe(&mut made);
        key.map_err(|_| Stuck::Passphrase)
    }
}
