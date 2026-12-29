//! What the two sides know before the list of files: the options in the server's arguments, the
//! protocol, the server's flags, the kinds of sums and of compression, and the seed.
use crate::wire::{Reader, Result, Source};

/// The bits of the server's flags (protocol 30 and up). A letter in the client's -e asks for some of them.
pub mod can {
    /// `i`: the list comes in parts.
    pub const PARTS: u32 = 0x01;
    /// The server can set the times of symbolic links. The server that we recorded always says so.
    pub const LINK_TIMES: u32 = 0x02;
    /// Always set by the server that we recorded. We know nothing that it changes.
    pub const FOUR: u32 = 0x04;
    /// `f`: an error while a list is built is told in the list.
    pub const SAFE_LIST: u32 = 0x08;
    /// `x`: the item of a hard link has a list of extended attributes too.
    pub const LINK_XATTRS: u32 = 0x10;
    /// `C`: the MD5 of a block takes the seed ahead of the data, also if no name of a sum was agreed on.
    pub const SEED_FIRST: u32 = 0x20;
    /// `I`: we know nothing that it changes.
    pub const FORTY: u32 = 0x40;
    /// `v`: flags are numbers of varying length, and the names of the sums and of the compression are agreed on.
    pub const NAMES: u32 = 0x80;
    /// `u`: the name of ID 0 is sent.
    pub const ID0: u32 = 0x100;
}

/// The bits of the number that a batch file begins with: the options that have to be the same when it is read.
pub mod batch {
    pub const RECURSIVE: u32 = 0x01;
    pub const OWNER: u32 = 0x02;
    pub const GROUP: u32 = 0x04;
    pub const LINKS: u32 = 0x08;
    pub const DEVICES: u32 = 0x10;
    pub const HARD_LINKS: u32 = 0x20;
    pub const CHECKSUM: u32 = 0x40;
    /// Folders are taken, by -d or by -r.
    pub const DIRS: u32 = 0x80;
    pub const COMPRESS: u32 = 0x100;
    pub const ICONV: u32 = 0x200;
    pub const ACLS: u32 = 0x400;
    pub const XATTRS: u32 = 0x800;
    pub const INPLACE: u32 = 0x1000;
    pub const APPEND: u32 = 0x2000;
    pub const VERIFY: u32 = 0x4000;
}

/// The options that change what is sent.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// The server has the files, and the client gets them.
    pub server_sends: bool,
    pub recursive: bool,
    pub links: bool,
    pub devices: bool,
    pub specials: bool,
    pub owner: bool,
    pub group: bool,
    pub hard_links: bool,
    pub checksum: bool,
    pub atimes: bool,
    pub acls: bool,
    pub xattrs: bool,
    pub dry: bool,
    /// --only-write-batch: the client writes the data to a file and does not send it.
    pub only_batch: bool,
    pub compress: bool,
    /// A level turns compression on as well, without the letter for it. For zlib, 0 turns it off.
    pub compress_level: Option<i64>,
    pub delete: bool,
    pub delete_excluded: bool,
    pub prune: bool,
    pub numeric: bool,
    /// Names are converted: the indexes count the entries as they were sent, not in their order.
    pub iconv: bool,
    pub append: bool,
    /// --append-verify: the sum is that of the whole file.
    pub verify: bool,
    /// The names of --files-from cross the wire: from the client, or from the server.
    pub names_in: bool,
    pub names_out: bool,
    pub secluded: bool,
    /// --remove-source-files.
    pub remove_source: bool,
    /// --delete-missing-args: an entry without a mode stands for a name that the sender does not have.
    pub missing: bool,
    pub sum_choice: Option<String>,
    pub compress_choice: Option<String>,
    /// What stands behind the `.` of -e.
    pub letters: Option<String>,
    pub paths: Vec<Vec<u8>>,
}
/// The options whose value is an argument of its own.
const VALUED: [&str; 7] =
    ["files-from", "partial-dir", "compare-dest", "copy-dest", "link-dest", "backup-dir", "temp-dir"];
