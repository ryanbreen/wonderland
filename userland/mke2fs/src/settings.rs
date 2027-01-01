//! What the options and mke2fs.conf ask for.
use super::*;
use extended::Extended;

/// Sets the features to a list: with a caret, one is removed.
fn edit(words: &mut [usize; 3], list: &str) -> Result<()> {
    // Those that change nothing but their bit, or that `bu_ext2` lays out.
    const SUPPORTED: [usize; 3] = [
        features::JOURNAL
            | features::EXT_ATTR
            | features::RESIZE
            | features::DIR_INDEX
            | features::SPARSE_2
            | features::FAST_COMMIT
            | features::STABLE_INODES
            | features::ORPHAN_FILE,
        features::FILETYPE
            | features::JOURNAL_DEVICE
            | features::META_BG
            | features::EXTENTS
            | features::WIDE
            | features::FLEX
            | features::EA_INODE
            | features::SEED
            | features::MMP
            | features::LARGE_DIR
            | features::ENCRYPT
            | features::CASEFOLD
            | features::INLINE,
        features::SPARSE
            | features::LARGE_FILE
            | features::HUGE_FILE
            | features::GROUP_SUMS
            | features::DIR_NLINK
            | features::EXTRA_ISIZE
            | features::METADATA_SUMS
            | features::CLUSTERS
            | features::QUOTA
            | features::PROJECT
            | features::VERITY,
    ];
    for word in list.split([',', ' ']).filter(|word| !word.is_empty()) {
        if word.eq_ignore_ascii_case("none") {
            *words = [0; 3];
            continue;
        }
        let name = word.trim_start_matches('^');
        let (word_of, bit) = bu_ext2::feature(name)
            .ok_or_else(|| plain(format!("Invalid filesystem option set: {list}")))?;
        if name.len() < word.len() {
            words[word_of] &= !bit;
        } else if SUPPORTED[word_of] & bit == 0 {
            return Err(Error::other(format!("the {name} feature is not supported")));
        } else {
            words[word_of] |= bit;
        }
    }
    Ok(())
}

pub struct Settings<'a> {
    /// The type that -t names, or the name of the program.
    kind: Option<&'a str>,
    usage: Option<&'a str>,
    /// Bytes of a block, or the least of them where it is negative.
    size: Option<i64>,
    /// Bytes of a cluster.
    cluster: Option<usize>,
    inode: Option<&'a str>,
    count: Option<usize>,
    ratio: Option<usize>,
    per: Option<usize>,
    flex: Option<usize>,
    /// The folder whose files go on it.
    folder: Option<&'a OsStr>,
    /// The file for what is overwritten, or an empty name for the usual one.
    pub undo: Option<&'a OsStr>,
    /// The file that lists damaged blocks, and how often a test for them was asked for.
    pub damaged: Option<&'a OsStr>,
    pub scans: usize,
    /// Whether to write superblocks and descriptors alone.
    pub only: bool,
    /// Whether to have a journal at any rate, and of how many MiB.
    journal: bool,
    megabytes: Option<usize>,
    /// The block or the byte that it begins at, and the device that has it.
    from: Option<(usize, bool)>,
    device: Option<&'a str>,
    apart: Option<([u8; 16], usize)>,
    fast: Option<usize>,
    /// Every -O and every -E, in their order.
    features: Vec<&'a str>,
    extended: Vec<&'a str>,
    errors: Option<usize>,
    creator: Option<&'a str>,
    percent: Option<f64>,
    label: &'a [u8],
    mounted: &'a [u8],
    uuid: Option<&'a OsStr>,
    verbose: bool,
    path: &'a OsStr,
    pub conf: Conf,
    more: Extended,
}

const ACTIONS: [&str; 3] = ["continue", "remount-ro", "panic"];
const JOURNAL_OPTIONS: &str = "
Bad journal options specified.

Journal options are separated by commas, and may take an argument which
\tis set off by an equals ('=') sign.

Valid journal options are:
\tsize=<journal size in megabytes>
\tdevice=<journal device>
\tlocation=<journal location>
\tfast_commit_size=<fast commit area size in kilobytes>

