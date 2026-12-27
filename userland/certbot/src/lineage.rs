//! A certificate with all its versions: the files in archive/NAME, the links to the
//! newest ones in live/NAME, and the settings in renewal/NAME.conf.
//!
//! A new version is complete in the archive before any link leads to it. Then the links
//! change all at once, so that whoever reads live/NAME finds a certificate and the key
//! that goes with it, wherever a run is cut off.
use crate::cert::Certificate;
use crate::conf::{Conf, FOLDERS, OPTIONS};
use crate::files::{self, Folders};
use crate::{clock, talk::shown, talk::Talk, Failure};
use bu_cipher::private::Private;
use std::io;
use std::os::unix::fs::{fchown, symlink, MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

pub const KINDS: [&str; 4] = ["cert", "privkey", "chain", "fullchain"];
const README: &str = "README";

pub struct Lineage {
    pub name: String,
    pub conf: Conf,
    pub conf_path: PathBuf,
    /// live/NAME and archive/NAME, as the settings say.
    pub live: PathBuf,
    archive: PathBuf,
}

/// A new version, as the server and we made it.
pub struct Fresh<'a> {
    pub cert: &'a str,
    pub chain: &'a str,
    /// None keeps the key of the last version.
    pub key: Option<&'a str>,
}

/// Why a lineage cannot be used, in the words of the original where it has some.
type Broken = String;

/// The settings of all certificates, in the order of their names.
pub fn all(folders: &Folders) -> Result<Vec<PathBuf>, Failure> {
    let folder = folders.config.join("renewal");
    let entries = match std::fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(Failure::io(&shown(&folder), &error)),
    };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|own| own == "conf"))
        .filter(|path| {
            path.file_name()
                .is_some_and(|own| own.as_encoded_bytes()[0] != b'.')
        })
        .collect();
    found.sort();
    Ok(found)
}
pub fn conf_path(folders: &Folders, name: &str) -> PathBuf {
    folders.config.join("renewal").join(format!("{name}.conf"))
}
/// The lineage with this name, or what the original says if there is none.
pub fn named(folders: &Folders, name: &str) -> Result<Lineage, Failure> {
    let path = conf_path(folders, name);
    if !path.exists() {
        return Err(Failure::Plain(format!(
            "No certificate found with name {name} (expected {}).",
            shown(&path)
        )));
    }
    Lineage::open(&path).map_err(|reason| {
        let path = shown(&path);
        Failure::Plain(format!(
            "Renewal configuration file {path} is broken.\nThe error was: {reason}"
        ))
    })
}

impl Lineage {
    pub fn open(path: &Path) -> Result<Self, Broken> {
        let name = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let bytes = files::read(path).map_err(|error| bu_sys::errno::reason(&error))?;
        let conf = String::from_utf8(bytes)
            .ok()
            .and_then(|text| Conf::parse(&text).ok());
        let conf = conf.ok_or_else(|| format!("error parsing {}", shown(path)))?;
        let place = |key: &str| {
            let own = conf
                .get(&[], key)
                .and_then(|item| item.text())
                .map(PathBuf::from);
            own.filter(|path| path.parent().is_some()).ok_or_else(|| {
                format!(
                    "renewal config file {} is missing a required file reference",
                    shown(path)
                )
            })
        };
        let mut folders = Vec::new();
        for kind in KINDS {
            folders.push((place(kind)?, kind));
        }
        for (link, _) in &folders {
            let own = std::fs::symlink_metadata(link);
            if !own.is_ok_and(|own| own.is_symlink()) {
                return Err(format!("expected {} to be a symlink", shown(link)));
            }
            if !link.exists() {
                let to = target(link).map(|to| plain(&to)).unwrap_or_default();
                let (to, link) = (shown(&to), shown(link));
                return Err(format!("target {to} of symlink {link} does not exist"));
            }
        }
        let live = folders[0]
            .0
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        // Everything here takes the four from one folder.
        if folders
            .iter()
            .any(|(link, kind)| *link != live.join(format!("{kind}.pem")))
        {
            return Err("its files are not together in one folder".into());
        }
        let archive = match conf.get(&[], "archive_dir").and_then(|item| item.text()) {
            Some(path) => PathBuf::from(path),
            None => target(&folders[0].0)
                .and_then(|path| Some(path.parent()?.to_path_buf()))
                .unwrap_or_default(),
        };
        let own = Self {
            name,
            conf,
            conf_path: path.to_path_buf(),
            live,
            archive,
        };
        // What is done to the archive has to reach the files in use and no others.
        let archive = own.archive.canonicalize().ok();
        for kind in KINDS {
            let folder = target(&own.link(kind)).and_then(|to| to.parent()?.canonicalize().ok());
            if own.linked(kind).is_none() || folder.is_none() || folder != archive {
                let link = shown(&own.link(kind));
                return Err(format!(
                    "target of symlink {link} is not a file of its archive"
                ));
            }
        }
        Ok(own)
    }
    pub fn link(&self, kind: &str) -> PathBuf {
        self.live.join(format!("{kind}.pem"))
    }
    /// The version that a link leads to.
    fn linked(&self, kind: &str) -> Option<u32> {
        let name = target(&self.link(kind))?;
        let name = name.file_name()?.to_str()?;
        let number = name.strip_prefix(kind)?.strip_suffix(".pem")?;
        number.parse().ok()
    }
    fn version(&self, kind: &str, number: u32) -> PathBuf {
        self.archive.join(format!("{kind}{number}.pem"))
    }
    /// The highest number that any file of the archive has.
    fn last(&self) -> io::Result<u32> {
        let mut last = 0;
        for entry in std::fs::read_dir(&self.archive)? {
            let name = entry?.file_name();
            let name = name.to_string_lossy();
            let numbers = KINDS.iter().filter_map(|kind| {
                name.strip_prefix(kind)?
                    .strip_suffix(".pem")?
                    .parse::<u32>()
                    .ok()
            });
            last = numbers.fold(last, u32::max);
        }
        Ok(last)
    }