impl Options {
    /// The arguments of the server, without its name.
    pub fn parse<'a>(args: impl IntoIterator<Item = &'a [u8]>) -> Self {
        let mut o = Self::default();
        let (mut paths, mut value) = (false, false);
        for arg in args {
            if std::mem::take(&mut value) {
                // The value of the option before it.
            } else if paths {
                o.paths.push(arg.to_vec());
            } else if arg == b"." {
                paths = true;
            } else if let Some(name) = arg.strip_prefix(b"--") {
                let name = String::from_utf8_lossy(name);
                value = VALUED.contains(&&*name);
                o.long(&name);
            } else if let Some(letters) = arg.strip_prefix(b"-") {
                o.short(letters);
            }
        }
        o.compress |= o.compress_level.is_some() && o.compress_choice.as_deref() != Some("none");
        o
    }
    fn short(&mut self, letters: &[u8]) {
        for (i, letter) in letters.iter().enumerate() {
            match letter {
                b'r' => self.recursive = true,
                b'l' => self.links = true,
                b'D' => (self.devices, self.specials) = (true, true),
                b'o' => self.owner = true,
                b'g' => self.group = true,
                b'H' => self.hard_links = true,
                b'c' => self.checksum = true,
                b'U' => self.atimes = true,
                b'A' => self.acls = true,
                b'X' => self.xattrs = true,
                b'n' => self.dry = true,
                b'z' => self.compress = true,
                b'm' => self.prune = true,
                b's' => self.secluded = true,
                b'e' => {
                    let rest = String::from_utf8_lossy(&letters[i + 1..]);
                    self.letters = rest.split_once('.').map(|(_, letters)| letters.to_string());
                    return;
                }
                // These take a value.
                b'B' | b'T' | b'@' | b'f' | b'M' => return,
                _ => {}
            }
        }
    }
    fn long(&mut self, name: &str) {
        let (name, value) = match name.split_once('=') {
            Some((name, value)) => (name, Some(value.to_string())),
            None => (name, None),
        };
        match name {
            "sender" => self.server_sends = true,
            "devices" => self.devices = true,
            "specials" => self.specials = true,
            "checksum-choice" => self.sum_choice = value,
            "compress-level" => self.compress_level = value.and_then(|value| value.parse().ok()),
            "compress-choice" => {
                self.compress = value.as_deref() != Some("none");
                self.compress_choice = value;
            }
            "new-compress" => (self.compress, self.compress_choice) = (true, Some("zlibx".into())),
            "old-compress" => (self.compress, self.compress_choice) = (true, Some("zlib".into())),
            "numeric-ids" => self.numeric = true,
            "iconv" => self.iconv = true,
            // Twice for --append-verify.
            "append" => (self.append, self.verify) = (true, self.append),
            "files-from" if value.is_none() => self.names_out = !self.server_sends,
            "files-from" => self.names_in = value.as_deref() == Some("-"),
            "remove-source-files" => self.remove_source = true,
            "only-write-batch" => self.only_batch = true,
            "delete-missing-args" => self.missing = true,
            _ if name.starts_with("delete") => {
                self.delete = true;
                self.delete_excluded |= name == "delete-excluded";
            }
            _ => {}
        }
    }
    /// The options that the first number of a batch file stands for. It has what a server would send.
    pub fn of_batch(bits: u32) -> Self {
        let has = |bit: u32| bits & bit != 0;
        Self {
            server_sends: true,
            recursive: has(batch::RECURSIVE),
            links: has(batch::LINKS),
            devices: has(batch::DEVICES),
            specials: has(batch::DEVICES),
            owner: has(batch::OWNER),
            group: has(batch::GROUP),
            hard_links: has(batch::HARD_LINKS),
            checksum: has(batch::CHECKSUM),
            acls: has(batch::ACLS),
            xattrs: has(batch::XATTRS),
            compress: has(batch::COMPRESS),
            iconv: has(batch::ICONV),
            append: has(batch::APPEND | batch::VERIFY),
            verify: has(batch::VERIFY),
            ..Self::default()
        }
    }
    /// Whether the client sends filter rules, or an end of rules, ahead of the list.
    pub fn filters(&self, protocol: i32) -> bool {
        self.server_sends || self.prune || self.delete && (protocol >= 29 || !self.delete_excluded)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sum {
    None,
    /// The MD4 of protocols 27 to 29, whose sum of a whole file takes the seed ahead of the data.
    OldMd4,
    Md4,
    Md5,
    Sha1,
    Xxh64,
    Xxh3,
    Xxh128,
}
impl Sum {
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "none" => Self::None,
            "md4" => Self::Md4,
            "md5" => Self::Md5,
            "sha1" => Self::Sha1,
            "xxh64" | "xxhash" => Self::Xxh64,
            "xxh3" => Self::Xxh3,
            "xxh128" => Self::Xxh128,
            _ => return None,
        })
    }
    /// The bytes of the sum of a whole file.
    pub fn size(self) -> usize {
        match self {
            Self::None => 1,
            Self::Xxh64 | Self::Xxh3 => 8,
            Self::OldMd4 | Self::Md4 | Self::Md5 | Self::Xxh128 => 16,
            Self::Sha1 => 20,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Squeeze {
    None,
    Zlib,
    Zlibx,
    Lz4,
    Zstd,
}
impl Squeeze {
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "none" => Self::None,
            "zlib" => Self::Zlib,
            "zlibx" => Self::Zlibx,
            "lz4" => Self::Lz4,
            "zstd" => Self::Zstd,
            _ => return None,
        })
    }
    /// What is left of it at level 0.
    pub fn at_zero(self) -> Self {
        if matches!(self, Self::Zlib | Self::Zlibx) { Self::None } else { self }
    }
}

/// What both sides agreed on.
#[derive(Debug, Clone)]
pub struct Agreed {
    pub protocol: i32,
    pub can: u32,
    pub seed: i32,
    /// The sum of the data that was sent, and the one of --checksum.
    pub sum: Sum,
    pub list_sum: Sum,
    /// The MD5 of a block takes the seed behind the data.
    pub seed_last: bool,
    pub squeeze: Squeeze,
    pub options: Options,
}
impl Agreed {
    pub fn has(&self, flag: u32) -> bool {
        self.can & flag != 0
    }
}

