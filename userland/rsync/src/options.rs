//! The options of the command line, as the user, or a client, gives them.
use crate::{
    guest, ids, info,
    debug::{self, Debug},
    info::Info,
    modes::Modes,
    rules,
    say::{Quit, Shown, REFUSED},
    time,
};

/// How a run ends before it begins: with a text and a status.
pub type Result<T> = std::result::Result<T, Quit>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Delete {
    #[default]
    No,
    /// --delete without a time.
    Some,
    Before,
    During,
    Delay,
    After,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Other {
    Compare,
    Copy,
    Link,
}
impl Other {
    pub fn name(self) -> &'static str {
        match self {
            Self::Compare => "--compare-dest",
            Self::Copy => "--copy-dest",
            Self::Link => "--link-dest",
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Errors {
    #[default]
    Plain,
    /// All that is said goes to standard error at once.
    All,
    /// All goes to the client.
    Client,
}
/// Where the names of --files-from are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Names {
    Here(Vec<u8>),
    /// A file at the server. Without a host it is on the server that the command names.
    There(Vec<u8>, Vec<u8>),
}

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub server: bool,
    pub sender: bool,
    pub verbose: u8,
    pub quiet: bool,
    pub info: Info,
    pub debug: Debug,
    pub errors: Errors,
    pub progress: bool,
    pub stats: bool,
    pub itemize: u8,
    pub out_format: Option<Vec<u8>>,
    pub log_file: Option<Vec<u8>>,
    pub log_format: Option<Vec<u8>>,
    /// The level of -h: 0 is plain digits, and 1, without any option, puts commas in.
    pub human: Option<u8>,
    pub eight_bit: bool,
    pub list_only: bool,
    /// There is only a source, which is why it lists.
    pub no_dest: bool,
    pub outbuf: Option<u8>,

    pub recursive: bool,
    /// By an option of its own, and not by -a.
    pub recursive_alone: bool,
    archive: bool,
    no_recursive: bool,
    pub parts: Option<bool>,
    pub relative: Option<bool>,
    pub no_implied: bool,
    pub dirs: Option<bool>,
    /// The names of --files-from bring it, and not an option.
    pub dirs_by_list: bool,
    pub old_dirs: bool,
    pub links: bool,
    pub copy_links: bool,
    pub copy_unsafe: bool,
    pub safe_links: bool,
    pub munge_links: bool,
    pub copy_dirlinks: bool,
    pub keep_dirlinks: bool,
    pub hard_links: bool,
    pub perms: bool,
    pub executability: bool,
    pub acls: bool,
    pub xattrs: u8,
    pub owner: bool,
    pub group: bool,
    pub devices: bool,
    pub specials: bool,
    pub drop_devices: bool,
    pub copy_devices: bool,
    pub write_devices: bool,
    pub times: bool,
    pub atimes: u8,
    pub open_noatime: bool,
    /// Whether the times of access stay as they are while the files are read.
    pub reads_unseen: bool,
    /// Leave out what cannot be read, and say nothing. Only a daemon's module asks for that.
    pub only_readable: bool,
    /// What such a module does to the modes of what comes, and whether the targets of links that come may not lead
    /// out of it.
    pub incoming: Modes,
    pub tame_links: bool,
    pub omit_dir_times: bool,
    pub omit_link_times: bool,
    pub super_user: Option<bool>,
    pub fake_super: bool,
    pub chmod: Modes,
    pub numeric: bool,
    pub users: Vec<Vec<u8>>,
    pub groups: Vec<Vec<u8>>,
    /// Whether --chown made those two.
    chowns: [bool; 2],
    pub one_system: u8,

    pub dry: bool,
    pub ignore_times: bool,
    pub size_only: bool,
    pub checksum: bool,
    pub window: i64,
    pub update: bool,
    pub existing: bool,
    pub ignore_existing: bool,
    pub max_size: Option<i64>,
    pub min_size: Option<i64>,
    pub ignore_missing: bool,
    pub delete_missing: bool,
    /// Both ends are in this process.
    pub local: bool,
    pub remove_source: bool,
    /// Only what was sent is removed, and not what was there already.
    pub remove_sent: bool,
    pub prune: bool,

    pub delete: Delete,
    pub delete_excluded: bool,
    pub max_delete: Option<i64>,
    pub ignore_errors: bool,
    pub force: bool,
    pub rules: rules::Rules,
    pub cvs: bool,
    pub per_folder: u8,
    pub files_from: Option<Names>,
    /// What is in the file of --files-from, if this side is the client and has it.
    pub listing: Option<std::sync::Arc<[u8]>>,
    pub from0: bool,

    pub whole: Option<bool>,
    pub inplace: bool,
    /// The user of this run asked for that, and not only a batch, which has it for how its data is to be read.
    pub over: bool,
    pub append: u8,
    pub sparse: bool,
    pub preallocate: bool,
    pub partial: bool,
    pub partial_dir: Option<Vec<u8>>,
    pub delay: bool,
    pub temp_dir: Option<Vec<u8>>,
    pub backup: bool,
    pub backup_dir: Option<Vec<u8>>,
    pub suffix: Option<Vec<u8>>,
    pub fuzzy: u8,
    pub other: Option<Other>,
    pub others: Vec<Vec<u8>>,
    pub mkpath: bool,
    pub fsync: bool,
    pub block_size: Option<usize>,

    pub compress: u8,
    /// Whether an option other than the level turned it on, which goes to a server as the letter z.
    pub compress_letter: bool,
    pub compress_choice: Option<String>,
    pub compress_level: Option<i32>,
    pub skip_compress: Option<Vec<u8>>,
    pub sum_choice: Option<String>,
    pub seed: Option<i32>,
    pub protocol: Option<i32>,
    pub bwlimit: Option<u64>,
    pub timeout: u64,
    /// When to stop, in seconds since 1970.
    pub until: Option<i64>,
    pub max_alloc: Option<Vec<u8>>,
    pub max_alloc_given: bool,
    /// The same in bytes. 0 is no limit.
    pub most: u64,

    pub rsh: Option<Vec<u8>>,
    pub rsync_path: Option<Vec<u8>>,
    pub extra: Vec<Vec<u8>>,
    pub secluded: Option<bool>,
    /// 1: the shell of the other side may split the paths. 2: all arguments go as they are.
    pub old_args: u8,
    old_args_given: bool,
    pub trust: bool,
    pub family: u8,
    /// What a client asked for behind the `.` of -e, and --log-format.
    pub letters: Option<String>,
    pub iconv: Option<Vec<u8>>,
    pub convert: Option<crate::convert::Convert>,
    /// No shell has looked at the paths, so this side finds what wildcards stand for.
    pub wild: bool,
    /// What a server was started with, if more comes with --secluded-args.
    pub first: Vec<Vec<u8>>,
    pub help: bool,
    pub version: u8,
    pub paths: Vec<Vec<u8>>,
    /// What only a connection to a daemon uses. The port is 0 for the usual one.
    pub port: u16,
    pub address: Option<Vec<u8>>,
    /// The user, and the group behind a colon, that the copy itself is made as.
    pub copy_as: Option<Vec<u8>>,
    pub sockopts: Option<Vec<u8>>,
    pub contimeout: u64,
    pub password_file: Option<Vec<u8>>,
    pub early_input: Option<Vec<u8>>,
    pub no_motd: bool,

    pub write_batch: Option<Vec<u8>>,
    /// The data go to the batch alone. A server hears of it too, but not of the file.
    pub only_batch: bool,
    pub read_batch: Option<Vec<u8>>,
    /// The client, which is another thread of this program, writes a batch.
    pub batched: bool,
    /// The sender is a daemon.
    pub by_daemon: bool,
    /// These are the arguments of a daemon, which reads them itself.
    pub daemon: bool,
    /// What was wrong first with the options of a daemon's client.
    wrong: Option<Quit>,
    /// The words of the options, for the script beside a batch, with the long name of the first of each.
    pub words: Vec<(&'static str, Vec<Vec<u8>>)>,
}

/// So many folders of --link-dest and the like can be given.
const OTHERS: usize = 20;
/// The most bytes in the name of a batch.
const LONGEST: usize = 256;
/// Where --delay-updates keeps files if there is no --partial-dir.
pub const DELAYED: &[u8] = b".~tmp~";

/// The short options, with the long name of each. A name with `=` takes a value.
const SHORT: &[(u8, &str)] = &[
    (b'a', "archive"), (b'b', "backup"), (b'c', "checksum"), (b'd', "dirs"), (b'e', "rsh="), (b'f', "filter="),
    (b'g', "group"), (b'h', "human-readable"), (b'i', "itemize-changes"), (b'k', "copy-dirlinks"), (b'l', "links"),
    (b'm', "prune-empty-dirs"), (b'n', "dry-run"), (b'o', "owner"), (b'p', "perms"), (b'q', "quiet"),
    (b'r', "recursive"), (b's', "secluded-args"), (b't', "times"), (b'u', "update"), (b'v', "verbose"),
    (b'x', "one-file-system"), (b'y', "fuzzy"), (b'z', "compress"), (b'A', "acls"), (b'B', "block-size="),
    (b'C', "cvs-exclude"), (b'D', "D"), (b'E', "executability"), (b'F', "F"), (b'H', "hard-links"),
    (b'I', "ignore-times"), (b'J', "omit-link-times"), (b'K', "keep-dirlinks"), (b'L', "copy-links"),
    (b'M', "remote-option="), (b'N', "crtimes"), (b'O', "omit-dir-times"), (b'P', "P"), (b'R', "relative"),
    (b'S', "sparse"), (b'T', "temp-dir="), (b'U', "atimes"), (b'V', "version"), (b'W', "whole-file"),
    (b'X', "xattrs"), (b'0', "from0"), (b'4', "ipv4"), (b'6', "ipv6"), (b'8', "8-bit-output"),
    (b'@', "modify-window="),
];
/// The long options that have no short one.
const LONG: &[&str] = &[
    "info=", "debug=", "stderr=", "msgs2stderr", "no-msgs2stderr", "no-motd", "inc-recursive", "i-r", "no-implied-dirs",
    "implied-dirs", "i-d", "backup-dir=", "suffix=", "inplace", "append", "append-verify", "old-dirs", "old-d", "mkpath",
    "copy-unsafe-links", "safe-links", "insecure-links", "confine-root=", "munge-links", "chmod=", "devices",
    "copy-devices", "write-devices", "specials", "drop-D", "open-noatime", "super", "fake-super", "preallocate",
    "checksum-choice=", "cc=", "rsync-path=", "existing", "ignore-non-existing", "ignore-existing",
    "remove-source-files", "remove-sent-files", "del", "delete", "delete-before", "delete-during", "delete-delay",
    "delete-after", "delete-excluded", "ignore-missing-args", "delete-missing-args", "ignore-errors", "force",
    "max-delete=", "max-size=", "min-size=", "max-alloc=", "partial", "partial-dir=", "delay-updates", "numeric-ids",
    "usermap=", "groupmap=", "chown=", "timeout=", "contimeout=", "size-only", "compare-dest=", "copy-dest=",
    "link-dest=", "compress-choice=", "zc=", "compress-level=", "zl=", "compress-threads=", "zt=", "skip-compress=",
    "new-compress", "old-compress", "exclude=", "exclude-from=", "include=", "include-from=", "files-from=", "old-args",
    "protect-args", "trust-sender", "copy-as=", "address=", "port=", "sockopts=", "blocking-io", "outbuf=", "stats",
    "progress", "out-format=", "log-format=", "log-file=", "log-file-format=", "password-file=", "early-input=",
    "list-only", "bwlimit=", "stop-after=", "time-limit=", "stop-at=", "fsync", "write-batch=", "only-write-batch=",
    "read-batch=", "protocol=", "iconv=", "checksum-seed=", "help", "server", "sender", "daemon", "config=", "dparam=",
    "detach", "no-detach", "qsort",
];
/// What --no- can stand ahead of, besides the letter of a short option in this list.
const NEGATED: &[&str] = &[
    "8-bit-output", "acls", "append", "atimes", "backup", "blocking-io", "bwlimit", "checksum", "compress", "contimeout",
    "crtimes", "delay-updates", "devices", "dirs", "drop-D", "force", "from0", "fuzzy", "group", "hard-links",
    "human-readable", "iconv", "ignore-errors", "inc-recursive", "inplace", "insecure-links", "itemize-changes", "links",
    "mkpath", "munge-links", "numeric-ids", "old-args", "omit-dir-times", "omit-link-times", "one-file-system",
    "open-noatime", "owner", "partial", "perms", "progress", "protect-args", "prune-empty-dirs", "recursive", "relative",
    "secluded-args", "sparse", "specials", "super", "timeout", "times", "verbose", "whole-file", "write-devices", "xattrs",
    "i-r", "i-d", "D",
];
const NEGATED_LETTERS: &[u8] = b"vcrRdlHpAXogtUNOJSWxyzs8himW";

fn usage(text: impl Into<String>) -> Quit {
    Quit::usage(text, "main.c(1886)")
}
/// The name of a long option, and whether it takes a value.
fn find(name: &str) -> Option<(&'static str, bool)> {
    let all = SHORT.iter().map(|(_, name)| *name).filter(|name| name.len() > 1).chain(LONG.iter().copied());
    let mut found = all.map(|one| (one.trim_end_matches('='), one.ends_with('=')));
    found.find(|(one, _)| *one == name)
}

/// The long name of the option that WORD names: by its letter, or as it is written behind `--`.
pub fn named(word: &str) -> Option<String> {
    let short = match word.as_bytes() {
        [letter] => SHORT.iter().find(|(short, _)| short == letter).map(|(_, name)| name.trim_end_matches('=')),
        _ => None,
    };
    let negated = || word.strip_prefix("no-").filter(|name| NEGATED.contains(name)).map(|_| word);
    short.or_else(|| find(word).map(|(name, _)| name)).or_else(negated).map(str::to_owned)
}
pub fn letter(name: &str) -> Option<u8> {
    SHORT.iter().find(|(_, long)| long.trim_end_matches('=') == name).map(|(letter, _)| *letter)
}

impl Options {
    /// Read ARGS, which come behind the program's name.
    pub fn read(args: impl Iterator<Item = Vec<u8>>) -> Result<Self> {
        let mut o = Self { most: 1 << 30, ..Self::default() };
        let args: Vec<Vec<u8>> = args.collect();
        let first = args.clone();
        if args.first().is_none_or(|arg| arg != b"--server") {
            o.iconv = std::env::var_os("RSYNC_ICONV").map(std::os::unix::ffi::OsStringExt::into_vec).filter(|name| name != b"-" && !name.is_empty());
        }
        o.take(args.into_iter())?;
        if o.daemon {
            return Ok(o);
        }
        o.settle()?;
        if o.server && o.secluded == Some(true) {
            o.first = first;
        }
        Ok(o)
    }
    /// Read what a daemon's client has sent. The options that it may send are known up to the first one that it may not.
    pub fn read_guest(args: Vec<Vec<u8>>) -> (Self, Result<()>) {
        let mut o = Self { most: 1 << 30, wild: true, ..Self::default() };
        let known = args.first().is_some_and(|arg| arg == b"--server");
        let first = args.clone();
        let result = o.take(args.into_iter()).and_then(|()| o.settle());
        o.server = true;
        if o.secluded == Some(true) {
            o.first = first;
        }
        let result = o.wrong.take().map_or(result, Err).and(if known { Ok(()) } else { Err(usage("rsync: --server: missing option")) });
        let result = result.map_err(|quit| match quit.said.strip_prefix("rsync: ").filter(|_| quit.code == 1) {
            Some(said) => Quit::saying(4, REFUSED, format!("rsync: on remote machine: {said}")),
            None => quit,
        });
        (o, result)
    }
    /// The end of a run, but for a daemon's client: it has to agree with this side on how to speak ahead of all errors,
    /// and that is in the options behind the wrong one.
    fn later(&mut self, result: Result<()>) -> Result<()> {
        match result {
            Err(quit) if guest::get().is_some() => drop(self.wrong.get_or_insert(quit)),
            result => return result,
        }
        Ok(())
    }
    /// Whether to take in the option NAME. One that a client may not send is an error, and only counts if both sides have
    /// to know it to go on.
    fn admits(&mut self, name: &str, sends: bool) -> Result<bool> {
        const AGREED: &[&str] = &[
            "server", "sender", "rsh", "compress", "compress-choice", "zc", "compress-level", "zl", "new-compress", "old-compress",
            "checksum-choice", "cc", "secluded-args",
        ];
        let admitted = guest::admit(name, sends);
        let takes = admitted.is_ok() || AGREED.contains(&name);
        self.later(admitted)?;
        Ok(takes)
    }
    fn take(&mut self, args: impl Iterator<Item = Vec<u8>>) -> Result<()> {
        let args: Vec<_> = args.collect();
        // What it is for a side can stand behind the option.
        let sends = args.iter().any(|arg| arg == b"--sender");
        let mut args = args.into_iter();
        let mut plain = false;
        while let Some(arg) = args.next() {
            if plain || !arg.starts_with(b"-") || arg == b"-" {
                self.paths.push(arg);
                continue;
            }
            if arg == b"--" {
                plain = true;
                self.words.push(("--", vec![arg]));
                continue;
            }
            let result = self.option(arg, &mut args, sends);
            self.later(result)?;
            if self.daemon {
                return Ok(());
            }
        }
        // Alone, -h is --help.
        self.help |= self.human.is_some_and(|n| n == 2) && self.paths.is_empty() && !self.server && !self.any();
        Ok(())
    }
    /// Read the option ARG. Its value can be the next one of ARGS.
    fn option(&mut self, arg: Vec<u8>, args: &mut impl Iterator<Item = Vec<u8>>, sends: bool) -> Result<()> {
        let unknown = || usage(format!("rsync: {}: unknown option", Shown(&arg)));
        if let Some(word) = arg.strip_prefix(b"--") {
            let (name, value) = match word.iter().position(|b| *b == b'=') {
                Some(at) => (&word[..at], Some(word[at + 1..].to_vec())),
                None => (word, None),
            };
            let name = std::str::from_utf8(name).map_err(|_| unknown())?;
            let negated = name.strip_prefix("no-").and_then(|name| match name.as_bytes() {
                [letter] if NEGATED_LETTERS.contains(letter) => {
                    SHORT.iter().find(|(short, _)| short == letter).map(|(_, name)| *name)
                }
                _ => NEGATED.iter().find(|one| **one == name).copied(),
            });
            let (known, takes) = match (find(name), negated) {
                (Some(found), _) => found,
                (None, Some(name)) => (name, false),
                (None, None) => return Err(unknown()),
            };
            if value.is_some() && !takes {
                return Err(usage(format!("rsync: {}: option does not take an argument", Shown(&arg))));
            }
            if find(name).is_none() {
                if self.admits(&format!("no-{known}"), sends)? {
                    self.off(known);
                }
                self.words.push(("", vec![arg]));
                return Ok(());
            }
            let mut words = vec![arg.clone()];
            let value = match (value, takes) {
                (None, true) => {
                    words.extend(args.next());
                    Some(words.get(1).ok_or_else(|| missing(&arg))?.clone())
                }
                (value, _) => value,
            };
            self.words.push((known, words));
            return if self.admits(known, sends)? { self.on(known, value, &arg) } else { Ok(()) };
        }
        let first = self.words.len();
        let letters = &arg[1..];
        for (i, letter) in letters.iter().enumerate() {
            let Some((_, name)) = SHORT.iter().find(|(short, _)| short == letter) else {
                return Err(unknown());
            };
            let takes = self.admits(name.trim_end_matches('='), sends)?;
            if i == 0 {
                self.words.push((name.trim_end_matches('='), vec![arg.clone()]));
            }
            let Some(known) = name.strip_suffix('=') else {
                if takes {
                    let result = self.on(name, None, &arg);
                    self.later(result)?;
                }
                continue;
            };
            let rest = &letters[i + 1..];
            let rest = rest.strip_prefix(b"=").unwrap_or(rest).to_vec();
            let value = match rest.is_empty() && i + 1 == letters.len() {
                true => args.next().ok_or_else(|| missing(&arg))?,
                false => rest.clone(),
            };
            if rest.is_empty() {
                self.words[first].1.push(value.clone());
            }
            return if takes { self.on(known, Some(value), &arg) } else { Ok(()) };
        }
        Ok(())
    }
    /// Whether -h came with another option. Only those are looked at that a person gives with it.
    fn any(&self) -> bool {
        self.recursive || self.verbose > 0 || self.links || self.times || self.perms || self.files_from.is_some()
    }

    fn off(&mut self, name: &str) {
        match name {
            "8-bit-output" => self.eight_bit = false,
            "acls" => self.acls = false,
            "append" => self.append = 0,
            "atimes" => self.atimes = 0,
            "backup" => self.backup = false,
            "bwlimit" => self.bwlimit = None,
            "checksum" => self.checksum = false,
            "compress" => (self.compress, self.compress_choice) = (0, None),
            "contimeout" => self.contimeout = 0,
            "delay-updates" => self.delay = false,
            "devices" => self.devices = false,
            "specials" => self.specials = false,
            "D" => (self.devices, self.specials) = (false, false),
            "dirs" => self.dirs = Some(false),
            "i-d" => self.no_implied = true,
            "drop-D" => self.drop_devices = false,
            "force" => self.force = false,
            "from0" => self.from0 = false,
            "fuzzy" => self.fuzzy = 0,
            "group" => self.group = false,
            "hard-links" => self.hard_links = false,
            "human-readable" => self.human = Some(0),
            "iconv" => self.iconv = None,
            "ignore-errors" => self.ignore_errors = false,
            "inc-recursive" | "i-r" => self.parts = Some(false),
            "inplace" => self.inplace = false,
            "itemize-changes" => self.itemize = 0,
            "links" => self.links = false,
            "mkpath" => self.mkpath = false,
            "munge-links" => self.munge_links = false,
            "numeric-ids" => self.numeric = false,
            "old-args" => (self.old_args, self.old_args_given) = (0, true),
            "omit-dir-times" => self.omit_dir_times = false,
            "omit-link-times" => self.omit_link_times = false,
            "one-file-system" => self.one_system = 0,
            "open-noatime" => self.open_noatime = false,
            "owner" => self.owner = false,
            "partial" => self.partial = false,
            "perms" => self.perms = false,
            "progress" => self.progress = false,
            "protect-args" | "secluded-args" => self.secluded = Some(false),
            "prune-empty-dirs" => self.prune = false,
            "recursive" => (self.recursive, self.recursive_alone, self.archive, self.no_recursive) = (false, false, false, true),
            "relative" => self.relative = Some(false),
            "sparse" => self.sparse = false,
            "super" => self.super_user = Some(false),
            "timeout" => self.timeout = 0,
            "times" => self.times = false,
            "verbose" => self.verbose = 0,
            "whole-file" => self.whole = Some(false),
            "write-devices" => self.write_devices = false,
            "xattrs" => self.xattrs = 0,
            _ => {}
        }
    }
    fn on(&mut self, name: &'static str, value: Option<Vec<u8>>, arg: &[u8]) -> Result<()> {
        let value = value.unwrap_or_default();
        let named = || format!("--{name}={}", Shown(&value));
        let number = || -> Result<i32> {
            let text = std::str::from_utf8(&value).ok();
            let given = if arg.starts_with(b"--") { named() } else { Shown(arg).to_string() };
            let n = text.and_then(|n| n.trim_start().parse::<i128>().ok());
            let n = n.ok_or_else(|| usage(format!("rsync: {given}: invalid numeric value")))?;
            i32::try_from(n).map_err(|_| usage(format!("rsync: {given}: number too large or too small")))
        };
        let size = |unit: f64, least: i64, zero: &str| -> Result<i64> {
            let n = crate::human::size(&value, unit).ok_or_else(|| usage(format!("rsync: {} is invalid", named())))?;
            if n < 0 {
                return Err(usage(format!("rsync: {} is too large", named())));
            }
            if !zero.is_empty() && n != 0 && n < least {
                let least = crate::human::human(least, 3);
                return Err(usage(format!("rsync: {} is too small (min: {least} {zero})", named())));
            }
            Ok(n)
        };
        let text = || String::from_utf8_lossy(&value).into_owned();
        let not_here = |what: &str| usage(format!("rsync: {what} is not supported by this rsync"));
        match name {
            "help" => self.help = true,
            "version" => self.version = self.version.saturating_add(1),
            "server" => self.server = true,
            "sender" => self.sender = true,
            "daemon" | "config" | "dparam" | "detach" | "no-detach" => self.daemon = true,
            "verbose" => self.verbose = self.verbose.saturating_add(1),
            "quiet" => self.quiet = true,
            "info" => {
                let wanted = text();
                if wanted.split(',').any(|word| word.eq_ignore_ascii_case("help")) {
                    return Err(Quit::text(info::HELP));
                }
                self.info.read(&wanted).map_err(|item| {
                    Quit::usage(format!("Unknown --info item: \"{}\"", Shown(item.as_bytes())), "options.c(487)")
                })?;
            }
            "debug" => {
                let wanted = text();
                if wanted.split(',').any(|word| word.eq_ignore_ascii_case("help")) {
                    return Err(Quit::text(&debug::help()));
                }
                self.debug.read(&wanted).map_err(|item| {
                    Quit::usage(format!("Unknown --debug item: \"{}\"", Shown(item.as_bytes())), "options.c(487)")
                })?;
            }
            "stderr" => {
                let mode = text();
                let is = |word: &str| !mode.is_empty() && word.starts_with(&*mode);
                self.errors = match () {
                    () if is("errors") => Errors::Plain,
                    () if is("all") => Errors::All,
                    () if is("client") => Errors::Client,
                    () => {
                        let said = format!("rsync: --stderr mode \"{}\" is not one of errors, all, or client", Shown(&value));
                        return Err(usage(said));
                    }
                };
            }
            "msgs2stderr" => self.errors = Errors::All,
            "no-msgs2stderr" => self.errors = Errors::Client,
            "insecure-links" => crate::trust::INSECURE.store(true, std::sync::atomic::Ordering::Relaxed),
            "no-motd" => self.no_motd = true,
            "blocking-io" | "qsort" => {}
            "confine-root" if !value.starts_with(b"/") => return Err(usage("rsync: --confine-root must be an absolute path")),
            "confine-root" => drop(crate::trust::ROOT.set(value)),
            "checksum" => self.checksum = true,
            "archive" => {
                self.archive = true;
                self.no_recursive = false;
                (self.links, self.perms, self.times, self.group, self.owner) = (true, true, true, true, true);
                (self.devices, self.specials) = (true, true);
            }
            "recursive" => (self.recursive, self.recursive_alone, self.no_recursive) = (true, true, false),
            "inc-recursive" | "i-r" => self.parts = Some(true),
            "relative" => self.relative = Some(true),
            "no-implied-dirs" => self.no_implied = true,
            "implied-dirs" | "i-d" => self.no_implied = false,
            "backup" => self.backup = true,
            "backup-dir" => (self.backup, self.backup_dir) = (true, Some(value)),
            "suffix" => {
                if value.contains(&b'/') {
                    return Err(usage(format!("rsync: --suffix cannot contain slashes: {}", Shown(&value))));
                }
                self.suffix = Some(value);
            }
            "update" => self.update = true,
            "inplace" => self.inplace = true,
            "append" if self.server => self.append = self.append.saturating_add(1),
            "append" => self.append = 1,
            "append-verify" => self.append = 2,
            "dirs" => self.dirs = Some(true),
            "old-dirs" | "old-d" => self.old_dirs = true,
            "mkpath" => self.mkpath = true,
            "links" => self.links = true,
            "copy-links" => self.copy_links = true,
            "copy-unsafe-links" => self.copy_unsafe = true,
            "safe-links" => self.safe_links = true,
            "munge-links" => self.munge_links = true,
            "copy-dirlinks" => self.copy_dirlinks = true,
            "keep-dirlinks" => self.keep_dirlinks = true,
            "hard-links" => self.hard_links = true,
            "perms" => self.perms = true,
            "executability" => self.executability = true,
            "chmod" => {
                if !self.chmod.add(&value) {
                    return Err(usage(format!("rsync: Invalid argument passed to --chmod ({})", Shown(&value))));
                }
            }
            "acls" => (self.acls, self.perms) = (true, true),
            "xattrs" => self.xattrs = self.xattrs.saturating_add(1),
            "owner" => self.owner = true,
            "group" => self.group = true,
            "devices" => self.devices = true,
            "specials" => self.specials = true,
            "D" => (self.devices, self.specials) = (true, true),
            "drop-D" => self.drop_devices = true,
            "copy-devices" => self.copy_devices = true,
            "write-devices" => self.write_devices = true,
            "times" => self.times = true,
            "atimes" => self.atimes = self.atimes.saturating_add(1),
            "open-noatime" => self.open_noatime = true,
            "crtimes" => return Err(usage("rsync: This rsync does not support --crtimes (-N)")),
            "omit-dir-times" => self.omit_dir_times = true,
            "omit-link-times" => self.omit_link_times = true,
            "super" => self.super_user = Some(true),
            "fake-super" => self.fake_super = true,
            "sparse" => self.sparse = true,
            "preallocate" => self.preallocate = true,
            "dry-run" => self.dry = true,
            "whole-file" => self.whole = Some(true),
            "checksum-choice" | "cc" => self.sum_choice = Some(text()).filter(|name| name != "auto"),
            "one-file-system" => self.one_system = self.one_system.saturating_add(1),
            "block-size" => {
                let n = size(1.0, 0, "")?;
                if n > 1 << 17 {
                    return Err(usage(format!("rsync: {} is too large (max: 128.00K)", named())));
                }
                self.block_size = usize::try_from(n).ok().filter(|n| *n > 0);
            }
            "rsh" if self.server => {
                self.letters = text().split_once('.').map(|(_, letters)| letters.to_owned());
            }
            "rsh" => self.rsh = Some(value),
            "rsync-path" => self.rsync_path = Some(value).filter(|path| !path.is_empty()),
            "existing" | "ignore-non-existing" => self.existing = true,
            "ignore-existing" => self.ignore_existing = true,
            "remove-source-files" => (self.remove_source, self.remove_sent) = (true, false),
            "remove-sent-files" => (self.remove_source, self.remove_sent) = (true, true),
            "delete" => self.deletes(Delete::Some)?,
            "del" | "delete-during" => self.deletes(Delete::During)?,
            "delete-before" => self.deletes(Delete::Before)?,
            "delete-delay" => self.deletes(Delete::Delay)?,
            "delete-after" => self.deletes(Delete::After)?,
            "delete-excluded" => {
                self.delete_excluded = true;
                self.deletes(Delete::Some)?;
            }
            "ignore-missing-args" => self.ignore_missing = true,
            "delete-missing-args" => self.delete_missing = true,
            "ignore-errors" => self.ignore_errors = true,
            "force" => self.force = true,
            "max-delete" => self.max_delete = Some(number()?.into()),
            "max-size" => self.max_size = Some(size(1.0, 0, "")?),
            "min-size" => self.min_size = Some(size(1.0, 0, "")?),
            "max-alloc" => {
                // The other side has this limit by itself.
                let most = size(1.0, 1 << 20, "or 0 for unlimited")?.unsigned_abs();
                self.most = most;
                self.max_alloc = (most != 1 << 30).then_some(value);
                self.max_alloc_given = true;
            }
            "partial" => self.partial = true,
            "partial-dir" => self.partial_dir = Some(value),
            "delay-updates" => self.delay = true,
            "prune-empty-dirs" => self.prune = true,
            "numeric-ids" => self.numeric = true,
            "usermap" => self.map(true, value, false)?,
            "groupmap" => self.map(false, value, false)?,
            "chown" => {
                let at = value.iter().position(|b| *b == b':').unwrap_or(value.len());
                let (user, group) = (&value[..at], value.get(at + 1..).unwrap_or_default());
                for (name, users) in [(user, true), (group, false)] {
                    if !name.is_empty() {
                        self.map(users, [b"*:", name].concat(), true)?;
                    }
                }
            }
            "timeout" => self.timeout = number()?.max(0).unsigned_abs().into(),
            "contimeout" => self.contimeout = number()?.max(0).unsigned_abs().into(),
            "ignore-times" => self.ignore_times = true,
            "size-only" => self.size_only = true,
            "modify-window" => self.window = number()?.into(),
            "temp-dir" => self.temp_dir = Some(value),
            "fuzzy" => self.fuzzy = self.fuzzy.saturating_add(1),
            "compare-dest" => self.other(Other::Compare, value)?,
            "copy-dest" => self.other(Other::Copy, value)?,
            "link-dest" => self.other(Other::Link, value)?,
            "compress" => self.compress = self.compress.saturating_add(1),
            "compress-choice" | "zc" => {
                self.compress_choice = Some(text()).filter(|name| name != "auto");
                self.compress = match &*text() {
                    "none" => 0,
                    "auto" => self.compress,
                    _ => 1,
                };
            }
            "new-compress" => (self.compress, self.compress_choice) = (1, Some("zlibx".into())),
            "old-compress" => (self.compress, self.compress_choice) = (1, Some("zlib".into())),
            "compress-level" | "zl" => self.compress_level = Some(number()?),
            "compress-threads" | "zt" => drop(number()?),
            "skip-compress" => self.skip_compress = Some(value),
            "cvs-exclude" => self.cvs = true,
            "filter" => self.rules.add(&value, rules::Way::Filter, self.from0)?,
            "exclude" => self.rules.add(&value, rules::Way::Exclude, self.from0)?,
            "include" => self.rules.add(&value, rules::Way::Include, self.from0)?,
            "exclude-from" => self.rules.file(&value, rules::Way::Exclude, self.from0)?,
            "include-from" => self.rules.file(&value, rules::Way::Include, self.from0)?,
            "F" => {
                self.per_folder = self.per_folder.saturating_add(1);
                match self.per_folder {
                    1 => self.rules.add(b": /.rsync-filter", rules::Way::Filter, false)?,
                    2 => self.rules.add(b"- .rsync-filter", rules::Way::Filter, false)?,
                    _ => {}
                }
            }
            "files-from" => {
                self.files_from = Some(match crate::far::host(&value) {
                    // A server gets the bare name of its own file, or `-` for the client's.
                    _ if self.server => Names::Here(value),
                    Some(crate::far::Place { host, path, .. }) => Names::There(host, path),
                    None => match value.strip_prefix(b":") {
                        Some(path) => Names::There(Vec::new(), path.to_vec()),
                        None => Names::Here(value),
                    },
                });
            }
            "from0" => self.from0 = true,
            "old-args" => (self.old_args, self.old_args_given) = (self.old_args.saturating_add(1), true),
            "secluded-args" | "protect-args" => self.secluded = Some(true),
            "trust-sender" => self.trust = true,
            "copy-as" => self.copy_as = Some(value),
            "address" => self.address = Some(value).filter(|value| !value.is_empty()),
            "port" if value.is_empty() => self.port = 0,
            "port" => {
                let n = u16::try_from(number()?);
                self.port = n.map_err(|_| usage(format!("rsync: {}: number too large or too small", named())))?;
            }
            "sockopts" => self.sockopts = Some(value),
            "early-input" => self.early_input = Some(value),
            "password-file" => self.password_file = Some(value),
            "outbuf" => {
                self.outbuf = match value.first().map(u8::to_ascii_uppercase) {
                    Some(mode @ (b'N' | b'L' | b'B')) => Some(mode),
                    Some(b'U') => Some(b'N'),
                    Some(b'F') => Some(b'B'),
                    _ => return Err(usage("rsync: Invalid --outbuf setting -- specify N, L, or B.")),
                };
            }
            "stats" => self.stats = true,
            "8-bit-output" => self.eight_bit = true,
            "human-readable" => self.human = Some(self.human.unwrap_or(1).saturating_add(1)),
            "progress" => self.progress = true,
            "P" => (self.progress, self.partial) = (true, true),
            "itemize-changes" => self.itemize = self.itemize.saturating_add(1),
            "remote-option" => self.extra.push(value),
            "out-format" | "log-format" => self.out_format = Some(value),
            "log-file" => self.log_file = Some(value),
            "log-file-format" => self.log_format = Some(value),
            "list-only" => self.list_only = true,
            "bwlimit" => {
                let n = size(1024.0, 512, "or 0 for unlimited")?;
                self.bwlimit = Some(n.unsigned_abs().div_ceil(1024)).filter(|n| *n > 0);
            }
            "stop-after" | "time-limit" => {
                // What stands behind the digits does not count.
                let blank = value.iter().take_while(|b| b.is_ascii_whitespace()).count();
                let digits: Vec<u8> = value[blank..].iter().copied().take_while(u8::is_ascii_digit).take(11).collect();
                let minutes = String::from_utf8_lossy(&digits).parse::<i64>().unwrap_or(0);
                if minutes == 0 {
                    return Err(usage(format!("rsync: invalid --stop-after value: {}", Shown(&value))));
                }
                self.until = Some(time::now() + minutes * 60);
            }
            "stop-at" => {
                let now = time::now();
                let Some(until) = std::str::from_utf8(&value).ok().and_then(|text| time::next(text, now)) else {
                    return Err(usage(format!("rsync: invalid --stop-at format: {}", Shown(&value))));
                };
                if until <= now {
                    return Err(usage(format!("rsync: --stop-at time is not in the future: {}", Shown(&value))));
                }
                self.until = Some(until);
            }
            "fsync" => self.fsync = true,
            // A server writes none, whatever it is told.
            "write-batch" | "only-write-batch" if self.server => self.only_batch = name != "write-batch",
            "write-batch" | "only-write-batch" => (self.write_batch, self.only_batch) = (Some(value), name != "write-batch"),
            "read-batch" if self.server => return Err(not_here("--read-batch at a server")),
            "read-batch" => self.read_batch = Some(value),
            "protocol" => self.protocol = Some(number()?),
            "iconv" => self.iconv = Some(value).filter(|name| name != b"-"),
            "checksum-seed" => self.seed = Some(number()?),
            "ipv4" => self.family = 4,
            "ipv6" => self.family = 6,
            _ => return Err(usage(format!("rsync: {}: unknown option", Shown(arg)))),
        }
        Ok(())
    }
    fn deletes(&mut self, when: Delete) -> Result<()> {
        match (self.delete, when) {
            (_, Delete::Some) if self.delete != Delete::No => {}
            (Delete::No | Delete::Some, _) => self.delete = when,
            (now, _) if now == when => {}
            _ => return Err(usage("rsync: You may not combine multiple --delete-WHEN options.")),
        }
        Ok(())
    }
    fn other(&mut self, kind: Other, dir: Vec<u8>) -> Result<()> {
        if let Some(first) = self.other.filter(|first| *first != kind) {
            let (this, first) = (kind.name(), first.name());
            return Err(usage(format!("rsync: ERROR: the {this} option conflicts with the {first} option")));
        }
        if self.others.len() >= OTHERS {
            return Err(usage(format!("rsync: ERROR: at most {OTHERS} {} args may be specified", kind.name())));
        }
        self.other = Some(kind);
        self.others.push(dir);
        Ok(())
    }
    /// Take the map of --usermap or --groupmap, or the part of CHOWN that is for one of them.
    fn map(&mut self, users: bool, spec: Vec<u8>, chown: bool) -> Result<()> {
        let (list, by_chown, what, option, on) = match users {
            true => (&mut self.users, &mut self.chowns[0], "user", "--usermap", &mut self.owner),
            false => (&mut self.groups, &mut self.chowns[1], "group", "--groupmap", &mut self.group),
        };
        if !list.is_empty() {
            return Err(usage(match (*by_chown, chown) {
                (false, false) => format!("rsync: You can only specify {option} once."),
                (true, true) => format!("rsync: You can only specify a {what}-affecting --chown once."),
                (true, false) => format!("rsync: {option} conflicts with prior --chown."),
                (false, true) => format!("rsync: --chown conflicts with prior {option}."),
            }));
        }
        *by_chown = chown;
        *on = true;
        *list = ids::split(&spec);
        Ok(())
    }

    /// What some options say for others.
    fn settle(&mut self) -> Result<()> {
        if self.help || self.version > 0 {
            return Ok(());
        }
        if !self.server {
            // A variable that is not empty hides the next one, whatever it says.
            let set = |name: &str| {
                let value = std::env::var(name).ok().filter(|value| !value.is_empty())?;
                let digits = value.trim_start().split(|c: char| !c.is_ascii_digit()).next().unwrap_or_default().len();
                Some(value.trim_start()[..digits].parse::<u8>().unwrap_or(u8::from(digits > 0)))
            };
            let old = Some(()).filter(|()| !self.old_args_given && self.secluded != Some(true)).and_then(|()| set("RSYNC_OLD_ARGS"));
            self.old_args = old.unwrap_or(self.old_args);
            if old.is_none() && self.old_args == 0 && self.secluded.is_none() {
                self.secluded = set("RSYNC_PROTECT_ARGS").map(|n| n > 0);
            }
            if self.old_args > 0 && self.secluded == Some(true) {
                return Err(Quit::usage("rsync: --secluded-args conflicts with --old-args.", "main.c(1886)"));
            }
        }
        match (&self.write_batch, &self.read_batch) {
            (Some(_), Some(_)) => return Err(usage("rsync: --write-batch and --read-batch can not be used together")),
            (_, Some(_)) if self.files_from.is_some() => return Err(usage("rsync: --read-batch cannot be used with --files-from")),
            (_, Some(_)) if self.remove_source => {
                return Err(usage("rsync: --read-batch cannot be used with --remove-source-files"));
            }
            (Some(name), _) | (_, Some(name)) if name.len() > LONGEST => {
                return Err(usage(format!("rsync: the batch-file name must be {LONGEST} characters or less.")));
            }
            _ => {}
        }
        if crate::trust::ROOT.get().is_some() && crate::trust::INSECURE.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(usage("rsync: --insecure-links cannot be combined with --confine-root"));
        }
        if self.dry {
            (self.write_batch, self.only_batch) = (None, false);
        }
        if self.from0 {
            self.rules.end_with_nul();
        }
        if self.delete == Delete::Some && self.server {
            // Without another word it is done while the files come.
            let admitted = guest::admit("delete-during", self.sender);
            self.later(admitted)?;
        }
        let from = self.files_from.is_some();
        self.recursive |= self.archive && !from;
        if self.old_dirs && !self.recursive {
            self.recursive = true;
            self.rules.add(b"- /*/*", rules::Way::Filter, false)?;
        }
        if from && !self.server {
            self.relative.get_or_insert(true);
        }
        if (from || self.list_only) && !self.recursive {
            self.dirs_by_list = from && self.dirs.is_none();
            self.dirs.get_or_insert(true);
        }
        if self.recursive {
            self.dirs = Some(true);
        } else if self.delete != Delete::No && self.dirs != Some(true) && !self.server && (self.paths.len() > 1 || self.dirs.is_some()) {
            return Err(usage("rsync: --delete does not work without --recursive (-r) or --dirs (-d)."));
        }
        if self.compress > 1 && self.compress_choice.is_none() {
            self.compress_choice = Some("zlibx".into());
        }
        self.compress_letter = self.compress > 0;
        if self.compress_level.is_some() && self.compress_choice.as_deref() != Some("none") {
            self.compress = 1;
        }
        if self.sum_choice.as_ref().is_some_and(|name| name.split(',').next() == Some("none")) {
            self.whole = Some(true);
        }
        self.reads_unseen = self.open_noatime || self.atimes > 1;
        if self.append > 0 {
            if self.whole == Some(true) {
                return Err(usage("rsync: --append cannot be used with --whole-file"));
            }
            self.inplace = true;
        }
        self.inplace |= self.write_devices;
        if let (true, Some(word)) = (self.inplace, match (&self.partial_dir, self.delay) {
            (_, true) => Some("--delay-updates"),
            (Some(_), _) => Some("--partial-dir"),
            _ => None,
        }) {
            let mode = if self.append > 0 { "--append" } else { "--inplace" };
            return Err(usage(format!("rsync: {mode} cannot be used with {word}")));
        }
        self.partial |= self.inplace;
        if self.partial && !self.inplace && self.partial_dir.is_none() && !self.server {
            self.partial_dir = std::env::var_os("RSYNC_PARTIAL_DIR").map(std::os::unix::ffi::OsStringExt::into_vec);
        }
        // The folder of the file itself keeps nothing apart from it, and neither does one without a name.
        if self.partial_dir.as_deref().is_some_and(is_here) {
            (self.partial, self.partial_dir) = (true, None);
        }
        if let Some(dir) = self.partial_dir.as_mut().filter(|dir| !dir.starts_with(b"/")) {
            *dir = dir.split(|b| *b == b'/').filter(|part| !matches!(*part, b"" | b".")).collect::<Vec<_>>().join(&b'/');
            if dir.split(|b| *b == b'/').any(|part| part == b"..") {
                let text = format!("rsync: --partial-dir cannot have \"..\" in it: {}", Shown(dir));
                return Err(usage(text));
            }
        }
        if self.delay && self.partial_dir.is_none() {
            self.partial_dir = Some(DELAYED.to_vec());
        }
        if let Some(dir) = &mut self.partial_dir {
            while dir.len() > 1 && dir.ends_with(b"/") {
                dir.pop();
            }
            self.partial = true;
        }
        if self.server {
            self.trim();
        }
        if self.suffix.as_ref().is_some_and(Vec::is_empty) && self.backup && self.backup_dir.is_none() {
            return Err(usage("rsync: --suffix cannot be empty without a --backup-dir"));
        }
        if self.backup && self.suffix().is_empty() && self.backup_dir.as_deref().is_some_and(is_here) {
            return Err(usage("rsync: --suffix cannot be empty when --backup-dir is the same as the dest dir"));
        }
        self.omit_dir_times |= self.backup && self.backup_dir.is_none();
        if self.super_user.is_some() {
            self.fake_super = false;
        }
        if self.server {
            let format = self.out_format.as_deref();
            self.itemize = u8::from(crate::report::has(format, b'i')) * (1 + u8::from(crate::report::has(format, b'I')));
        }
        if let Some(format) = self.out_format.as_deref().filter(|_| !self.server) {
            // -i asks for a format too, and this one takes its place.
            self.itemize = if crate::report::has(Some(format), b'i') { self.itemize.max(1) } else { 0 };
        }
        if !self.max_alloc_given && !self.server {
            let limit = std::env::var_os("RSYNC_MAX_ALLOC").map(std::os::unix::ffi::OsStringExt::into_vec);
            if let Some(limit) = limit.filter(|limit: &Vec<u8>| !limit.is_empty()) {
                self.on("max-alloc", Some(limit), b"--max-alloc")?;
            }
        }
        self.info.settle(self.verbose, self.quiet && !self.server);
        self.debug.settle(self.verbose);
        if self.stats {
            self.info.at_least(info::STATS, 2);
        }
        if self.progress {
            self.info.at_least(info::PROGRESS, 1);
            if !self.server {
                self.info.at_least(info::NAME, u8::from(self.out_format.is_none()));
                self.info.at_least(info::FLIST, 1);
            }
        }
        Ok(())
    }

    /// The side that writes needs no slash behind the backup folder. The other one gets it as it was given.
    pub fn trim(&mut self) {
        if let Some(dir) = &mut self.backup_dir {
            while dir.len() > 1 && dir.ends_with(b"/") {
                dir.pop();
            }
        }
    }
    pub fn is_relative(&self) -> bool {
        self.relative == Some(true)
    }
    pub fn takes_folders(&self) -> bool {
        self.recursive || self.dirs == Some(true)
    }
    /// Whether the sides say all that they say without -n. With --only-write-batch the receiver changes nothing either,
    /// but that is known to it alone.
    pub fn says_all(&self) -> bool {
        !self.dry || self.only_batch
    }
    pub fn suffix(&self) -> &[u8] {
        match &self.suffix {
            Some(suffix) => suffix,
            None if self.backup_dir.is_some() => b"",
            None => b"~",
        }
    }
}
/// Whether a path is another word for where one is.
fn is_here(path: &[u8]) -> bool {
    !path.starts_with(b"/") && path.split(|b| *b == b'/').all(|part| part.is_empty() || part == b".")
}
fn missing(arg: &[u8]) -> Quit {
    usage(format!("rsync: {}: missing argument", Shown(arg)))
}

/// Names that another one in the help stands for, and what is refused or has no effect.
#[cfg(test)]
const NOT_IN_HELP: &[&str] = &[
    "D", "F", "P", "crtimes", "msgs2stderr", "no-msgs2stderr", "inc-recursive", "i-r", "implied-dirs", "i-d", "old-d",
    "ignore-non-existing", "remove-sent-files", "new-compress", "old-compress", "protect-args", "log-format", "time-limit", "confine-root",
    "blocking-io", "server", "sender", "daemon", "config", "dparam", "detach", "no-detach", "qsort",
];

#[test]
fn help_names_every_option() {
    let help = include_str!("help.txt");
    let named = |name: &str| help.split(|c: char| c.is_whitespace() || matches!(c, ',' | '=')).any(|word| word.strip_prefix("--") == Some(name));
    for (letter, name) in SHORT {
        let form = format!("  -{}", *letter as char);
        assert!(*letter == b'N' || help.contains(&form), "{form}");
        assert!(NOT_IN_HELP.contains(name) || named(name.trim_end_matches('=')), "--{name}");
    }
    for name in LONG {
        let name = name.trim_end_matches('=');
        assert!(named(name) != NOT_IN_HELP.contains(&name), "--{name}");
    }
}