    /// Lead all links to the newest version that is complete, if they are of several. A
    /// run of the original that is cut off can leave them so.
    pub fn heal(&self, talk: &Talk) -> Result<(), Failure> {
        let numbers = KINDS.map(|kind| self.linked(kind));
        let whole = |number: &u32| {
            KINDS
                .iter()
                .all(|kind| self.version(kind, *number).is_file())
        };
        if numbers.iter().all(|number| *number == numbers[0])
            && numbers[0].is_some_and(|n| whole(&n))
        {
            return Ok(());
        }
        let trouble = |error: io::Error| Failure::io(&shown(&self.archive), &error);
        let newest = (1..=self.last().map_err(trouble)?).rev().find(whole);
        let Some(newest) = newest else {
            return Err(Failure::Plain(format!(
                "{}: no version is complete",
                shown(&self.archive)
            )));
        };
        talk.info(&format!(
            "Leading the links of {} to version {newest}",
            self.name
        ));
        self.lead(newest)
            .map_err(|error| Failure::io(&shown(&self.live), &error))
    }

    pub fn certificate(&self) -> Result<Certificate, Broken> {
        let path = self.link("cert");
        let bytes = files::read(&path)
            .map_err(|error| format!("{}: {}", shown(&path), bu_sys::errno::reason(&error)))?;
        Certificate::first(&bytes).ok_or_else(|| format!("{}: not a certificate", shown(&path)))
    }
    pub fn key(&self) -> Result<(String, Private), Failure> {
        let path = self.link("privkey");
        let text = files::read(&path).map_err(|error| Failure::io(&shown(&path), &error))?;
        let key = Private::read(&text, &mut || None).ok();
        let wrong = || {
            Failure::Plain(format!(
                "{}: not a private key that certbot can use",
                shown(&path)
            ))
        };
        Ok((
            String::from_utf8(text).map_err(|_| wrong())?,
            key.ok_or_else(wrong)?,
        ))
    }
    /// An option that the last renewal had.
    pub fn option(&self, key: &str) -> Option<&str> {
        self.conf.get(OPTIONS, key)?.text()
    }

    /// Whether to renew: soon enough before the end, which is 30 days or what the settings
    /// say, or once a third of its life is left, or half of a life of at most 10 days.
    pub fn due(&self, certificate: &Certificate) -> bool {
        let now = clock::now();
        let left = certificate.ends - now;
        let whole = certificate.ends - certificate.begins;
        let own = self
            .conf
            .get(&[], "renew_before_expiry")
            .and_then(|item| item.text());
        // Words that say no time ask for none.
        let before = clock::after(now, own.unwrap_or("30 days")).unwrap_or(now);
        let part = if whole <= 10 * 86400 {
            whole / 2
        } else {
            whole / 3
        };
        // Part of this second is over already.
        certificate.ends <= before || left <= part
    }
    pub fn renews_itself(&self) -> bool {
        let own = self.option("autorenew").unwrap_or("True");
        !matches!(
            own.to_ascii_lowercase().as_str(),
            "false" | "no" | "off" | "0"
        )
    }

