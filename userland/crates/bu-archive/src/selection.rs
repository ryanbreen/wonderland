//! GNU tar 1.35, chapter 6, Choosing Files and Names for tar.
//! Keep matching options with each pattern. Creation also snapshots the
//! lengths of the exclusion lists, so later options cannot affect earlier roots.
use super::*;
use bu_bytes::ByteSlice;
use std::{collections::HashMap, fs, os::unix::fs::MetadataExt, path::PathBuf, rc::Rc};

#[derive(Clone, Copy, Default)]
struct Flags {
    wild: Option<bool>,
    anchored: Option<bool>,
    fold: bool,
    component_only: bool,
    shallow: bool,
}

struct Pattern {
    text: Vec<u8>,
    flags: Flags,
}

pub struct Operand {
    pub base: Rc<PathBuf>,
    pattern: Pattern,
    excludes: usize,
    tags: usize,
    ignores: usize,
}

impl Operand {
    pub fn name(&self) -> &[u8] {
        &self.pattern.text
    }

    /// Whether this name, taken as it is, was perhaps meant as a pattern. A backslash
    /// says that the next character is none.
    pub fn looks_wild(&self) -> bool {
        let mut rest = self.name().iter();
        let mut bare = std::iter::from_fn(|| match rest.next()? {
            b'\\' => rest.next().map(|_| b'\\'),
            &c => Some(c),
        });
        self.wild().is_none() && bare.any(|c| b"*?[".contains(&c))
    }
    /// Whether the name was said to be a pattern, or to be none.
    pub fn wild(&self) -> Option<bool> {
        self.pattern.flags.wild
    }

    /// Whether this is the empty name, which stands for all that an archive holds.
    fn every_member(&self, o: &Options) -> bool {
        self.name().is_empty() && o.op != tar::DELETE
    }

    pub fn selects(&self, name: &[u8]) -> bool {
        self.pattern.matches(name, false)
    }

    pub(super) fn ignore_sources<'a>(&self, s: &'a Selection) -> &'a [ignore::Source] {
        &s.ignores[..self.ignores]
    }

    pub fn recursive(&self) -> bool {
        !self.pattern.flags.shallow
    }

    pub fn excluded(&self, s: &Selection, name: &[u8]) -> bool {
        s.exclude[..self.excludes]
            .iter()
            .any(|p| p.matches(name, true))
    }

    /// The tag that a folder has. OPEN is asked for the folder only if there are tags.
    pub(super) fn marker<'a>(&self, s: &'a Selection, open: impl FnOnce() -> Result<fs::File>) -> Option<&'a Tag> {
        let tags = &s.tags[..self.tags];
        let dir = (!tags.is_empty()).then(open)?.ok()?;
        tags.iter().rev().find(|tag| tag.present(&dir))
    }
}

pub(super) fn trim_dir(mut name: &[u8]) -> &[u8] {
    while name.len() > 1 && name.ends_with(b"/") {
        name = &name[..name.len() - 1];
    }
    name
}

impl Pattern {
    fn matches(&self, name: &[u8], exclude: bool) -> bool {
        let mut name = trim_dir(name);
        let text = if exclude {
            &self.text[..]
        } else {
            trim_dir(&self.text)
        };
        let flags = self.flags;
        let anchored = flags.anchored.unwrap_or(!exclude);
        let wild = flags.wild.unwrap_or(exclude) && text.iter().any(|b| b"*?[\\".contains(b));
        if wild && !flags.component_only {
            // Stars span slashes. Match the optional leading directories and
            // descendants directly to avoid nested scans of path components.
            let matches = |p: &[u8]| {
                bu_walk::matches_in_locale(p, name, flags.fold, bu_nls::own_places)
                    || (!anchored
                        && !p.starts_with(b"*")
                        && bu_walk::matches_in_locale(&[b"*/", p].concat(), name, flags.fold, bu_nls::own_places))
            };
            if matches(text) {
                return true;
            }
            // Appending a slash must not complete a dangling escape.
            let escapes = text.iter().rev().take_while(|&&b| b == b'\\').count();
            return !flags.shallow
                && name.contains(&b'/')
                && escapes.is_multiple_of(2)
                && matches(&[text, b"/*"].concat());
        }
        loop {
            if self.at_start(text, name, wild) {
                return true;
            }
            if anchored {
                return false;
            }
            let Some(i) = name.iter().position(|&b| b == b'/') else {
                return false;
            };
            name = &name[i + 1..];
        }
    }

