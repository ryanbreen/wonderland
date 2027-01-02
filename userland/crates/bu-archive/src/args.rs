//! GNU tar manual, Invoking GNU tar and Choosing Files and Names.
//! GNU cpio manual, Copy-in Mode and Copy-out Mode.
use super::*;
#[path = "args/names.rs"]
pub(crate) mod long;
use filter::Codec;
use names::Transform;
use std::os::unix::ffi::OsStringExt;
use std::{collections::VecDeque, path::PathBuf, rc::Rc};

const COMMAND_LINE: &[u8] = b"command line";

fn cowardly() -> io::Error {
    tar::metadata::usage("Cowardly refusing to create an empty archive")
}

/// The words of TAR_OPTIONS. Blanks and newlines end a word outside quotes, and
/// a backslash escapes outside single quotes, by name or by number.
fn variable_words(text: &[u8]) -> Result<VecDeque<Vec<u8>>> {
    let mut words = VecDeque::new();
    let mut word: Option<Vec<u8>> = None;
    let mut quote = None;
    let mut at = 0;
    while let Some(&b) = text.get(at) {
        at += 1;
        match b {
            b' ' | b'\t' | b'\n' if quote.is_none() => words.extend(word.take()),
            b'\'' | b'"' if quote.is_none() => {
                quote = Some(b);
                word.get_or_insert_default();
            }
            _ if quote == Some(b) => quote = None,
            b'\\' if quote != Some(b'\'') => {
                let word = word.get_or_insert_default();
                let Some(&b) = text.get(at) else { break };
                at += 1;
                let (from, most, base) = match b {
                    b'x' => (at, 2, 16),
                    _ => (at - 1, 3, 8),
                };
                let digits = text[from..].iter().take(most);
                let count = digits
                    .take_while(|&&b| (b as char).is_digit(base))
                    .count();
                let code = std::str::from_utf8(&text[from..from + count]).unwrap_or_default();
                if let Ok(code) = u32::from_str_radix(code, base) {
                    word.push(code as u8);
                    at = from + count;
                    continue;
                }
                if b == b'x' || b.is_ascii_digit() {
                    word.push(b'\\');
                }
                word.push(match b {
                    b'a' => 7,
                    b'b' => 8,
                    b'f' => 12,
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'v' => 11,
                    _ => b,
                })
            }
            _ => word.get_or_insert_default().push(b),
        }
    }
    if quote.is_some() {
        return Err(bad(
            "cannot split TAR_OPTIONS: missing closing quote\n\
             tar: Error is not recoverable: exiting now",
        ));
    }
    words.extend(word);
    Ok(words)
}

/// The name of --starting-file, and the folder of the last -C before it.
type Start = (Rc<PathBuf>, Vec<u8>);

#[derive(Default)]
pub struct Options {