    /// Where the next folder with the links is made. A run that is cut off can leave it.
    fn spare(&self) -> PathBuf {
        let name = self.live.file_name().unwrap_or_default().to_string_lossy();
        self.live.with_file_name(format!(".{name}.new"))
    }
    /// Lead all links to a version, in one step where the system can. The folder is the same
    /// one afterwards, as a container or a service can have it mounted.
    fn lead(&self, number: u32) -> io::Result<()> {
        let own = std::fs::symlink_metadata(&self.live)?;
        // Another folder with the links takes the place of this one. Only if this one has
        // nothing else in it, as that would go with it.
        let known = |entry: io::Result<std::fs::DirEntry>| {
            let name = entry?.file_name();
            let link = KINDS
                .iter()
                .any(|kind| name.to_str() == Some(&format!("{kind}.pem")));
            Ok::<_, io::Error>(link || name == README)
        };
        let mut plain = own.is_dir();
        for entry in std::fs::read_dir(&self.live)? {
            plain &= known(entry)?;
        }
        let from = self.live.canonicalize()?;
        let to = self.archive.canonicalize()?;
        if plain {
            let new = self.spare();
            // One that a run left when it was cut off has either the new links or the old.
            let _ = std::fs::remove_dir_all(&new);
            std::fs::create_dir(&new)?;
            let filled = self
                .fill(&new, &from, &to, number, &own)
                .and_then(|()| bu_sys::storage::exchange(&new, &self.live));
            // The new folder stands in for the old one until that has the new links too.
            if filled.is_ok() {
                let above = self.live.parent().unwrap_or(&self.live);
                files::sync(above)?;
                let back = self.change(&new, &from, &to, number);
                // If that fails, the new folder stays, as it is as good.
                if back.is_ok() && bu_sys::storage::exchange(&new, &self.live).is_ok() {
                    files::sync(above)?;
                }
            }
            let _ = std::fs::remove_dir_all(&new);
            match filled {
                Ok(()) => return Ok(()),
                Err(error)
                    if !matches!(
                        error.kind(),
                        io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput
                    ) =>
                {
                    return Err(error)
                }
                Err(_) => {}
            }
        }
        self.change(&self.live, &from, &to, number)
    }
    /// Change the links in a folder, one after another.
    fn change(&self, folder: &Path, from: &Path, to: &Path, number: u32) -> io::Result<()> {
        for kind in KINDS {
            let new = folder.join(format!(".{kind}.pem.new"));
            let _ = std::fs::remove_file(&new);
            link(relative(from, to).join(format!("{kind}{number}.pem")), &new)?;
            std::fs::rename(&new, folder.join(format!("{kind}.pem")))?;
        }
        files::sync(folder)
    }
    /// Put the links and the other file into a folder that is like the old one.
    fn fill(
        &self,
        new: &Path,
        from: &Path,
        to: &Path,
        number: u32,
        old: &std::fs::Metadata,
    ) -> io::Result<()> {
        for kind in KINDS {
            link(
                relative(from, to).join(format!("{kind}{number}.pem")),
                &new.join(format!("{kind}.pem")),
            )?;
        }
        let readme = self.live.join(README);
        if readme.exists() {
            std::fs::copy(&readme, new.join(README))?;
        }
        let folder = std::fs::File::open(new)?;
        folder.set_permissions(old.permissions())?;
        let _ = fchown(&folder, Some(old.uid()), Some(old.gid()));
        bu_sys::sync_file(&folder, false).or(Ok(()))
    }