    fn at_start(&self, text: &[u8], name: &[u8], wild: bool) -> bool {
        let flags = self.flags;
        if !wild {
            let rest = if flags.fold {
                let mut rest = name;
                for a in text.units() {
                    let Some(b) = rest.units().next() else {
                        return false;
                    };
                    if !a.equal(b, |x, y| x.to_lowercase().eq(y.to_lowercase())) {
                        return false;
                    }
                    rest = &rest[b.width()..];
                }
                rest
            } else if let Some(rest) = name.strip_prefix(text) {
                rest
            } else {
                return false;
            };
            return rest.is_empty() || (!flags.shallow && rest.starts_with(b"/"));
        }
        match_components(text, name, flags.fold, flags.shallow)
    }
}

pub(super) fn match_components(text: &[u8], name: &[u8], fold: bool, exact: bool) -> bool {
    let mut components = name.split(|&b| b == b'/');
    for p in text.split(|&b| b == b'/') {
        if !components
            .next()
            .is_some_and(|c| bu_walk::matches_in_locale(p, c, fold, bu_nls::own_places))
        {
            return false;
        }
    }
    !exact || components.next().is_none()
}

// GNU tar 1.35 section 6.4. The walk capture confirms .hgtags.
const VCS: &[&[u8]] = &[
    b"CVS",
    b"RCS",
    b"SCCS",
    b".git",
    b".gitignore",
    b".gitmodules",
    b".gitattributes",
    b".cvsignore",
    b".svn",
    b".arch-ids",
    b"{arch}",
    b"=RELEASE-ID",
    b"=meta-update",
    b"=update",
    b".bzr",
    b".bzrignore",
    b".bzrtags",
    b".hg",
    b".hgignore",
    b".hgtags",
    b"_darcs",
];

#[derive(PartialEq)]
pub enum Keep {
    Marker,
    Directory,
    Nothing,
}

pub struct Tag {
    name: Option<Vec<u8>>,
    pub keep: Keep,
}

impl Tag {
    fn new(key: &[u8], name: Option<Vec<u8>>) -> Self {
        let keep = if key.ends_with(b"-all") {
            Keep::Nothing
        } else if key.ends_with(b"-under") {
            Keep::Directory
        } else {
            Keep::Marker
        };
        Self { name, keep }
    }

    pub fn name(&self) -> &[u8] {
        self.name.as_deref().unwrap_or(b"CACHEDIR.TAG")
    }

    pub fn report(&self, prefix: &[u8]) -> Result<()> {
        let skipped: &[u8] = if self.keep == Keep::Nothing {
            b"directory"
        } else {
            b"contents"
        };
        io::stderr().write_all(
            &[
                b"tar: ",
                &reporting::tar_name(prefix)[..],
                b": contains a cache directory tag ",
                self.name(),
                b"; ",
                skipped,
                b" not dumped\n",
            ]
            .concat(),
        )
    }

    fn present(&self, dir: &fs::File) -> bool {
        let file = bu_sys::Entry { parent: Some(dir), name: path(self.name()) };
        let Ok(meta) = file.status() else {
            return false;
        };
        if self.name.is_some() {
            return true;
        }
        // tar(1), --exclude-caches. Check the regular file's signature prefix.
        const SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";
        let mut prefix = [0; SIGNATURE.len()];
        meta.is_file()
            && file
                .open_read_nofollow()
                .and_then(|mut f| f.read_exact(&mut prefix))
                .is_ok()
            && prefix == SIGNATURE
    }
}

/// Why an option in a list of names is refused.
pub(super) const NOT_IN_LIST: &str = "unrecognized option";

#[derive(Default)]
pub struct Selection {
    flags: Flags,
    exclude: Vec<Pattern>,
    tags: Vec<Tag>,
    ignores: Vec<ignore::Source>,
    pub one_fs: bool,
    date: Option<Vec<u8>>,
    mtime_only: bool,
    since: Option<(i64, i64)>,
    unused: Vec<Vec<u8>>,
}

impl Selection {
    pub fn operand(&mut self, base: Rc<PathBuf>, text: Vec<u8>) -> Operand {
        self.unused.clear();
        Operand {
            base,
            pattern: Pattern {
                text,
                flags: self.flags,
            },
            excludes: self.exclude.len(),
            tags: self.tags.len(),
            ignores: self.ignores.len(),
        }
    }