    pub version: &'static str,
    pub xattrs: tar::xattrs::Policy,
    pub labels: tar::acls::Policy,
    pub tar: bool,
    pub display: display::Display,
    pub progress: progress::Progress,
    pub blocking: tar::blocking::Blocking,
    /// Whether a file changed while the archive took it.
    pub unsteady: std::cell::Cell<bool>,
    pub volume: tar::volume::Config,
    pub compression: Option<Codec>,
    pub auto: bool,
    pub op: u8,
    pub archive: Vec<u8>,
    pub format: Option<Format>,
    pub dir: Rc<PathBuf>,
    pub files: Vec<selection::Operand>,
    pub seek: Option<bool>,
    pub restrict: bool,
    pub ordered: bool,
    pub occurrence: u64,
    pub omitted: bool,
    pub backup: extract::backup::Backup,
    pub selection: selection::Selection,
    pub rewrite: Vec<Transform>,
    pub strip: usize,
    pub absolute: bool,
    pub preserve: bool,
    pub extraction: extract::policy::Policy,
    pub numeric: bool,
    pub sparse: bool,
    pub verbose: bool,
    pub incremental: bool,
    pub snapshot: Option<PathBuf>,
    pub metadata: tar::metadata::Settings,
    pub parents: bool,
    pub times: bool,
    pub null: bool,
    pub(super) verbatim: bool,
    pub(super) no_unquote: bool,
    pub(super) has_list: bool,
    /// The lists of names read so far, and which of them, or the command line, named each.
    pub(crate) lists: Vec<(Identity, Vec<u8>)>,
    pub(super) list_error: Option<io::Error>,
    /// Why a list cannot be read, which is said once all options are known.
    pub(crate) late: Option<io::Error>,
    pub(super) unusable: Option<(Vec<u8>, Rc<PathBuf>, io::Error)>,
    pub dereference: bool,
    pub check_links: bool,
    pub ignore_failed: bool,
    pub no_device: bool,
    pub level: Option<i64>,
    pub warnings: reporting::Warnings,
    pub hard_dereference: bool,
    pub quiet: bool,
    pub verify: bool,
    pub renumber: bool,
    pub ignore_dev: bool,
    /// Write 2 as each directory's link count.
    pub ignore_dirnlink: bool,
    pub no_owner: bool,
    pub unconditional: bool,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub cpio: cpio::options::Settings,
}
fn fmt(value: &[u8]) -> Result<Format> {
    use Format::*;
    Ok(match value {
        b"gnu" | b"oldgnu" => Gnu,
        b"posix" | b"pax" => Pax,
        b"ustar" => Ustar,
        b"v7" => V7,
        _ => {
            let name = String::from_utf8_lossy(value);
            return Err(tar::metadata::usage(&format!(
                "{name}: Invalid archive format"
            )));
        }
    })
}
fn help(tar: bool, out: &mut bu_diag::Reports) {
    if tar {
        out.line(format_args!(
            "Usage: tar OPERATION [-f ARCHIVE] [OPTION]... [NAME]...
  -c create   -t list   -x unpack   -d compare with disk
  -r append   -u append newer files   -A append archives
  --delete remove named members   --test-label print or check a volume label
  -g FILE, --listed-incremental=FILE   track changes in FILE
  -G, --incremental   dump or restore directories without a snapshot
  -M, --multi-volume   use successive -f paths, then ask for the next volume
  -L N, --tape-length=N   switch after N KiB (or use a size suffix)
  -F COMMAND, --info-script=COMMAND, --new-volume-script=COMMAND
                       run COMMAND instead of prompting for a volume
  --volno-file=FILE    read and save the current volume number
  -V TEXT, --label=TEXT   write a label or require a matching label pattern
  -z gzip   -j bzip2   -J xz   --lzma   -Z compress
  -a   choose by output suffix. Named inputs are detected automatically.
  -I COMMAND, --use-compress-program=COMMAND   use COMMAND (add -d to read)
  --zstd                   use Zstandard compression
  --lzip                   use lzip compression   --lzop   run the lzop command
  -C DIR   resolve following names under DIR     -v   show members
  -R, --block-number   label archive blocks    -w, --interactive   ask before copying
  --index-file=FILE   save the listing          --show-transformed-names   display rewrites
  --full-time   include seconds and fractions   --utc   list times in UTC
  --checkpoint[=N]   report every N records (default 10)
  --totals[=SIGNAL]   report bytes and speed at completion or on SIGNAL
  -b N, --blocking-factor=N   group N blocks of 512 bytes per record (default 20)
  --record-size=SIZE   set bytes per record, for example 32K
  -B, --read-full-records   combine short reads (automatic on standard input)
  -i, --ignore-zeros   read past zero blocks between archives
  -T LIST  read more names                       -X   read exclusion patterns
  --add-file=NAME   accept a name beginning with a dash
  --[no-]null   switch following lists between NUL and newline separators
  --[no-]verbatim-files-from   read list entries literally or interpret options
  --[no-]unquote   decode backslash escapes or keep them in input names
  --force-local   allow colons in local archive paths
  -K, --starting-file=NAME   begin with this request
  -s, --same-order, --preserve-order   match requests in sequence
  --occurrence[=N]   select copy N (default 1)   --show-omitted-dirs   report skips
  --seek, --no-seek   allow or disable skipping records by file offset
  --restrict   disable the shell at volume prompts
  -h, --dereference   follow input links   -l, --check-links   report missing links
  --ignore-failed-read   continue after source read errors with warnings
  --owner-map=FILE, --group-map=FILE   translate source IDs before applying defaults
  --exclude-ignore=FILE   load directory exclusions   --exclude-ignore-recursive=FILE
  --exclude-vcs-ignores   read Git, CVS, Bazaar, and Mercurial ignore files
  --[no-]check-device   compare or disregard snapshot devices   --level=0   start fresh
  -W, --verify   compare the written archive with files on disk
  --checkpoint-action=ACTION   run an action at each checkpoint
  --quoting-style=STYLE   format names   --[no-]quote-chars=BYTES   adjust escapes
  --warning=CLASS   select warnings   --show-defaults   print archive defaults
  --hard-dereference   store the data for each name of a linked file
  --exclude=GLOB   omit matches                  --transform=EXPR   rewrite names
  --[no-]wildcards   treat names as patterns (on by default for exclusions)
  --[no-]wildcards-match-slash   let patterns span path components
  --[no-]anchored   start at the first component   --[no-]ignore-case   fold case
  --[no-]recursion   include descendants         --one-file-system   stay on device
  -N DATE, --newer=DATE, --after-date=DATE   select changes since DATE
  --newer-mtime=DATE   compare modification times only
  --exclude-backups   omit editor backups and lock files
  --exclude-vcs   skip version control files
  --exclude-caches, --exclude-tag=FILE   keep only the tag in marked directories
  --exclude-caches-under, --exclude-tag-under=FILE   keep just the directory
  --exclude-caches-all, --exclude-tag-all=FILE   skip the directory too
  --strip-components=N   remove N leading parts on extraction
  --format=gnu|ustar|pax|v7   select output layout
  --owner=NAME[:ID], --group=NAME[:ID]   store names or numeric IDs
  --mode=MODE   set archived permissions using octal or symbolic changes
  --mtime=DATE   set member times   --clamp-mtime   only lower later times
  --sort=none|name|inode   order each directory during creation
  --pax-option=KEY=VALUE,...   control extended header records
  --remove-files   remove archived sources after successful output
  --atime-preserve[=replace|system]   restore access times or prevent updates
  -S, --sparse   find holes   --hole-detection=seek|raw   choose the method
  --sparse-version=0.0|0.1|1.0   choose a pax sparse layout
  --xattrs   save extended attributes in pax, restore user.* by default
  --xattrs-include=GLOB   select attribute names    --xattrs-exclude=GLOB   omit matches
  -p   restore permissions                       --numeric-owner   use IDs
  -k, --keep-old-files   report existing files   --skip-old-files   pass them by
  --keep-newer-files   keep files at least as recent as the archived copy
  --overwrite   write in place when safe         -U, --unlink-first   remove first
  --recursive-unlink   remove conflicting directory trees, including their contents
  --backup[=METHOD]   save replaced files (simple, numbered, or existing)
  --suffix=TEXT   set a simple backup ending   --one-top-level[=DIR]   contain extraction
  --keep-directory-symlink   retain safe directory links inside the destination
  --overwrite-dir   apply archived directory attributes
  --no-same-owner   use local ownership   --no-delay-directory-restore   finish subtrees early
  --acls   save and restore access control lists   --selinux   the same for contexts
  --no-xattrs, --no-acls, --no-selinux   leave these attributes disabled
  --rmt-command=PROGRAM, --rsh-command=PROGRAM   accepted, with no remote archives
  --[no-]ignore-command-error   ignore or check the status of each command
  --no-overwrite-dir   keep existing directory attributes
  --same-owner   restore ownership               --no-same-permissions   apply umask
  --delay-directory-restore   finish directory attributes at the end
  -m, --touch   use extraction time
  -O, --to-stdout   concatenate file data        --to-command=COMMAND   pipe each file"
        ))
    } else {
        out.line(format_args!(
            "Usage: cpio -o [OPTION]... <NAMES >ARCHIVE
       cpio -i|-t [OPTION]... [PATTERN]... <ARCHIVE
       cpio -p [OPTION]... DIRECTORY <NAMES
Copy the files named on standard input into an archive, take members out of
one or list them, or copy the named files to a directory.
Any mode:
  -v names   -V dots   --quiet   no block count   -D DIR   change to DIR
  -B, -C N, --block-size=N   blocks of 5120 bytes, N bytes, or N times 512 bytes
  -R [USER][:GROUP]   set the owner
Archives:
  -F FILE   use FILE   -I FILE   read FILE   -O FILE   write FILE   -A   append
  -H bin|odc|newc|crc   select the format   -c   the same as -H odc
  --reproducible   normalize inode and device numbers and directory links
  --renumber-inodes, --ignore-devno, --ignore-dirnlink   the same, one at a time
  --[no-]absolute-filenames   keep or strip leading slashes
Reading files (-o and -p):
  -0   names end with NUL   -a   reset access times   -L   follow links
Writing files (-i and -p):
  -d   make directories   -m   keep times   -u   replace newer files
  --sparse   make holes   --no-preserve-owner   -l   make links (-p)
Copy-in:
  -t   list   -n   show owners as numbers   -f   take files that match no PATTERN
  -E FILE   read patterns from FILE   -r   ask for new names   --to-stdout
  -s, -S, -b   swap bytes, halfwords, or both   --only-verify-crc"
        ))
    }
}
impl Options {
    fn listed(&mut self, value: &[u8]) {
        self.incremental = true;
        self.snapshot = Some(path(value).to_owned());
    }