/// The start of a batch file: its options, the protocol, the server's flags, and the seed.
pub fn batch(r: &mut Reader<'_>) -> Result<Agreed> {
    let options = Options::of_batch(r.int()?.cast_unsigned());
    let protocol = r.int()?;
    if !(20..=40).contains(&protocol) {
        return r.fault(format!("protocol {protocol}"));
    }
    let can = if protocol >= 30 { r.varint()?.cast_unsigned() } else { 0 };
    let sum = if protocol >= 30 { Sum::Md5 } else { Sum::OldMd4 };
    let squeeze = if options.compress { Squeeze::Zlib } else { Squeeze::None };
    let seed_last = can & (can::NAMES | can::SEED_FIRST) == 0;
    Ok(Agreed { protocol, can, seed: r.int()?, sum, list_sum: sum, seed_last, squeeze, options })
}

/// The start of one direction, up to where the frames, or the list, begin.
#[derive(Debug, Clone, Default)]
pub struct Start {
    pub version: i32,
    pub can: Option<u32>,
    pub sums: Option<String>,
    pub squeezes: Option<String>,
    pub seed: Option<i32>,
}

/// `None` if the side ended before it.
fn names(r: &mut Reader<'_>) -> Result<Option<String>> {
    if r.left() == 0 {
        return Ok(None);
    }
    Ok(Some(String::from_utf8_lossy(r.string()?).into_owned()))
}

/// Read the start of both directions. Nothing is agreed on if a side ends before that.
/// A daemon has said both VERSIONS before.
pub fn start(
    o: &Options, client: &mut Reader<'_>, server: &mut Reader<'_>, versions: Option<(i32, i32)>,
) -> Result<(Start, Start, Option<Agreed>)> {
    let (mine, other) = match versions {
        Some(versions) => versions,
        None => (client.int()?, server.int()?),
    };
    let mut c = Start { version: mine, ..Start::default() };
    let mut s = Start { version: other, ..Start::default() };
    let protocol = c.version.min(s.version);
    if !(20..=40).contains(&protocol) {
        return client.fault(format!("protocol {protocol}"));
    }
    let (mut can, mut ended) = (0, server.left() == 0);
    if ended {
        return Ok((c, s, None));
    }
    if protocol >= 30 {
        can = server.varint()?.cast_unsigned();
        s.can = Some(can);
        if can & !0x1ff != 0 {
            return server.fault(format!("the flags {can:03x}"));
        }
        if can & can::NAMES != 0 {
            if o.sum_choice.is_none() {
                (c.sums, s.sums) = (names(client)?, names(server)?);
                ended |= c.sums.is_none() || s.sums.is_none();
            }
            if o.compress && o.compress_choice.is_none() {
                (c.squeezes, s.squeezes) = (names(client)?, names(server)?);
                ended |= c.squeezes.is_none() || s.squeezes.is_none();
            }
        }
    }
    if server.left() > 0 {
        s.seed = Some(server.int()?);
    }
    let Some(seed) = s.seed.filter(|_| !ended) else {
        return Ok((c, s, None));
    };
    // Each side takes the first of its own names that the other has too. The sender's choice is the one
    // that its data shows.
    let common = |client: &Option<String>, server: &Option<String>| -> Option<String> {
        let (client, server) = (client.as_ref()?, server.as_ref()?);
        let (mine, other) = if o.server_sends { (server, client) } else { (client, server) };
        mine.split(' ').find(|name| other.split(' ').any(|word| word == *name)).map(String::from)
    };
    let by_protocol = if protocol >= 30 { Sum::Md5 } else { Sum::OldMd4 };
    let (sum, list_sum) = match &o.sum_choice {
        Some(choice) => {
            let (first, second) = choice.split_once(',').unwrap_or((choice, choice));
            let sum = |name: &str| if name == "auto" { Some(by_protocol) } else { Sum::named(name) };
            match (sum(first), sum(second)) {
                (Some(first), Some(second)) => (first, second),
                _ => return client.fault(format!("the sum {choice}")),
            }
        }
        None => {
            let sum = match common(&c.sums, &s.sums) {
                Some(name) => match Sum::named(&name) {
                    Some(sum) => sum,
                    None => return client.fault(format!("the sum {name}")),
                },
                None => by_protocol,
            };
            (sum, sum)
        }
    };
    let squeeze = match (o.compress, &o.compress_choice) {
        (false, _) => Squeeze::None,
        (true, Some(name)) => Squeeze::named(name).unwrap_or(Squeeze::Zlib),
        (true, None) => common(&c.squeezes, &s.squeezes)
            .and_then(|name| Squeeze::named(&name))
            .unwrap_or(Squeeze::Zlib),
    };
    let squeeze = if o.compress_level == Some(0) { squeeze.at_zero() } else { squeeze };
    let seed_last = o.sum_choice.is_none() && can & (can::NAMES | can::SEED_FIRST) == 0;
    let agreed = Agreed { protocol, can, seed, sum, list_sum, seed_last, squeeze, options: o.clone() };
    Ok((c, s, Some(agreed)))
}