    /// A list of names came, which can be empty. The options before it had their use.
    pub fn placed(&mut self) {
        self.unused.clear();
    }

    /// Note a -C, which matters only to the names after it.
    pub fn entered(&mut self, dir: &[u8]) {
        self.unused
            .push([&b"-C "[..], &reporting::in_marks(dir)].concat());
    }

    pub fn add_pattern(&mut self, text: Vec<u8>) {
        self.exclude.push(Pattern {
            text,
            flags: self.flags,
        });
    }

    /// An option that acts only on the operands after it, if there are any.
    pub fn misplaced(&mut self, option: Vec<u8>) {
        self.unused.push(option);
    }
    pub fn exclude(&mut self, text: Vec<u8>) {
        self.unused
            .push([&b"--exclude "[..], &reporting::in_marks(&text)].concat());
        self.add_pattern(text);
    }

    pub(super) fn tag(&mut self, key: &[u8], name: Vec<u8>) -> Result<()> {
        if matches!(&name[..], b"" | b"." | b"..") || name.contains(&b'/') {
            return Err(bad("expected a tag file name"));
        }
        self.unused
            .push([b"--", key, b" ", &reporting::in_marks(&name)].concat());
        self.tags.push(Tag::new(key, Some(name)));
        Ok(())
    }

    pub fn ignore(&mut self, key: &[u8], file: Vec<u8>) -> Result<()> {
        if matches!(&file[..], b"" | b"." | b"..") || file.contains(&b'/') {
            return Err(bad("expected an ignore file name"));
        }
        self.unused
            .push([b"--", key, b" ", &reporting::in_marks(&file)].concat());
        self.ignores.push(ignore::Source::File(file));
        Ok(())
    }

    pub fn flag(&mut self, key: &[u8]) -> bool {
        let flags = &mut self.flags;
        match key {
            b"wildcards" => flags.wild = Some(true),
            b"no-wildcards" => flags.wild = Some(false),
            b"anchored" => flags.anchored = Some(true),
            b"no-anchored" => flags.anchored = Some(false),
            b"ignore-case" => flags.fold = true,
            b"no-ignore-case" => flags.fold = false,
            b"wildcards-match-slash" => flags.component_only = false,
            b"no-wildcards-match-slash" => flags.component_only = true,
            b"recursion" => flags.shallow = false,
            b"no-recursion" => flags.shallow = true,
            b"exclude-vcs-ignores" => self.ignores.push(ignore::Source::Vcs),
            b"exclude-vcs" => {
                for name in VCS {
                    self.add_pattern(name.to_vec())
                }
            }
            b"exclude-backups" => {
                // Built-in backup globs use the exclusion defaults even
                // after --anchored --no-wildcards-match-slash.
                for pattern in [b"*~".as_slice(), b"#*#", b".#*"] {
                    self.exclude.push(Pattern {
                        text: pattern.to_vec(),
                        flags: Flags::default(),
                    });
                }
            }
            b"exclude-caches" | b"exclude-caches-all" | b"exclude-caches-under" => {
                self.tags.push(Tag::new(key, None))
            }
            _ => return false,
        }
        self.unused.push([b"--", key].concat());
        true
    }

    pub fn list_option(&mut self, option: &[u8]) -> Result<()> {
        let misplaced = self.unused.len();
        self.take_list_option(option)?;
        // The end of a list is no wrong place for an option.
        self.unused.truncate(misplaced);
        Ok(())
    }
    fn take_list_option(&mut self, option: &[u8]) -> Result<()> {
        if let Some(p) = option.strip_prefix(b"exclude=") {
            self.exclude(p.to_vec());
        } else if let Some(i) = option.iter().position(|&b| b == b'=') {
            let key = &option[..i];
            if matches!(key, b"exclude-ignore" | b"exclude-ignore-recursive") {
                return self.ignore(key, option[i + 1..].to_vec());
            }
            if !matches!(
                key,
                b"exclude-tag" | b"exclude-tag-under" | b"exclude-tag-all"
            ) {
                return Err(bad(NOT_IN_LIST));
            }
            self.tag(key, option[i + 1..].to_vec())?;
        } else if !self.flag(option) {
            return Err(bad(NOT_IN_LIST));
        }
        Ok(())
    }