    fn compress(&mut self, codec: Codec) -> Result<()> {
        if self.compression.as_ref().is_some_and(|c| *c != codec) {
            return Err(bad(
                "Conflicting compression options\nTry 'tar --help' or 'tar --usage' for more information.",
            ));
        }
        self.compression = Some(codec);
        Ok(())
    }

    fn operation(&mut self, op: u8) -> Result<()> {
        if self.op != 0 && self.op != op {
            return Err(tar::metadata::usage(
                "You may not specify more than one '-Acdtrux', '--delete' or  '--test-label' option",
            ));
        } else if self.tar && op == b't' && self.op == op {
            // Asking twice for a list asks for a long one.
            self.verbose()
        } else {
            self.op = op
        }
        Ok(())
    }
    pub fn operand(&mut self, mut name: Vec<u8>, literal: bool) -> Result<()> {
        if self.tar && !literal && !self.no_unquote {
            names::unquote(&mut name);
        }
        self.files
            .push(self.selection.operand(self.dir.clone(), name));
        Ok(())
    }
    fn list_flag(&mut self, key: &[u8]) -> bool {
        match key {
            b"null" | b"no-null" => {
                self.null = key == b"null";
                self.verbatim = self.null;
            }
            b"verbatim-files-from" => self.verbatim = true,
            b"no-verbatim-files-from" => self.verbatim = false,
            b"unquote" => self.no_unquote = false,
            b"no-unquote" => self.no_unquote = true,
            _ => return false,
        }
        true
    }
    /// Read a list unless an earlier one could not be read.
    fn postpone(&mut self, read: impl FnOnce(&mut Self) -> Result<()>) {
        if self.late.is_none() {
            self.late = read(self).err();
        }
    }
    /// Read the list of names `file`, which another list or the command line names.
    fn list(&mut self, file: &[u8], by: &[u8]) -> Result<()> {
        self.has_list = true;
        self.selection.placed();
        if let Ok(m) = std::fs::metadata(path(file)) {
            use std::os::unix::fs::MetadataExt;
            let id = (m.dev(), m.ino());
            if let Some((_, first)) = self.lists.iter().find(|(old, _)| *old == id) {
                report(&[
                    b"tar: ",
                    &reporting::tar_name(file),
                    b": file list requested from ",
                    by,
                    b" already read from ",
                    first,
                    b"\n",
                ]);
                self.list_error = Some(bad(FAILED));
                self.has_list = true;
                return Ok(());
            }
            self.lists.push((id, by.to_vec()));
        }
        self.names(file, false)
    }
    fn exclude_from(&mut self, file: &[u8]) -> Result<()> {
        self.names(file, true)?;
        let said = [b"--exclude-from ", &reporting::in_marks(file)[..]].concat();
        self.selection.misplaced(said);
        Ok(())
    }
    fn names(&mut self, file: &[u8], exclude: bool) -> Result<()> {
        if self.tar && file == b"-" && self.display.stdin_used {
            return Err(tar::metadata::usage(
                "Options '-T' and '-T' both want standard input",
            ));
        }
        let mut input: Box<dyn Read> = if file == b"-" {
            self.display.stdin_used = true;
            Box::new(io::stdin().lock())
        } else {
            Box::new(std::fs::File::open(path(file)).map_err(|err| {
                let action = match err.kind() {
                    _ if exclude => "",
                    io::ErrorKind::PermissionDenied => "Cannot open: ",
                    _ => "Cannot stat: ",
                };
                let err = bu_diag::file_error(&err);
                let name = reporting::tar_name(file);
                io::Error::other(format!(
                    "{}: {action}{err}\ntar: Error is not recoverable: exiting now",
                    String::from_utf8_lossy(&name)
                ))
            })?)
        };
        let mut buf = vec![];
        input.read_to_end(&mut buf)?;
        let delimiter = if self.null && !exclude { 0 } else { b'\n' };
        self.has_list |= !exclude;
        let last = buf.iter().filter(|&&b| b == delimiter).count();
        // A NUL in a list of lines ends its name, and from there on all others end so.
        let nul = buf.iter().position(|&b| b == 0);
        let nul = nul.filter(|_| self.tar && !exclude && delimiter != 0);
        if nul.is_some() && self.warn("filename-with-nuls", true) {
            let text = b": file name read contains nul character\n";
            let name = &reporting::tar_name(file)[..];
            io::stderr().write_all(&[b"tar: ", name, text].concat())?;
        }
        let rest = nul.map(|at| buf[at + 1..].split(|&b| b == 0));
        let lines = buf[..nul.unwrap_or(buf.len())].split(|&b| b == delimiter);
        for (index, line) in lines.chain(rest.into_iter().flatten()).enumerate() {
            if line.is_empty() {
                if !self.tar && index < last {
                    bu_sys::eprintln!("cpio: blank line ignored");
                }
                continue;
            }
            if line.len() > NAME_LIMIT {
                return Err(bad("file name too long"));
            }
            if exclude {
                self.selection.add_pattern(line.to_vec())
            } else if self.tar && !self.verbatim && line.trim_ascii_start().starts_with(b"-") {
                self.list_line(line, file, index)?
            } else {
                self.operand(line.to_vec(), self.verbatim)?
            }
        }
        Ok(())
    }
    /// The options on a line of a list. Only those that act on the names after them belong there:
    /// `-v` is an error, although the command line can have it.
    fn list_line(&mut self, line: &[u8], file: &[u8], index: usize) -> Result<()> {
        let fatal = |text: &[u8]| {
            let text = String::from_utf8_lossy(text);
            io::Error::other(format!("{text}\ntar: Error is not recoverable: exiting now"))
        };
        let Some(words) = long::words(line) else {
            let text = [b"cannot split string '", line, b"': missing closing quote"].concat();
            return Err(fatal(&text));
        };
        let mut words = words.into_iter();
        while let Some(word) = words.next() {
            let (name, value) = match &word[..] {
                b"--" if words.len() == 0 => break,
                [b'-', b'-', option @ ..] if !option.is_empty() => {
                    let end = option.iter().position(|&b| b == b'=');
                    let value = end.map(|end| option[end + 1..].to_vec());
                    (&option[..end.unwrap_or(option.len())], value)
                }
                [b'-', b'C', rest @ ..] => {
                    (&b"directory"[..], (!rest.is_empty()).then(|| rest.to_vec()))
                }
                [b'-', b'T', rest @ ..] => {
                    (&b"files-from"[..], (!rest.is_empty()).then(|| rest.to_vec()))
                }
                [b'-', b, ..] if *b != b'-' => return self.refuse_line(file, index),
                _ => return Err(fatal(b"unhandled positional option 0")),
            };
            let taken = match name {
                b"directory" | b"files-from" | b"add-file" => {
                    let Some(value) = value.or_else(|| words.next()) else {
                        return self.refuse_line(file, index);
                    };
                    match name {
                        b"directory" => self.enter(&value),
                        b"files-from" => self.list(&value, file)?,
                        _ => self.operand(value, false)?,
                    }
                    true
                }
                _ if value.is_none() && self.list_flag(name) => true,
                _ => {
                    let mut option = name.to_vec();
                    let parted = name.starts_with(b"exclude-") || name == b"exclude";
                    let parted = parted && !name.starts_with(b"exclude-vcs");
                    let value = value.or_else(|| parted.then(|| words.next()).flatten());
                    if let Some(value) = value {
                        option.push(b'=');
                        option.extend(value);
                    }
                    match self.selection.list_option(&option) {
                        Err(err) if err.to_string() == selection::NOT_IN_LIST => false,
                        result => result.map(|()| true)?,
                    }
                }
            };
            if !taken {
                return self.refuse_line(file, index);
            }
        }
        Ok(())
    }
    /// Report a line of a list that is no option for a list. The other names still count.
    fn refuse_line(&mut self, file: &[u8], index: usize) -> Result<()> {
        let mut err = io::stderr().lock();
        err.write_all(&[b"tar: ", &reporting::tar_name(file)[..]].concat())?;
        writeln!(err, ":{}: {}", index + 1, selection::NOT_IN_LIST)?;
        self.list_error = Some(bad(FAILED));
        Ok(())
    }
    pub fn enter(&mut self, name: &[u8]) {
        Rc::make_mut(&mut self.dir).push(path(name));
        if self.unusable.is_none() {
            let found = std::fs::metadata(&*self.dir).and_then(|m| match m.is_dir() {
                // No directory has this name. It is what a variable without a value leaves.
                _ if name.is_empty() => Err(io::ErrorKind::NotFound.into()),
                true => std::fs::File::open(&*self.dir).map(drop),
                false => Err(io::ErrorKind::NotADirectory.into()),
            });
            if let Err(err) = found {
                self.unusable = Some((name.to_vec(), self.dir.clone(), err));
            }
        }
    }
    /// A directory of -C is reported only when the operation would enter it.
    fn enter_failure(&mut self) -> Option<io::Error> {
        let (name, dir, err) = self.unusable.take()?;
        if !self.tar {
            // With -d, the folder to extract into is made too.
            if self.parents && self.op == b'x' && err.kind() == io::ErrorKind::NotFound && std::fs::create_dir_all(&*dir).is_ok() {
                return None;
            }
            return Some(io::Error::other(format!(
                "cannot change to directory `{}': {}",
                String::from_utf8_lossy(&name),
                bu_diag::file_error(&err)
            )));
        }
        let used = match self.op {
            _ if self.files.is_empty() => true,
            b't' | b'x' => self.files.iter().any(|f| f.base.starts_with(&*dir)),
            _ => true,
        };
        used.then(|| display::open_error(&name, err))
    }
    fn file(&mut self, name: Vec<u8>) -> Result<()> {
        if self.volume.add_file(&name) {
            return Ok(());
        }
        self.archive = name;
        Ok(())
    }
    pub fn parse(
        tar: bool,
        version: &'static str,
        argv: impl Iterator<Item = std::ffi::OsString>,
        out: &mut bu_diag::Reports,
    ) -> Result<Option<Self>> {
        let mut o = Self {
            version,
            tar,
            dir: Rc::new(PathBuf::from(".")),
            archive: b"-".to_vec(),
            ..Self::default()
        };
        let mut start = None;
        let mut portable = false;
        // The GNU tar manual, Environment Variables Affecting tar.
        let words = std::env::var_os("TAR_OPTIONS").filter(|_| tar);
        if let Some(words) = words {
            let words = variable_words(words.as_bytes())?;
            let scanned = o.scan(words, true, &mut start, &mut portable, out);
            if !scanned.map_err(|err| match err.get_ref() {
                Some(e) if e.is::<long::Usage>() => {
                    long::in_variable(format!("{e}\ntar: error parsing TAR_OPTIONS"))
                }
                _ => err,
            })? {
                return Ok(None);
            }
        }
        let args = argv.skip(1).map(|s| s.into_vec()).collect();
        if !o.scan(args, false, &mut start, &mut portable, out)? {
            return Ok(None);
        }
        if tar && o.volume.files.is_empty() {
            if let Some(name) = std::env::var_os("TAPE") {
                o.file(name.into_vec())?;
            }
        }
        o.settle(start, portable)
    }
    /// Read options, from the variable or the command line. Return false when an
    /// option such as --help has done all there is to do.
    fn scan(
        &mut self,
        mut args: VecDeque<Vec<u8>>,
        variable: bool,
        start: &mut Option<Start>,
        portable: &mut bool,
        out: &mut bu_diag::Reports,
    ) -> Result<bool> {
        let tar = self.tar;
        let o = self;
        let version = o.version;
        let mut first = !variable;
        let mut literal = false;
        while let Some(word) = args.pop_front() {
            let old = first && tar && !word.starts_with(b"-");
            first = false;
            if literal || word == b"-" || (!old && !word.starts_with(b"-")) {
                if variable {
                    return Err(tar::metadata::usage("non-option arguments in TAR_OPTIONS"));
                }
                o.operand(word, false)?;
                continue;
            }
            if word == b"--" {
                literal = true;
                continue;
            }
            if let Some(long) = word.strip_prefix(b"--") {
                let (name, needs) = long::resolve(tar, long)?;
                let key = name.as_bytes();
                let mut inline = long.splitn(2, |&b| b == b'=').nth(1);
                let missing = needs && inline.is_none() && args.is_empty();
                if missing {
                    let text = format!("option '--{name}' requires an argument");
                    return Err(long::usage(tar, text));
                }
                let mut arg = || {
                    inline
                        .take()
                        .map(<[u8]>::to_vec)
                        .or_else(|| args.pop_front())
                        .ok_or_else(|| bad("option requires an argument"))
                };
                match key {
                    b"help" | b"usage" => {
                        bu_sys::quiet_sigpipe();
                        help(tar, out);
                        return Ok(false);
                    }
                    b"version" => {
                        bu_sys::quiet_sigpipe();
                        let name = if tar { "tar" } else { "cpio" };
                        out.line(format_args!("{}", bu_diag::version_text(name, version)));
                        return Ok(false);
                    }
                    _ if !tar => {
                        if !o.cpio_option(name, &mut arg)? {
                            let text = format!("option '--{name}' is not supported");
                            return Err(io::Error::other(text));
                        }
                    }
                    b"create" => o.operation(b'c')?,
                    b"extract" | b"get" => o.operation(b'x')?,
                    b"list" => o.operation(b't')?,
                    b"append" if tar => o.operation(b'r')?,
                    b"update" if tar => o.operation(b'u')?,
                    b"concatenate" | b"catenate" if tar => o.operation(b'A')?,
                    b"compare" | b"diff" if tar => o.operation(b'd')?,
                    b"delete" if tar => o.operation(tar::DELETE)?,
                    b"test-label" if tar => o.operation(tar::TEST_LABEL)?,
                    b"verbose" => o.verbose(),
                    b"listed-incremental" if tar => o.listed(&arg()?),
                    b"incremental" if tar => o.incremental = true,
                    b"file" => o.file(arg()?)?,
                    b"seek" | b"no-seek" if tar => o.seek = Some(key == b"seek"),
                    b"restrict" if tar => o.restrict = true,
                    b"starting-file" if tar => *start = Some((o.dir.clone(), arg()?)),
                    b"same-order" | b"preserve-order" if tar => o.ordered = true,
                    b"show-omitted-dirs" if tar => o.omitted = true,
                    b"occurrence" if tar => {
                        use bu_bytes::ByteSlice;
                        let n = inline.take().unwrap_or(b"1");
                        o.occurrence = digits(n, 10).map_err(|_| {
                            io::Error::other(format!(
                                "{}: Invalid number\ntar: Error is not recoverable: exiting now",
                                n.diagnostic()
                            ))
                        })?;
                    }
                    b"backup" if tar => o.backup.method(inline.take())?,
                    b"suffix" if tar => o.backup.suffix(arg()?)?,
                    b"one-top-level" if tar => {
                        o.extraction.top = Some(inline.take().unwrap_or_default().to_vec())
                    }
                    b"no-xattrs" if tar => o.xattrs.enabled = false,
                    b"no-acls" if tar => o.labels.acls = false,
                    b"no-selinux" if tar => o.labels.selinux = false,
                    b"acls" | b"selinux" if tar => {
                        *if key == b"acls" {
                            &mut o.labels.acls
                        } else {
                            &mut o.labels.selinux
                        } = true;
                        o.format = Some(Format::Pax);
                    }
                    // Only a remote archive, which local() refuses, uses these programs.
                    b"rmt-command" | b"rsh-command" if tar => drop(arg()?),
                    b"same-owner" | b"no-same-owner" if tar => {
                        o.no_owner = key == b"no-same-owner";
                        o.extraction.same_owner = !o.no_owner;
                    }
                    b"force-local" if tar => o.volume.force_local = true,
                    b"dereference" if tar => o.dereference = true,
                    b"check-links" if tar => o.check_links = true,
                    b"ignore-failed-read" if tar => o.ignore_failed = true,
                    b"check-device" | b"no-check-device" if tar => {
                        o.no_device = key == b"no-check-device"
                    }
                    b"level" if tar => {
                        o.level = Some(
                            std::str::from_utf8(&arg()?)
                                .ok()
                                .and_then(|s| s.parse().ok())
                                .ok_or_else(|| {
                                    tar::metadata::usage("Invalid incremental level value")
                                })?,
                        );
                    }
                    b"verify" if tar => o.verify = true,
                    b"checkpoint-action" if tar => o.progress.action(arg()?)?,
                    b"warning" if tar => o.warnings.set(&arg()?)?,
                    b"quoting-style" if tar => o.display.quote.style(&arg()?)?,
                    b"quote-chars" | b"no-quote-chars" if tar => {
                        o.display.quote.chars(&arg()?, key == b"quote-chars")
                    }
                    b"show-defaults" if tar => {
                        bu_sys::quiet_sigpipe();
                        // GNU 1.35 defaults capture. Remote program names are
                        // informational only. Remote transport remains disabled.
                        out.line(format_args!(
                            "--format=gnu -f- -b{} --quoting-style=escape \
                             --rmt-command=/usr/sbin/rmt --rsh-command=/usr/bin/rsh",
                            tar::blocking::Blocking::default().size / 512
                        ));
                        return Ok(false);
                    }
                    b"exclude-ignore" | b"exclude-ignore-recursive" if tar => {
                        o.selection.ignore(key, arg()?)?
                    }
                    b"hard-dereference" if tar => o.hard_dereference = true,
                    b"multi-volume" if tar => o.volume.multi = true,
                    b"tape-length" if tar => o.volume.length(&arg()?)?,
                    b"info-script" | b"new-volume-script" if tar => o.volume.script(arg()?),
                    b"volno-file" if tar => o.volume.counter = Some(arg()?),
                    b"label" if tar => o.volume.label = Some(arg()?),
                    b"posix" if tar => o.format = Some(Format::Pax),
                    b"old-archive" | b"portability" if tar => o.format = Some(Format::V7),
                    b"format" => o.format = Some(fmt(&arg()?)?),
                    b"xattrs" | b"xattrs-include" | b"xattrs-exclude" if tar => {
                        o.xattrs.enabled = true;
                        o.format = Some(Format::Pax);
                        match key {
                            b"xattrs-include" => o.xattrs.include.push(arg()?),
                            b"xattrs-exclude" => o.xattrs.exclude.push(arg()?),
                            _ => {}
                        }
                    }
                    b"directory" => {
                        let dir = arg()?;
                        o.enter(&dir);
                        o.selection.entered(&dir);
                    }
                    b"auto-compress" if tar => o.auto = true,
                    b"no-auto-compress" if tar => o.auto = false,
                    b"gzip" | b"gunzip" | b"ungzip" if tar => o.compress(Codec::Gzip)?,
                    b"bzip2" if tar => o.compress(Codec::Bzip)?,
                    b"xz" if tar => o.compress(Codec::Xz)?,
                    b"lzma" if tar => o.compress(Codec::Lzma)?,
                    b"compress" | b"uncompress" if tar => o.compress(Codec::Compress)?,
                    b"zstd" if tar => o.compress(Codec::Zstd)?,
                    b"lzip" if tar => o.compress(Codec::Lzip)?,
                    b"lzop" if tar => o.compress(Codec::Program(key.to_vec()))?,
                    b"use-compress-program" if tar => o.compress(Codec::Program(arg()?))?,
                    b"checkpoint" if tar => o.progress.checkpoint(inline.take())?,
                    b"blocking-factor" if tar => o.blocking.factor(&arg()?)?,
                    b"record-size" if tar => o.blocking.record_size(&arg()?)?,
                    b"read-full-records" if tar => o.blocking.full = true,
                    b"ignore-zeros" if tar => o.blocking.ignore_zeros = true,
                    b"totals" if tar => o.progress.totals(inline.take())?,
                    b"index-file" if tar => o.display.index = Some(arg()?),
                    b"block-number" if tar => o.display.blocks = true,
                    b"show-transformed-names" | b"show-stored-names" if tar => {
                        o.display.transformed = true
                    }
                    b"utc" if tar => {
                        o.display.utc = true;
                        (o.verbose, o.display.detailed) = (true, true);
                    }
                    b"full-time" if tar => o.display.full_time = true,
                    b"interactive" | b"confirmation" if tar => o.display.interactive = true,
                    b"numeric-owner" if tar => o.numeric = true,
                    b"absolute-names" if tar => o.absolute = true,
                    b"same-permissions" | b"preserve-permissions" if tar => o.preserve = true,
                    b"no-same-permissions" if tar => {
                        o.preserve = false;
                        o.extraction.mask = true;
                    }
                    b"to-command" if tar => o.extraction.command = Some(arg()?),
                    _ if tar && o.extraction.flag(key)? => {}
                    b"strip-components" if tar => {
                        let value = arg()?;
                        o.strip = digits(&value, 10).and_then(number).map_err(|_| {
                            let value = String::from_utf8_lossy(&value);
                            tar::metadata::usage(&format!("{value}: Invalid number of elements"))
                        })?
                    }
                    b"exclude" if tar => o.selection.exclude(arg()?),
                    b"exclude-tag" | b"exclude-tag-all" | b"exclude-tag-under" if tar => {
                        o.selection.tag(key, arg()?)?
                    }
                    b"one-file-system" if tar => o.selection.one_fs = true,
                    b"newer" | b"after-date" | b"newer-mtime" if tar => {
                        o.selection.date(arg()?, key == b"newer-mtime")?
                    }
                    _ if tar && o.selection.flag(key) => {}
                    _ if tar && o.list_flag(key) => {
                        o.selection.misplaced([b"--", key].concat())
                    }
                    b"add-file" if tar => o.operand(arg()?, false)?,
                    b"files-from" if tar => {
                        let file = arg()?;
                        o.postpone(|o| o.list(&file, COMMAND_LINE))
                    }
                    b"exclude-from" if tar => {
                        let file = arg()?;
                        o.postpone(|o| o.exclude_from(&file))
                    }
                    b"transform" | b"xform" if tar => o.rewrite.extend(Transform::parse(&arg()?)?),
                    b"sparse" if tar => o.sparse = true,
                    b"owner" | b"group" | b"owner-map" | b"group-map" | b"mode" | b"mtime"
                    | b"sort" | b"pax-option" | b"hole-detection" | b"sparse-version"
                        if tar =>
                    {
                        o.metadata_option(key, arg()?)?
                    }
                    b"clamp-mtime" if tar => o.metadata.clamp(),
                    b"remove-files" if tar => o.metadata.remove_files(),
                    b"atime-preserve" if tar => o.metadata.preserve(inline.take())?,
                    _ => {
                        let text = format!("option '--{name}' is not supported");
                        return Err(io::Error::other(text));
                    }
                }
                continue;
            }
            let flags = &word[usize::from(!old)..];
            for (i, &c) in flags.iter().enumerate() {
                let takes = if tar {
                    b"fCTXHINgbLFVK".contains(&c)
                } else {
                    b"CDEFHIMORW".contains(&c)
                };
                let mut arg = || {
                    if !old && i + 1 < flags.len() {
                        Ok(flags[i + 1..].to_vec())
                    } else {
                        args.pop_front().ok_or_else(|| long::missing(tar, old, c))
                    }
                };
                if !tar {
                    if c == b'?' {
                        help(tar, out);
                        return Ok(false);
                    }
                    let name = cpio::options::letter(c).ok_or_else(|| long::unknown(tar, c))?;
                    o.cpio_option(name, &mut arg)?;
                    if takes {
                        break;
                    }
                    continue;
                }
                match (tar, c) {
                    (true, b'c') => o.operation(b'c')?,
                    (true, b'r' | b'u' | b'A' | b'd') => o.operation(c)?,
                    (true, b'x') => o.operation(b'x')?,
                    (_, b't') => o.operation(b't')?,
                    (_, b'v') => o.verbose(),
                    (true, b'g') => o.listed(&arg()?),
                    (true, b'h') => o.dereference = true,
                    (true, b'l') => o.check_links = true,
                    (true, b'W') => o.verify = true,
                    (true, b'G') => o.incremental = true,
                    (true, b'M') => o.volume.multi = true,
                    (true, b'L') => o.volume.length(&arg()?)?,
                    (true, b'F') => o.volume.script(arg()?),
                    (true, b'V') => o.volume.label = Some(arg()?),
                    (true, b'f') => o.file(arg()?)?,
                    (true, b'C') => {
                        let dir = arg()?;
                        o.enter(&dir);
                        o.selection.entered(&dir);
                    }
                    (_, b'H') => o.format = Some(fmt(&arg()?)?),
                    (true, b'a') => o.auto = true,
                    (true, b'z') => o.compress(Codec::Gzip)?,
                    (true, b'j') => o.compress(Codec::Bzip)?,
                    (true, b'J') => o.compress(Codec::Xz)?,
                    (true, b'Z') => o.compress(Codec::Compress)?,
                    (true, b'I') => o.compress(Codec::Program(arg()?))?,
                    (true, b'R') => o.display.blocks = true,
                    (true, b'b') => o.blocking.factor(&arg()?)?,
                    (true, b'B') => o.blocking.full = true,
                    (true, b'i') => o.blocking.ignore_zeros = true,
                    (true, b'w') => o.display.interactive = true,
                    (true, b'p') => o.preserve = true,
                    (true, b'k') => o.extraction.existing("keep-old-files")?,
                    (true, b'U') => o.extraction.existing("unlink-first")?,
                    (true, b'm') => o.extraction.touch = true,
                    (true, b'O') => o.extraction.stdout = true,
                    (true, b'P') => o.absolute = true,
                    (true, b'S') => o.sparse = true,
                    (true, b'T') => {
                        let file = arg()?;
                        o.postpone(|o| o.list(&file, COMMAND_LINE))
                    }
                    (true, b'X') => {
                        let file = arg()?;
                        o.postpone(|o| o.exclude_from(&file))
                    }
                    (true, b'K') => *start = Some((o.dir.clone(), arg()?)),
                    (true, b's') => o.ordered = true,
                    (true, b'n') => o.seek = Some(true),
                    (true, b'o') => {
                        // The meaning depends on the operation, as the manual describes.
                        *portable = true;
                        o.no_owner = true;
                    }
                    (true, b'N') => o.selection.date(arg()?, false)?,
                    _ => return Err(long::unknown(tar, c)),
                }
                if takes && !old {
                    break;
                }
            }
        }
        Ok(true)
    }
    /// Whether nothing was named for a new archive.
    fn nothing(&self) -> bool {
        self.op == b'c' && self.files.is_empty() && !self.has_list
    }
    /// Check the options against each other, once all are known.
    fn settle(mut self, start: Option<Start>, portable: bool) -> Result<Option<Self>> {
        let tar = self.tar;
        let o = &mut self;
        if !tar {
            o.finish_cpio()?;
        }
        if o.op == 0 {
            return Err(tar::metadata::usage(
                "You must specify one of the '-Acdtrux', '--delete' or '--test-label' options",
            ));
        }
        if let Some(err) = o.late.take() {
            return Err(if tar && o.nothing() { cowardly() } else { err });
        }
        if let Some(err) = o.enter_failure() {
            return Err(err);
        }
        if portable && matches!(o.op, b'c' | b'r' | b'u' | b'A') {
            o.format = Some(Format::V7);
        }
        if tar {
            let incompatible = |key: &str| {
                io::Error::other(format!(
                    "'--{key}' cannot be used with '-{}'\n{}",
                    if o.op == tar::DELETE {
                        'D'
                    } else {
                        o.op as char
                    },
                    tar::blocking::hint()
                ))
            };
            if o.verify {
                if !matches!(o.op, b'c' | b'r' | b'u' | b'A' | tar::DELETE) {
                    return Err(incompatible("verify"));
                }
                if o.volume.multi {
                    return Err(tar::metadata::usage("Cannot verify multi-volume archives"));
                }
                if o.compression.is_some() || o.auto && filter::suffix(&o.archive).is_some() {
                    return Err(tar::metadata::usage("Cannot verify compressed archives"));
                }
                if o.archive == b"-" {
                    return Err(bad("Cannot verify stdin/stdout archive\ntar: Error is not recoverable: exiting now"));
                }
            }
            if o.level.is_some_and(|n| n >= 0) && o.snapshot.is_none() {
                bu_sys::eprintln!("tar: --level is meaningless without --listed-incremental");
            }
            if let Some((dir, name)) = start {
                if !matches!(o.op, b't' | b'x' | b'd') {
                    return Err(incompatible("starting-file"));
                }
                o.files.insert(0, o.selection.operand(dir, name));
                o.ordered = true;
            }
            if o.occurrence != 0 {
                if !matches!(o.op, b't' | b'x' | b'd' | tar::DELETE) {
                    return Err(incompatible("occurrence"));
                }
                if o.files.is_empty() {
                    return Err(io::Error::other(format!(
                        "--occurrence is meaningless without a file list\n{}",
                        tar::blocking::hint()
                    )));
                }
            }
            o.extraction.resolve_top(&o.archive, o.absolute)?;
        }
        let pax_only = [
            ("--acls", o.labels.acls),
            ("--selinux", o.labels.selinux),
            ("--xattrs", o.xattrs.enabled),
        ];
        if let Some((name, _)) = pax_only.iter().find(|(_, on)| *on) {
            if matches!(o.op, b'c' | b'r' | b'u') && o.format != Some(Format::Pax) {
                return Err(tar::metadata::usage(&format!(
                    "{name} can be used only on POSIX archives"
                )));
            }
        }
        if o.incremental && o.op == b'c' && matches!(o.format, Some(Format::V7 | Format::Ustar)) {
            return Err(tar::metadata::usage(
                "GNU features wanted on incompatible archive format",
            ));
        }
        if !tar && matches!(o.op, b'c' | b'p') {
            o.names(b"-", false)?;
            if o.cpio.append {
                o.resume()?;
            }
        }
        if tar && o.nothing() {
            return Err(cowardly());
        }
        if tar {
            if o.blocking.size == 0 {
                return Err(bad(
                    "Invalid value for record_size\ntar: Error is not recoverable: exiting now",
                ));
            }
            o.xattrs.quiet = !o.warn("xattr-write", true);
            o.finish_metadata()?;
            o.volume.validate(o)?;
            o.selection.finish(o.verbose || o.op == b't')?;
        }
        Ok(Some(self))
    }
}