    /// Keep a new version and lead the links to it.
    pub fn add(&self, fresh: &Fresh) -> io::Result<()> {
        let number = self.last()? + 1;
        let key = self.link("privkey");
        let old = std::fs::metadata(&key)?;
        let same;
        let text = match fresh.key {
            Some(text) => text.as_bytes(),
            None => {
                same = files::read(&key)?;
                &same
            }
        };
        self.write(number, fresh, text, Some(&old))?;
        self.lead(number)
    }
    /// Write the four files of a version. None of them stays if one cannot be written.
    fn write(
        &self,
        number: u32,
        fresh: &Fresh,
        key: &[u8],
        old: Option<&std::fs::Metadata>,
    ) -> io::Result<()> {
        let whole = format!("{}{}", fresh.cert, fresh.chain);
        let parts = [
            ("cert", fresh.cert.as_bytes(), 0o644),
            ("privkey", key, 0o600),
            ("chain", fresh.chain.as_bytes(), 0o644),
            ("fullchain", whole.as_bytes(), 0o644),
        ];
        let written = || {
            for (kind, bytes, mode) in parts {
                let file = files::write_new(&self.version(kind, number), bytes, mode)?;
                if let Some(old) = old.filter(|_| kind == "privkey") {
                    // A group that could read the last key can read this one, but nobody
                    // who is not in a group.
                    if fchown(&file, None, Some(old.gid())).is_ok() {
                        file.set_permissions(std::fs::Permissions::from_mode(
                            0o600 | old.mode() & 0o070,
                        ))?;
                    }
                }
            }
            files::sync(&self.archive)
        };
        written().inspect_err(|_| {
            for kind in KINDS {
                let _ = std::fs::remove_file(self.version(kind, number));
            }
        })
    }
    pub fn save_conf(&self) -> io::Result<()> {
        files::replace(&self.conf_path, self.conf.text().as_bytes(), 0o644)
    }

    /// Make a lineage for a first certificate. Its settings come last, as without them
    /// there is no lineage. If another one has the name, a number goes after it.
    pub fn create(
        folders: &Folders,
        name: &str,
        fresh: &Fresh,
        settings: impl FnOnce(&mut Conf),
    ) -> io::Result<Self> {
        for (part, mode) in [("archive", 0o700), ("live", 0o700), ("renewal", 0o755)] {
            files::make(&folders.config.join(part), mode)?;
        }
        let readme = folders.config.join("live").join(README);
        if !readme.exists() {
            files::write_new(&readme, ABOUT_LIVE.as_bytes(), 0o644)?;
        }
        let mut number = 0;
        let own = loop {
            let own = match number {
                0 => name.to_string(),
                _ => format!("{name}-{number:04}"),
            };
            let paths = [
                folders.config.join("live").join(&own),
                folders.config.join("archive").join(&own),
                conf_path(folders, &own),
            ];
            if paths
                .iter()
                .all(|path| std::fs::symlink_metadata(path).is_err())
            {
                break own;
            }
            number += 1;
        };
        let mut lineage = Self {
            conf_path: conf_path(folders, &own),
            live: folders.config.join("live").join(&own),
            archive: folders.config.join("archive").join(&own),
            name: own,
            conf: Conf::default(),
        };
        let made = lineage.begin(fresh, settings);
        if made.is_err() {
            // Nothing there was anybody else's.
            let _ = std::fs::remove_dir_all(&lineage.live);
            let _ = std::fs::remove_dir_all(&lineage.archive);
        }
        made.map(|()| lineage)
    }
    fn begin(&mut self, fresh: &Fresh, settings: impl FnOnce(&mut Conf)) -> io::Result<()> {
        files::make(&self.archive, 0o755)?;
        self.write(1, fresh, fresh.key.unwrap_or_default().as_bytes(), None)?;
        files::make(&self.live, 0o755)?;
        let to = PathBuf::from("../../archive").join(&self.name);
        for kind in KINDS {
            link(to.join(format!("{kind}1.pem")), &self.link(kind))?;
        }
        files::write_new(&self.live.join(README), ABOUT_FILES.as_bytes(), 0o644)?;
        files::sync(&self.live)?;
        let conf = &mut self.conf;
        conf.comment("# renew_before_expiry = 30 days");
        conf.set(&[], "version", VERSION.into());
        conf.set(&[], "archive_dir", shown(&self.archive).as_str().into());
        for kind in KINDS {
            conf.set(
                &[],
                kind,
                shown(&self.live.join(format!("{kind}.pem")))
                    .as_str()
                    .into(),
            );
        }
        conf.comment("");
        conf.comment("# Options used in the renewal process");
        settings(conf);
        files::replace(&self.conf_path, self.conf.text().as_bytes(), 0o644)
    }

    /// The names with their folders.
    pub fn folders(&self) -> Vec<(String, String)> {
        let own = self.conf.all(FOLDERS).into_iter();
        own.filter_map(|(name, item)| Some((name.to_string(), item.text()?.to_string())))
            .collect()
    }
}