    // Report misplaced selection options after finishing the archive.
    // The operands preceding them still produce output (late-option).
    pub fn check_position(&self) -> Result<()> {
        if self.unused.is_empty() {
            return Ok(());
        }
        bu_sys::eprintln!("tar: The following options were used after non-option arguments.  These options are positional and affect only arguments that follow them.  Please, rearrange them properly.");
        for option in &self.unused {
            io::stderr().write_all(&[b"tar: ", &option[..], b" has no effect\n"].concat())?;
        }
        Err(bad(FAILED))
    }

    pub(super) fn date(&mut self, date: Vec<u8>, mtime_only: bool) -> Result<()> {
        if self.date.replace(date).is_some() {
            return Err(crate::tar::metadata::usage("More than one threshold date"));
        }
        self.mtime_only = mtime_only;
        Ok(())
    }

    pub fn finish(&mut self, verbose: bool) -> Result<()> {
        let Some(date) = self.date.take() else {
            return Ok(());
        };
        let option = if self.mtime_only {
            "newer-mtime"
        } else {
            "after-date"
        };
        self.since = parse_date(&date, option, verbose)?;
        Ok(())
    }

    /// Whether no time of a file keeps it out of the archive.
    pub fn takes_any_time(&self) -> bool {
        self.since.is_none()
    }

    pub fn changed(&self, m: &bu_sys::Status) -> bool {
        self.since.is_none_or(|limit| {
            (m.st_mtime, m.st_mtime_nsec) >= limit
                || (!self.mtime_only && (m.st_ctime, m.st_ctime_nsec) >= limit)
        })
    }

    pub fn excluded_for_compare_or_delete(&self, name: &[u8]) -> bool {
        self.exclude
            .iter()
            .any(|p| bu_walk::matches_path_suffix(&p.text, name, bu_nls::own_places))
    }
}

// GNU tar 1.35, Multiple Members with the Same Name and Same Order.
// Bound the counter table by the number of requests.
pub(super) struct Requests<'a> {
    opts: &'a Options,
    counts: Vec<u64>,
    /// The plain names, each with its places in the list, and the places of all others. A
    /// long list is not searched for each member.
    plain: HashMap<&'a [u8], Vec<usize>>,
    others: Vec<usize>,
    current: usize,
    remaining: usize,
    pub matched: bool,
}

impl<'a> Requests<'a> {
    pub fn new(opts: &'a Options) -> Self {
        let mut plain = HashMap::<_, Vec<_>>::new();
        let mut others = Vec::new();
        for (i, file) in opts.files.iter().enumerate() {
            let flags = file.pattern.flags;
            let every = file.every_member(opts);
            if opts.ordered || every || flags.wild == Some(true) || flags.fold || flags.anchored == Some(false) {
                others.push(i);
            } else {
                plain.entry(trim_dir(file.name())).or_default().push(i);
            }
        }
        Self {
            opts,
            counts: vec![0; opts.files.len()],
            plain,
            others,
            current: 0,
            remaining: opts.files.len(),
            matched: false,
        }
    }

    pub fn complete(&self) -> bool {
        self.opts.occurrence != 0 && self.remaining == 0
    }