The journal size must be between 1024 and 10240000 filesystem blocks.
";

impl<'a> Settings<'a> {
    pub fn parse(name: &'a str, p: &Parsed<'a>, kind: Option<&'a str>) -> Result<Self> {
        let mut set = Self {
            kind: kind.or_else(|| name.strip_prefix("mkfs.")),
            usage: None,
            size: None,
            cluster: None,
            inode: None,
            count: None,
            ratio: None,
            per: None,
            flex: None,
            folder: None,
            undo: None,
            damaged: None,
            scans: 0,
            only: false,
            journal: false,
            megabytes: None,
            from: None,
            device: None,
            apart: None,
            fast: None,
            features: Vec::new(),
            extended: Vec::new(),
            errors: None,
            creator: None,
            percent: None,
            label: b"",
            mounted: b"",
            uuid: None,
            verbose: false,
            path: OsStr::new(""),
            conf: Conf::default(),
            more: Extended::default(),
        };
        for o in &p.options {
            let value = o.value.unwrap_or_default();
            let shown = value.to_string_lossy();
            let s = value.to_str().unwrap_or("\u{fffd}");
            let invalid = |what: &str| Error::other(format!("{what} - {shown}"));
            match o.name {
                "t" | "T" => {
                    if p.options
                        .iter()
                        .filter(|other| other.name == o.name)
                        .count()
                        > 1
                    {
                        let text = format!("The -{} option may only be used once", o.name);
                        return Err(Error::other(text));
                    }
                    match o.name {
                        "t" => set.kind = Some(s),
                        _ => set.usage = Some(s),
                    }
                }
                "O" => set.features.push(s),
                "E" => set.extended.push(s),
                "R" => {
                    writeln!(
                        bu_sys::messages(),
                        "{name}: '-R' is deprecated, use '-E' instead"
                    )?;
                    set.extended.push(s);
                }
                "o" => set.creator = Some(s),
                "U" => set.uuid = Some(value),
                "M" => set.mounted = value.as_bytes(),
                "j" => set.journal = true,
                "v" => set.verbose = true,
                "J" => {
                    for word in s.split(',').filter(|word| !word.is_empty()) {
                        set.journal = true;
                        match word.split_once('=') {
                            Some(("size", n)) if n.parse::<usize>().is_ok() => {
                                set.megabytes = n.parse().ok().filter(|&n| n > 0);
                            }
                            Some(("fast_commit_size", n)) if n.parse::<usize>().is_ok() => {
                                set.fast = n.parse().ok().filter(|&n| n > 0);
                            }
                            Some(("device", device)) if !device.is_empty() => {
                                set.device = Some(device);
                            }
                            Some(("location", text)) if bu_ext2::location(text).is_some() => {
                                set.from = bu_ext2::location(text);
                            }
                            _ => return Err(plain(JOURNAL_OPTIONS)),
                        }
                    }
                }
                "L" => {
                    set.label = value.as_bytes();
                    if set.label.len() > 16 {
                        set.label = &set.label[..16];
                        let start = b"Warning: label too long; will be truncated to '";
                        bu_sys::messages().write_all(&[start, set.label, b"'\n\n"].concat())?;
                    }
                }
                "m" => {
                    let percent = s.parse().ok().filter(|n| (0.0..=50.0).contains(n));
                    let wrong = || invalid("invalid reserved blocks percent");
                    set.percent = Some(percent.ok_or_else(wrong)?);
                }
                "b" => {
                    let (sign, digits) = match s.strip_prefix('-') {
                        Some(digits) => (-1, digits),
                        None => (1, s),
                    };
                    let least = length(digits, 1).map(|n| sign * n as i64).filter(|n| {
                        n.unsigned_abs().is_power_of_two()
                            && (1024..=65536).contains(&n.unsigned_abs())
                    });
                    let size = least.ok_or_else(|| invalid("invalid block size"))?;
                    if size > 4096 {
                        let text = format!("blocksize {size} not usable on most systems");
                        writeln!(bu_sys::messages(), "Warning: {text}.")?;
                    }
                    set.size = Some(size);
                }
                "C" => {
                    let size = length(s, 1).filter(|n| (2048..=1 << 28).contains(n));
                    let size = size.ok_or_else(|| invalid("invalid cluster size"))?;
                    set.cluster = Some(1 << size.ilog2());
                }
                "N" => {
                    let count = s.parse().map_err(|_| invalid("bad num inodes"))?;
                    set.count = Some(count).filter(|&n| n > 0);
                }
                "i" => {
                    set.ratio = s.parse().ok().filter(|n| (1024..=1 << 26).contains(n));
                    if set.ratio.is_none() {
                        return Err(Error::other(format!(
                            "invalid inode ratio {shown} (min 1024/max 67108864)"
                        )));
                    }
                }
                "I" => {
                    s.parse::<usize>()
                        .map_err(|_| invalid("invalid inode size"))?;
                    set.inode = Some(s);
                }
                "g" => {
                    let wrong = |_| Error::other("Illegal number for blocks per group");
                    let per: usize = s.parse().map_err(wrong)?;
                    if per % 8 != 0 {
                        return Err(Error::other("blocks per group must be multiple of 8"));
                    }
                    set.per = Some(per).filter(|&n| n > 0);
                }
                "G" => {
                    let wrong = |_| Error::other("Illegal number for flex_bg size");
                    let flex: usize = s.parse().map_err(wrong)?;
                    if !flex.is_power_of_two() || flex >= 1 << 31 {
                        return Err(Error::other("flex_bg size must be a power of 2"));
                    }
                    set.flex = Some(flex);
                }
                "e" => {
                    let known = ACTIONS.iter().position(|&k| k == s);
                    set.errors = Some(known.ok_or_else(|| invalid("bad error behavior"))? + 1);
                }
                "c" => set.scans += 1,
                "l" => set.damaged = Some(value),
                "S" => set.only = true,
                "d" => set.folder = Some(value),
                "z" => set.undo = Some(value),
                "r" if s.parse().is_ok_and(|n: usize| n > 0) => {
                    extended::revision(s)?;
                }
                "r" if s.parse::<usize>().is_err() => return Err(invalid("bad revision level")),
                "r" => {
                    return Err(Error::other(
                        "the -r option has been removed.\n\nIf you really need compatibility \
                         with pre-1995 Linux systems, use the\ncommand-line option \"-E \
                         revision=0\".\n",
                    ))
                }
                _ => {}
            }
        }
        if set.only && set.folder.is_some() {
            return Err(Error::other(
                "-S leaves what is there, and cannot stand with -d",
            ));
        }
        if set.only && set.scans > 1 {
            return Err(Error::other(
                "-cc writes over what -S leaves there; use -c with it",
            ));
        }
        Ok(set)
    }