/// Delete a certificate with the files that certbot made for it. The settings go first, so
/// that a run that is cut off leaves no lineage that has lost a part. The result are the
/// folders that stay, because they have other files or because another certificate uses them.
pub fn delete(folders: &Folders, name: &str) -> Result<Vec<PathBuf>, Failure> {
    let path = conf_path(folders, name);
    let trouble = |error: io::Error| Failure::io(&format!("the files of {name}"), &error);
    let own = match Lineage::open(&path) {
        Ok(own) => vec![own.spare(), own.live, own.archive],
        // Settings that say nothing good about the rest go with the usual folders.
        Err(_) => ["live", "archive"]
            .map(|part| folders.config.join(part).join(name))
            .into(),
    };
    let mut used = Vec::new();
    for other in all(folders)?.iter().filter(|other| **other != path) {
        if let Ok(other) = Lineage::open(other) {
            used.extend([other.live, other.archive].map(|own| own.canonicalize().ok()));
        }
    }
    std::fs::remove_file(&path).map_err(trouble)?;
    let mut stay = Vec::new();
    for folder in own {
        let place = folder.canonicalize().ok();
        if place.is_none() {
            continue;
        }
        if used.contains(&place) || !clear(&folder).map_err(trouble)? {
            stay.push(folder);
        }
    }
    Ok(stay)
}
/// Delete what certbot made in a folder of a certificate, and the folder if nothing else is
/// in it. Whether it is gone.
fn clear(folder: &Path) -> io::Result<bool> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // cert.pem, cert12.pem, or .cert.pem.new.
        let ours = |kind: &&str| {
            let rest = name
                .strip_prefix(kind)
                .and_then(|rest| rest.strip_suffix(".pem"));
            rest.is_some_and(|rest| rest.bytes().all(|b| b.is_ascii_digit()))
                || *name == format!(".{kind}.pem.new")
        };
        if (name == README || KINDS.iter().any(ours)) && !entry.file_type()?.is_dir() {
            std::fs::remove_file(entry.path())?;
        }
    }
    let gone = if folder.is_symlink() {
        std::fs::remove_file(folder)
    } else {
        std::fs::remove_dir(folder)
    };
    match gone {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => Ok(false),
        Err(error) => Err(error),
    }
}

/// The version of the original whose settings these are, so that it reads them.
pub const VERSION: &str = "4.0.0";

fn target(link: &Path) -> Option<PathBuf> {
    let to = std::fs::read_link(link).ok()?;
    Some(link.parent()?.join(to))
}
/// Make a link. On systems that give links a mode, it is that of every link on the others.
fn link(to: PathBuf, path: &Path) -> io::Result<()> {
    let mask = bu_sys::replace_umask(0);
    let made = symlink(to, path);
    bu_sys::replace_umask(mask);
    made
}
/// A path from the root, without its parts "..".
fn plain(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in std::path::absolute(path)
        .as_deref()
        .unwrap_or(path)
        .components()
    {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}
/// The way from one folder to another.
fn relative(from: &Path, to: &Path) -> PathBuf {
    let (from, to) = (&plain(from), &plain(to));
    let same = from
        .components()
        .zip(to.components())
        .take_while(|(a, b)| a == b)
        .count();
    let mut out: PathBuf = from.components().skip(same).map(|_| "..").collect();
    out.extend(to.components().skip(same));
    out
}

const ABOUT_LIVE: &str = "\
Each folder here belongs to one certificate, and is made and changed by certbot.

NAME/privkey.pem    the private key. Keep it secret.
NAME/fullchain.pem  the certificate with those above it, which most servers want.
NAME/chain.pem      only those above it, for a server that wants them on their own.
NAME/cert.pem       only the certificate. A server that has no more than this does not
                    work with all browsers.

They are links into the folder archive. Give your server these names, and leave the
files where they are: after each renewal the links lead to the new ones. Do not rename,
move, or edit anything here. \"certbot certificates\" lists what there is, and \"certbot
delete\" takes a certificate away.
";
const ABOUT_FILES: &str = "\
certbot made this folder for one certificate, and replaces what is in it at each renewal.

privkey.pem    the private key. Keep it secret.
fullchain.pem  the certificate with those above it, which most servers want.
chain.pem      only those above it, for a server that wants them on their own.
cert.pem       only the certificate.

Give your server these names. Do not rename, move, or edit the files. After a renewal,
a server has to read them again: see --deploy-hook in the manual page of certbot.
";

#[test]
fn the_way_between_folders() {
    let way = |from: &str, to: &str| relative(Path::new(from), Path::new(to));
    assert_eq!(
        way("/c/live/a", "/c/archive/a"),
        Path::new("../../archive/a")
    );
    assert_eq!(way("/a", "/b/c"), Path::new("../b/c"));
}