    pub fn select(&mut self, e: &Entry) -> Result<Option<&'a Path>> {
        let o = self.opts;
        let selected = self.request(e).filter(|_| {
            o.selection.since.is_none_or(|limit| e.mtime >= limit)
                && !o.selection.exclude.iter().any(|p| p.matches(&e.name, true))
        });
        self.matched |= selected.is_some();
        if selected.is_none() && o.omitted && e.kind() == DIR {
            io::stderr().write_all(
                &[
                    b"tar: ",
                    &reporting::tar_name(trim_dir(&e.name))[..],
                    b": Omitting\n",
                ]
                .concat(),
            )?;
        }
        Ok(selected)
    }

    fn request(&mut self, e: &Entry) -> Option<&'a Path> {
        let o = self.opts;
        if o.files.is_empty() {
            return (o.op != tar::DELETE).then_some(o.dir.as_path());
        }
        let mut base = None;
        // A name stands for itself and for all below it.
        let name = trim_dir(&e.name);
        let slashes = name.iter().enumerate().filter(|(_, &c)| c == b'/');
        let ends = slashes.map(|(i, _)| i).chain([name.len()]);
        let plain = ends.filter_map(|end| self.plain.get(&name[..end])).flatten();
        let mut places: Vec<_> = plain.chain(&self.others[self.current..]).copied().collect();
        places.sort_unstable();
        for i in places {
            let file = &o.files[i];
            let n = &mut self.counts[i];
            if !file.every_member(o) && !file.pattern.matches(&e.name, false) {
                if o.ordered {
                    if *n < o.occurrence.max(1) {
                        break;
                    }
                    self.current = i + 1;
                }
                continue;
            }
            // A directory's children belong to its current occurrence.
            // A wildcard, in contrast, counts successive matching names.
            let descendant = file.recursive()
                && file.pattern.flags.wild != Some(true)
                && trim_dir(&e.name)
                    .strip_prefix(trim_dir(file.name()))
                    .is_some_and(|tail| tail.starts_with(b"/"));
            if *n == 0 || !descendant {
                *n += 1;
                if *n == o.occurrence && e.kind() != DIR && !descendant {
                    self.remaining -= 1;
                }
            }
            if o.occurrence == 0 || *n == o.occurrence {
                base.get_or_insert(file.base.as_path());
            }
            if o.ordered || !matches!(o.op, b'd' | tar::DELETE) {
                break;
            }
        }
        base
    }

    pub fn finish(self) -> Result<()> {
        let mut warned = false;
        let mut missing = false;
        if self.opts.files.iter().any(|f| f.every_member(self.opts)) {
            return Ok(());
        }
        for (file, count) in self.opts.files.iter().zip(self.counts) {
            if count >= self.opts.occurrence.max(1) {
                continue;
            }
            missing = true;
            if count != 0 {
                io::stderr().write_all(
                    &[
                        b"tar: ",
                        &reporting::tar_name(file.name())[..],
                        b": Required occurrence not found in archive\n",
                    ]
                    .concat(),
                )?;
                continue;
            }
            if !warned
                && file.looks_wild()
            {
                bu_sys::eprintln!("tar: Pattern matching characters used in file names\ntar: Use --wildcards to enable pattern matching, or --no-wildcards to suppress this warning");
                warned = true;
            }
            let name = &reporting::tar_name(trim_dir(file.name()))[..];
            io::stderr().write_all(&[b"tar: ", name, b": Not found in archive\n"].concat())?;
        }
        if missing {
            return Err(bad(FAILED));
        }
        Ok(())
    }
}

pub(crate) fn parse_date(date: &[u8], option: &str, verbose: bool) -> Result<Option<(i64, i64)>> {
    use std::time::{SystemTime, UNIX_EPOCH};
    if matches!(date.first(), Some(b'.' | b'/')) {
        let m = fs::metadata(path(date)).map_err(|e| {
            // It names the file, and then says what the file was for.
            let why = format!(": Cannot stat: {}\n", bu_diag::file_error(&e));
            let text = [b"tar: ", &reporting::tar_name(date)[..], why.as_bytes()].concat();
            let _ = io::stderr().write_all(&text);
            crate::tar::metadata::usage("Date sample file not found")
        })?;
        return Ok(Some((m.mtime(), m.mtime_nsec())));
    }
    let zone = bu_time::Zone::load(std::env::var("TZ").ok().as_deref())
        .unwrap_or_else(|_| bu_time::Zone::utc());
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    let now = bu_time::Timestamp::new(now.as_secs() as i64, now.subsec_nanos())
        .map_err(|_| bad("invalid clock"))?;
    let Some(t) = std::str::from_utf8(date)
        .ok()
        .and_then(|s| zone.parse(s, now).ok())
    else {
        // GNU tar 1.35 invalid-date uses the earliest threshold.
        let said = b"tar: Substituting -9223372036854775807 for unknown date format ";
        io::stderr().write_all(&[said, &reporting::in_marks(date)[..], b"\n"].concat())?;
        return Ok(None);
    };
    if verbose {
        let mut display = zone
            .format(t, "%Y-%m-%d %H:%M:%S")
            .map_err(|_| bad("invalid date"))?;
        if t.nanoseconds() != 0 {
            display.push_str(format!(".{:09}", t.nanoseconds()).trim_end_matches('0'));
        }
        if date != display.as_bytes() {
            io::stderr().write_all(
                &[
                    b"tar: Option --",
                    option.as_bytes(),
                    b": Treating date '",
                    date,
                    b"' as ",
                    display.as_bytes(),
                    b"\n",
                ]
                .concat(),
            )?;
        }
    }
    Ok(Some((t.seconds(), t.nanoseconds().into())))
}