    /// Bytes that a size without a unit counts.
    pub fn unit(&self) -> usize {
        match self.size {
            Some(size) if size > 0 => size as usize,
            _ => 1024,
        }
    }

    fn system(&self) -> Result<usize> {
        let Some(text) = self.creator.or_else(|| self.conf.usual("creator_os")) else {
            return Ok(0);
        };
        CREATORS
            .iter()
            .position(|known| *known != "Masix" && known.eq_ignore_ascii_case(text))
            .or_else(|| text.parse().ok())
            .ok_or_else(|| Error::other(format!("unknown os - {text}")))
    }

    /// The files that go on it, read before the image is touched.
    pub fn source(&self, image: Option<(u64, u64)>) -> Result<Option<Source>> {
        let Some(folder) = self.folder else {
            return Ok(None);
        };
        let folder = Path::new(folder);
        let is_file = std::fs::metadata(folder).is_ok_and(|meta| !meta.is_dir());
        if folder == Path::new("-") || is_file {
            let text = "the option -d needs a folder; an archive is not supported";
            return Err(Error::other(text));
        }
        Source::read(folder, !extended::is_plain(&self.extended), image).map(Some)
    }
    /// Whether an option of the type or one of -E keeps attributes out.
    pub fn is_plain(&self) -> bool {
        self.more.plain
    }
    /// The byte of the disk that the filesystem starts at. The type can have one too,
    /// which counts from `format` on.
    pub fn offset(&self) -> usize {
        self.more
            .offset
            .unwrap_or_else(|| extended::offset(&self.extended))
    }
    /// The folder for the file of -z that mke2fs.conf names, and whether it asks for one
    /// at any rate.
    pub fn undo_folder(&self) -> Result<(Option<&str>, bool)> {
        let force = self.conf.truth("force_undo")? == Some(true);
        Ok((self.conf.usual("undo_dir"), force))
    }

    /// Find the types that say how this filesystem is made.
    pub fn choose(
        &mut self,
        path: &'a OsStr,
        conf: Conf,
        bytes: usize,
        out: &mut impl Write,
        force: bool,
    ) -> Result<()> {
        self.path = path;
        self.conf = conf;
        let device = path.to_str().unwrap_or_default();
        let system = self.system()?;
        // The Hurd has ext2 unless it is told.
        let usual = |conf| Conf::usual(conf, "fs_type").filter(|_| system != 1);
        let kind = self
            .kind
            .or_else(|| self.conf.device(device, "fs_type"))
            .or_else(|| usual(&self.conf))
            .unwrap_or(if self.journal { "ext3" } else { "ext2" })
            .to_owned();
        if kind != "ext2" && !self.conf.defines(&kind) {
            writeln!(
                out,
                "\nYour mke2fs.conf file does not define the {kind} filesystem type."
            )?;
            if matches!(kind.as_str(), "ext3" | "ext4" | "ext4dev") {
                let text = "You probably need to install an updated mke2fs.conf file.\n";
                writeln!(out, "{text}")?;
            }
            if !force {
                writeln!(out, "Aborting...")?;
                return Err(stopped());
            }
        }
        let by_size = match bytes {
            n if n < 3 << 20 => "floppy",
            n if n < 512 << 20 => "small",
            n if n < 4 << 40 => "default",
            n if n < 16 << 40 => "big",
            _ => "huge",
        };
        let usage = self.usage;
        let usage = usage.or_else(|| self.conf.device(device, "usage_types"));
        let mut types = vec![kind];
        for word in usage.unwrap_or(by_size).split(',') {
            if matches!(word, "" | "default") {
                continue;
            }
            if self.conf.defines(word) {
                types.push(word.to_owned());
            } else {
                let text = format!("the fs_type {word} is not defined in mke2fs.conf");
                writeln!(bu_sys::messages(), "\nWarning: {text}\n")?;
            }
        }
        if system == 1 && self.conf.defines("hurd") {
            types.push("hurd".into());
        }
        if self.verbose && self.is_journal() {
            writeln!(out, "fs_types for mke2fs.conf resolution: 'journal'")?;
        } else if self.verbose {
            let list: Vec<_> = types.iter().map(|word| format!("'{word}'")).collect();
            let list = list.join(", ");
            writeln!(out, "fs_types for mke2fs.conf resolution: {list}")?;
        }
        self.conf.types = types;
        if self.conf.truth("make_hugefiles")? == Some(true) {
            let text = "make_hugefiles in mke2fs.conf is not supported";
            return Err(Error::other(text));
        }
        if let Some(text) = self.conf.text("journal_location") {
            let wrong = || Error::other(format!("invalid journal_location - {text}"));
            let usual = bu_ext2::location(text).ok_or_else(wrong)?;
            self.from.get_or_insert(usual);
        }
        Ok(())
    }

    /// The device that has the journal.
    pub fn device(&self) -> Option<&'a str> {
        self.device
    }
    /// Whether the new device is only a journal.
    fn is_journal(&self) -> bool {
        let words = self.features.iter().flat_map(|list| list.split([',', ' ']));
        let words = words.map(|word| word.to_ascii_lowercase());
        words.fold(false, |is, word| match word.as_str() {
            "journal_dev" => true,
            "^journal_dev" | "none" => false,
            _ => is,
        })
    }
    /// The device that has the journal, whose blocks have the size of those here.
    pub fn apart(&mut self, out: &mut impl Write, quiet: bool) -> Result<Option<Apart>> {
        let Some(name) = self.device else {
            return Ok(None);
        };
        let failed = |e: Error| {
            let why = bu_diag::file_error(&e);
            Error::other(format!("{why} while trying to open journal device {name}"))
        };
        let place = Apart::place(OsStr::new(name))
            .ok_or_else(|| Error::other(format!("Unable to resolve '{name}'")))?;
        let journal = match self.size {
            Some(size) if size > 0 => Apart::open(&place, size as usize),
            _ => Apart::find(&place),
        };
        let journal = journal.map_err(failed)?;
        if self.size.is_none_or(|size| size < 0) {
            if !quiet {
                writeln!(out, "Using journal device's blocksize: {}", journal.size)?;
            }
            self.size = Some(journal.size as i64);
        }
        self.apart = Some((journal.uuid, journal.number));
        Ok(Some(journal))
    }

    /// Bytes of a block, on a device with sectors of a size.
    fn block(&self, sector: usize) -> Result<usize> {
        let asked = self.size.unwrap_or(-1);
        if asked > 0 {
            if (asked as usize) < sector {
                return Err(Error::other(
                    "Invalid argument while setting blocksize; too small for device\n",
                ));
            }
            return Ok(asked as usize);
        }
        let usual = match self.conf.number("blocksize")?.unwrap_or(4096) {
            n if n > 0 => 1 << n.ilog2(),
            n => n.unsigned_abs().next_power_of_two().max(4096) as usize,
        };
        let size = usual.max(asked.unsigned_abs() as usize).max(sector);
        if !(1024..=65536).contains(&size) {
            return Err(Error::other(format!("invalid block size - {size}")));
        }
        Ok(size)
    }

    /// The three words of features.
    fn features(&self, hurd: bool, quiet: bool, out: &mut impl Write) -> Result<[usize; 3]> {
        use features::*;
        const USUAL: &str = "sparse_super,large_file,filetype,resize_inode,dir_index";
        let mut words = [0; 3];
        edit(&mut words, self.conf.text("base_features").unwrap_or(USUAL))?;
        for list in self.conf.each("features") {
            edit(&mut words, list)?;
        }
        let by_type = words;
        if self.features.is_empty() {
            edit(
                &mut words,
                self.conf.text("default_features").unwrap_or_default(),
            )?;
        } else {
            edit(&mut words, &self.features.join(","))?;
        }
        if hurd {
            // The Hurd reads what these name as something else.
            words[1] &= !(FILETYPE | SEED);
            words[2] &= !(HUGE_FILE | METADATA_SUMS);
        }
        if self.journal {
            words[0] |= JOURNAL;
        }
        // What the type had, and what lost its ground since, goes too.
        if words[0] & JOURNAL == 0 && words[0] & ORPHAN_FILE != 0 {
            if by_type[0] & ORPHAN_FILE == 0 {
                let text = "cannot set orphan_file feature without a journal.";
                return Err(Error::other(text));
            }
            words[0] &= !ORPHAN_FILE;
        }
        if words[2] & METADATA_SUMS == 0 && words[1] & SEED != 0 {
            if by_type[1] & SEED == 0 {
                let text = "The metadata_csum_seed feature requires the metadata_csum feature.";
                writeln!(out, "{text}")?;
                return Err(stopped());
            }
            words[1] &= !SEED;
        }
        if words[0] & RESIZE != 0 && words[1] & META_BG != 0 {
            return Err(two_ways_to_grow());
        }
        if words[1] & (WIDE | EXTENTS) == WIDE {
            let text = "Extents MUST be enabled for a 64-bit filesystem.  Pass -O extents to \
                        rectify.";
            writeln!(out, "{text}")?;
            return Err(stopped());
        }
        if words[2] & CLUSTERS != 0 && words[1] & EXTENTS == 0 {
            let text = "Can't support bigalloc feature without extents feature";
            return Err(Error::other(text));
        }
        if words[2] & VERITY != 0 && words[1] & EXTENTS == 0 {
            let text =
                "Extents MUST be enabled for fs-verity support.  Pass -O extents to rectify.";
            writeln!(out, "{text}")?;
            return Err(stopped());
        }
        if words[2] & METADATA_SUMS != 0 {
            // It has checksums of its own for the groups.
            words[2] &= !GROUP_SUMS;
            if words[1] & EXTENTS == 0 && !quiet {
                writeln!(
                    out,
                    "Extents are not enabled.  The file extent tree can be checksummed, whereas \
                     block maps cannot.  Not enabling extents reduces the coverage of metadata \
                     checksumming.  Pass -O extents to rectify."
                )?;
            }
            if words[1] & WIDE == 0 && !quiet {
                writeln!(
                    out,
                    "64-bit filesystem support is not enabled.  The larger fields afforded by \
                     this feature enable full-strength checksumming.  Pass -O 64bit to rectify."
                )?;
            }
        }
        Ok(words)
    }

    /// Settle everything, for a filesystem of this many bytes, or of what a disk of so
    /// many has from the offset on.
    pub fn format(
        &mut self,
        (asked, there): (Option<usize>, usize),
        sector: usize,
        quiet: bool,
        out: &mut impl Write,
        force: bool,
    ) -> Result<Format<'a>> {
        let size = self.block(sector)?;
        // sysconf(3): _SC_PAGESIZE.
        let page = match bu_sys::configuration::system(30)? {
            Some(page) if page > 0 => page as usize,
            _ => 4096,
        };
        if size > page {
            let text = format!("{size}-byte blocks too big for system (max {page})");
            if force {
                writeln!(bu_sys::messages(), "Warning: {text}, forced to continue")?;
            } else {
                writeln!(bu_sys::messages(), "mke2fs: {text}")?;
                proceed(out, &self.conf)?;
            }
        }
        // Only a type has these.
        let options = self.conf.each("options").last().unwrap_or_default();
        // The original forgets all but the last -E. It would then write from the
        // start of a disk that an earlier one gives an offset on.
        let lists = [&[options], self.extended.as_slice()].concat();
        let start = extended::offset(&lists);
        let blocks = match asked {
            Some(bytes) => bytes / size,
            None => there.saturating_sub(start) / size,
        };
        let creator = self.system()?;
        let [compat, mut incompat, mut restrict] = self.features(creator == 1, quiet, out)?;
        self.more = extended::parse(&lists, blocks, size)?;
        if asked.is_none() && self.more.offset.is_some() {
            if start >= there {
                let text = format!("the offset {start} is past the end of the device");
                return Err(Error::other(text));
            }
            let text = "Warning: offset specified without an explicit file system size.\n\
                        Creating a file system with";
            let end = "blocks but this might\nnot be what you want.\n";
            writeln!(bu_sys::messages(), "\n{text} {blocks} {end}")?;
        }
        let conf = &self.conf;
        let asked = match self.inode {
            Some(text) => Some(text.parse().map_err(Error::other)?),
            None => conf.number("inode_size")?,
        };
        let inode = asked.unwrap_or(128);
        if !(128..=size as i64).contains(&inode) || !(inode as u64).is_power_of_two() {
            return Err(Error::other(format!(
                "invalid inode size {inode} (min 128/max {size})"
            )));
        }
        if asked == Some(128) && creator != 1 && conf.truth("warn_y2038_dates")? != Some(false) {
            let text = "128-byte inodes cannot handle dates beyond 2038 and are deprecated";
            writeln!(out, "{text}")?;
        }
        let clusters = restrict & features::CLUSTERS != 0;
        let bytes = match (self.cluster, clusters) {
            (Some(_), false) => {
                let text = "specifying a cluster size requires the bigalloc feature";
                return Err(Error::other(text));
            }
            (None, false) => size,
            (Some(bytes), true) => bytes,
            (None, true) => match conf.number("cluster_size")? {
                Some(n) if n > 0 => 1 << n.ilog2(),
                _ => size * 16,
            },
        };
        if bytes < size {
            let text = "The cluster size may not be smaller than the block size.\n";
            return Err(Error::other(text));
        }
        // mke2fs(8) of the original has this limit as well, and nothing mounts more.
        if bytes > 1 << 28 {
            return Err(Error::other("The cluster size may not be above 256 MiB.\n"));
        }
        if bytes > 16 * size {
            let text = "Warning: bigalloc file systems with a cluster size greater than\n\
                        16 times the block size is considered experimental";
            writeln!(bu_sys::messages(), "\n{text}")?;
        }
        if inode == 128 && incompat & features::INLINE != 0 {
            let text = "128 byte inodes are too small for inline data; specify larger size";
            return Err(Error::other(text));
        }
        let ratio = match (self.ratio, conf.number("inode_ratio")?) {
            (Some(ratio), _) => ratio,
            (_, None) => bytes.max(8192),
            // A cluster holds no more than one inode's worth of a file.
            (_, Some(n)) if (0..=1 << 26).contains(&n) => bytes.max(n as usize),
            (_, Some(n)) => {
                return Err(Error::other(format!(
                    "invalid inode ratio {n} (min 1024/max 67108864)"
                )))
            }
        };
        let mut quotas = self.more.quotas.unwrap_or([true, true, false]);
        if quotas[2] {
            restrict |= features::PROJECT;
        }
        quotas[2] = restrict & features::PROJECT != 0;
        if inode == 128 && restrict & features::PROJECT != 0 {
            let text = "128 byte inodes are too small for project quota";
            return Err(Error::other(text));
        }
        if self.more.encoding {
            incompat |= features::CASEFOLD;
        }
        let folds = incompat & features::CASEFOLD != 0;
        if self.more.strict.is_some() && !folds {
            let text = "error: An encoding must be explicitly specified when passing \
                        encoding-flags";
            return Err(plain(text));
        }
        let percent = match self.percent {
            Some(percent) => percent,
            None => {
                let share = conf.share("reserved_ratio")?.unwrap_or(5.);
                if !(0.0..=50.0).contains(&share) {
                    let text = format!("invalid reserved blocks percent - {share:.6}");
                    return Err(Error::other(text));
                }
                share
            }
        };
        if self
            .per
            .is_some_and(|n| !(256..=(8 * size).min(65528)).contains(&n))
        {
            return Err(Error::other("blocks per group count out of range"));
        }
        let flexible = incompat & features::FLEX != 0;
        if self.flex.is_some() && !flexible {
            let text = "Flex_bg feature not enabled, so flex_bg size may not be specified";
            return Err(Error::other(text));
        }
        let flex = match self.flex {
            Some(flex) => flex as i64,
            None => conf.number("flex_bg_size")?.unwrap_or(16),
        };
        if flexible && !(flex > 0 && (flex as u64).is_power_of_two() && flex < 1 << 31) {
            return Err(Error::other("flex_bg size must be a power of 2"));
        }
        let journal = match self.megabytes {
            None => None,
            Some(n) => {
                let count = n.saturating_mul(1 << 20) / size;
                if !(1024..=10_240_000).contains(&count) {
                    return Err(plain(format!(
                        "\nThe total requested journal size is {count} blocks; it must be\n\
                         between 1024 and 10240000 blocks.  Aborting."
                    )));
                }
                if count > blocks / 2 {
                    let text = "\nTotal journal size too big for filesystem.";
                    return Err(plain(text));
                }
                Some(count)
            }
        };
        let fast = match self.fast {
            None => None,
            Some(n) => {
                let count = n.saturating_mul(1024).div_ceil(size);
                if count > blocks / 2 {
                    let text = "\nTotal journal size too big for filesystem.";
                    return Err(plain(text));
                }
                Some(count)
            }
        };
        let from = self
            .from
            .map(|(at, bytes)| if bytes { at / size } else { at });
        if from.is_some_and(|at| at >= blocks) {
            let text = "The location of the journal is not in the filesystem.";
            return Err(plain(format!("\n{text}")));
        }
        let errors = match (self.errors, conf.text("errors")) {
            (Some(errors), _) => errors,
            (_, None) => 1,
            (_, Some(text)) => {
                let known = ACTIONS.iter().position(|&k| k == text);
                let wrong = || Error::other(format!("bad error behavior in profile - {text}"));
                known.ok_or_else(wrong)? + 1
            }
        };
        let hash = match conf.text("hash_alg") {
            None => 1,
            Some(text) => ["legacy", "half_md4", "tea"]
                .iter()
                .position(|&k| k == text)
                .ok_or_else(|| Error::other(format!("invalid hash_alg in mke2fs.conf - {text}")))?,
        };
        let text = conf.text("default_mntopts").unwrap_or("acl,user_xattr");
        let options = bu_ext2::mount_options(0, text)
            .ok_or_else(|| plain(format!("Invalid mount option set: {text}")))?;
        let uuid = match self.uuid.map(OsStr::as_bytes) {
            // A random one is unique too, and does not reveal the hardware
            // address that a time-based one holds.
            None | Some(b"random" | b"time") => random_uuid()?,
            Some(b"clear" | b"null") => Uuid([0; 16]),
            Some(text) => Uuid::parse(text).ok_or_else(|| {
                let path = self.path.to_string_lossy();
                let text = String::from_utf8_lossy(text);
                plain(format!("{path}: could not parse UUID: {text}\n"))
            })?,
        };
        let more = &self.more;
        let switch = |given: Option<bool>, name, usual| -> Result<bool> {
            Ok(match given {
                Some(on) => on,
                None => conf.truth(name)?.unwrap_or(usual),
            })
        };
        let format = Format {
            size,
            inode: inode as usize,
            blocks,
            cluster: bytes / size,
            count: self.count,
            ratio,
            per: self.per,
            flex: flex as usize,
            packed: switch(more.packed, "packed_meta_blocks", false)?,
            copies: more.copies.unwrap_or(2),
            compat,
            incompat,
            restrict,
            errors,
            creator,
            mounted: self.mounted,
            options,
            percent,
            label: self.label,
            uuid,
            seed: match more.seed {
                Some(seed) => seed,
                None => random_uuid()?,
            },
            hash,
            time: time()?,
            latest: std::env::var_os("SOURCE_DATE_EPOCH")
                .is_some()
                .then(time)
                .transpose()?,
            journal,
            from,
            apart: self.apart,
            orphans: more.orphans,
            fast,
            // The one that there is, by its number.
            encoding: (usize::from(folds), usize::from(more.strict == Some(true))),
            quotas,
            interval: more.interval,
            host: bu_sys::system_fields()?[1].as_bytes().to_vec(),
            disk: self.path.as_bytes().to_vec(),
            growth: more.growth,
            stride: more.stride,
            stripe: more.stripe,
            owner: more.owner.unwrap_or_default(),
            permissions: more.permissions.unwrap_or(0o755),
            test: more.test,
            checks: conf.truth("enable_periodic_fsck")? == Some(true),
            lazy_tables: switch(more.lazy_tables, "lazy_itable_init", clears_tables())?,
            damaged: Vec::new(),
            only: self.only,
            lazy_journal: switch(more.lazy_journal, "lazy_journal_init", false)?,
        };
        // Room to grow brings resize_inode back.
        if incompat & features::META_BG != 0 && format.keeps_room() {
            return Err(two_ways_to_grow());
        }
        Ok(format)
    }
    pub fn discard(&self) -> Result<bool> {
        Ok(match self.more.discard {
            Some(on) => on,
            None => self.conf.truth("discard")?.unwrap_or(true),
        })
    }
    pub fn is_zeroed(&self) -> bool {
        self.more.zeroed
    }
}

fn two_ways_to_grow() -> Error {
    plain(
        "The resize_inode and meta_bg features are not compatible.\n\
         They can not be both enabled simultaneously.",
    )
}

/// Whether the kernel clears the inode tables that were left for it.
fn clears_tables() -> bool {
    match std::env::consts::OS {
        "linux" => Path::new("/sys/fs/ext4/features/lazy_itable_init").exists(),
        "breenix" => false,
        // The image goes elsewhere.
        _ => true,
    }
}

fn time() -> Result<usize> {
    match std::env::var("SOURCE_DATE_EPOCH") {
        Ok(text) => text
            .parse()
            .map_err(|_| Error::other(format!("invalid SOURCE_DATE_EPOCH - {text}"))),
        Err(_) => bu_ext2::now(),
    }
}
