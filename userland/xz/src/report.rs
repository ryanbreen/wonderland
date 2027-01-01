//! xz(1) robot records and human-readable tables. Column widths and
//! version encoding follow the details and robot-details captures.
use super::*;
pub(super) fn ratio(c: u64, u: u64) -> String {
    let r = c as f64 / u as f64;
    if u == 0 || r > 9.999 {
        "---".into()
    } else {
        format!("{r:.3}")
    }
}
const SCALE_AT: u64 = 10_000;
pub(super) fn size(n: u64) -> String {
    let mut v = n as f64;
    for suffix in ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"] {
        // xz(1) listing uses bytes through four digits (see listing.out).
        if v < SCALE_AT as f64 {
            return if suffix == "B" {
                format!("{n} B")
            } else {
                format!("{v:.1} {suffix}")
            };
        }
        v /= 1024.0
    }
    unreachable!()
}
fn row(out: &mut impl Write, info: &Listing, name: &[u8]) -> io::Result<()> {
    let ratio = ratio(info.compressed, info.unpacked);
    write!(
        out,
        "{:5} {:7} {:>12} {:>12} {:>6}  {:7} ",
        info.streams,
        info.blocks,
        size(info.compressed),
        size(info.unpacked),
        ratio,
        info.check_names(",")
    )?;
    out.write_all(name)?;
    writeln!(out)
}
#[derive(Default)]
pub(super) struct Totals {
    files: usize,
    /// How many of them were opened.
    tried: usize,
    info: Listing,
    memory: usize,
    missing: bool,
    /// The first release of xz that reads every file.
    since: u32,
}
fn fields(s: &Listing) -> String {
    format!(
        "{}\t{}\t{}\t{}\t{}\t{}\t{}",
        s.streams,
        s.blocks,
        s.compressed,
        s.unpacked,
        ratio(s.compressed, s.unpacked),
        s.check_names(","),
        s.padding
    )
}
fn summary(m: usize, missing: bool, since: u32) -> String {
    let since = since.max(50_000_002);
    format!("{m}\t{}\t{since}", if missing { "no" } else { "yes" })
}
fn check(id: u8) -> String {
    Listing {
        checks: 1 << id,
        ..Listing::default()
    }
    .check_names(",")
}
fn verbose_size(n: u64) -> String {
    if n < SCALE_AT {
        size(n)
    } else {
        format!("{} ({n} B)", size(n))
    }
}
fn human(out: &mut impl Write, s: &Listing) -> io::Result<()> {
    writeln!(out, "  Streams:           {}", s.streams)?;
    writeln!(out, "  Blocks:            {}", s.blocks)?;
    writeln!(out, "  Compressed size:   {}", verbose_size(s.compressed))?;
    writeln!(out, "  Uncompressed size: {}", verbose_size(s.unpacked))?;
    writeln!(
        out,
        "  Ratio:             {}",
        ratio(s.compressed, s.unpacked)
    )?;
    writeln!(out, "  Check:             {}", s.check_names(", "))?;
    writeln!(out, "  Stream Padding:    {}", size(s.padding))
}
#[test]
fn verbose_sizes_include_exact_bytes() {
    let listing = Listing {
        compressed: 10_000,
        unpacked: 20_000,
        ..Listing::default()
    };
    let mut out = vec![];
    human(&mut out, &listing).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("Compressed size:   9.8 KiB (10000 B)\n"));
    assert!(text.contains("Uncompressed size: 19.5 KiB (20000 B)\n"));
}
impl Totals {
    pub(super) fn add(&mut self, path: &OsStr, c: &Command) -> io::Result<()> {
        let mut file = File::open(path)?;
        self.tried += 1;
        if c.verbose > 0 && !c.robot {
            // This comes before what is wrong with the file.
            let mut head = Vec::new();
            if self.tried > 1 {
                head.push(b'\n');
            }
            head.extend(shown(path.as_bytes()));
            writeln!(head, " ({}/{})", self.tried, c.files.len())?;
            let print = bu_sys::Stdout.write_all(&head);
            print.map_err(|e| io::Error::new(e.kind(), Unprinted::from(&e)))?;
        }
        let s = bu_xz::inspect(&mut file, c.verbose.max(0) as u8)?;
        let mut out = vec![];
        if c.robot {
            out.write_all(b"name\t")?;
            out.write_all(&shown(path.as_bytes()))?;
            writeln!(out, "\nfile\t{}", fields(&s))?;
        } else if c.verbose > 0 {
            human(&mut out, &s)?;
        } else {
            if self.files == 0 {
                writeln!(
                    out,
                    "Strms  Blocks   Compressed Uncompressed  Ratio  Check   Filename"
                )?
            }
            row(&mut out, &s, &shown(path.as_bytes()))?;
        }
        if c.verbose > 0 {
            self.details(&mut out, &s, c, &mut file)?
        }
        let print = bu_sys::Stdout.write_all(&out);
        print.map_err(|e| io::Error::new(e.kind(), Unprinted::from(&e)))?;
        self.files += 1;
        let t = &mut self.info;
        t.streams += s.streams;
        t.blocks += s.blocks;
        t.compressed = t.compressed.saturating_add(s.compressed);
        t.unpacked = t.unpacked.saturating_add(s.unpacked);
        t.padding += s.padding;
        t.checks |= s.checks;
        Ok(())
    }
    fn details(
        &mut self,
        out: &mut impl Write,
        s: &Listing,
        c: &Command,
        file: &mut File,
    ) -> io::Result<()> {
        if !c.robot {
            writeln!(out,"  Streams:\n    Stream    Blocks      CompOffset    UncompOffset        CompSize      UncompSize  Ratio  Check      Padding")?
        }
        let mut un = 0;
        for (i, st) in s.details.iter().enumerate() {
            let n = i + 1;
            let blocks = st.blocks;
            let off = st.offset;
            let (p, u, pad) = (st.compressed, st.unpacked, st.padding);
            let r = ratio(p, u);
            let id = check(st.check);
            if c.robot {
                writeln!(
                    out,
                    "stream\t{n}\t{blocks}\t{off}\t{un}\t{p}\t{u}\t{r}\t{id}\t{pad}"
                )?
            } else {
                writeln!(
                    out,
                    "{n:10}{blocks:10}{off:16}{un:16}{p:16}{u:16}{r:>7}  {id:9}{pad:9}"
                )?
            }
            un += u;
        }
        let extra = c.verbose >= 2;
        if !c.robot && s.blocks != 0 {
            write!(out,"  Blocks:\n    Stream     Block      CompOffset    UncompOffset       TotalSize      UncompSize  Ratio  Check")?;
            if extra {
                write!(
                    out,
                    "      CheckVal          Header  Flags        CompSize    MemUsage  Filters"
                )?
            }
            writeln!(out)?;
        }
        let (mut total, mut un, mut memory, mut missing, mut since) = (0, 0, 0, false, 50_000_002);
        for (i, st) in s.details.iter().enumerate() {
            let n = i + 1;
            let id = check(st.check);
            let mut off = st.offset + 12;
            for (j, b) in st.block_details(file).enumerate() {
                let b = b?;
                total += 1;
                let k = j + 1;
                let (p, u) = (b.size, b.unpacked);
                let r = ratio(p, u);
                if c.robot {
                    write!(
                        out,
                        "block\t{n}\t{k}\t{total}\t{off}\t{un}\t{p}\t{u}\t{r}\t{id}"
                    )?;
                    if extra {
                        write!(
                            out,
                            "\t{}\t{}\t{}\t{}\t{}\t{}",
                            b.check, b.header, b.flags, b.packed, b.memory, b.filters
                        )?
                    }
                } else {
                    write!(out, "{n:10}{k:10}{off:16}{un:16}{p:16}{u:16}{r:>7}  {id}")?;
                    if extra {
                        write!(
                            out,
                            "{:width$}{:16}{:8}  {:5}{:16}{:8} MiB  {}",
                            "",
                            b.check,
                            b.header,
                            b.flags,
                            b.packed,
                            b.memory.div_ceil(MIB),
                            b.filters,
                            width = 11usize.saturating_sub(id.len())
                        )?
                    }
                }
                writeln!(out)?;
                memory = memory.max(b.memory);
                since = since.max(b.since);
                missing |= b.flags != "cu";
                off += p;
                un += u;
            }
        }
        if extra {
            self.memory = self.memory.max(memory);
            self.missing |= missing;
            self.since = self.since.max(since);
            if c.robot {
                writeln!(out, "summary\t{}", summary(memory, missing, since))?
            } else {
                writeln!(out,"  Memory needed:     {} MiB\n  Sizes in headers:  {}\n  Minimum XZ Utils version: 5.{}.0",memory.div_ceil(MIB),if missing{"No"}else{"Yes"},since/10_000%1000)?
            }
        }
        Ok(())
    }
    pub(super) fn finish(&self, c: &Command) -> io::Result<()> {
        let mut out = io::BufWriter::new(bu_sys::Stdout);
        if c.robot && c.mode == Mode::List {
            write!(out, "totals\t{}\t{}", fields(&self.info), self.files)?;
            if c.verbose >= 2 {
                write!(out, "\t{}", summary(self.memory, self.missing, self.since))?
            }
            writeln!(out)?;
        } else if self.files > 1 {
            if c.verbose > 0 {
                writeln!(out, "\nTotals:\n  Number of files:   {}", self.files)?;
                human(&mut out, &self.info)?
            } else {
                writeln!(out,"-------------------------------------------------------------------------------")?;
                row(
                    &mut out,
                    &self.info,
                    format!("{} files", self.files).as_bytes(),
                )?
            }
        }
        out.flush()
    }
}

pub(super) fn info(name: &str, version: &str, c: &Command) -> ExitCode {
    let mut out = Report::default();
    match c.info {
        b'V' => {
            if c.robot {
                // xz(1), Robot mode, Version. Use our release number.
                let n = version
                    .split('.')
                    .fold(0, |n, part| n * 1000 + part.parse::<u64>().unwrap())
                    * 10
                    + 2;
                out.line(format_args!("XZ_VERSION={n}\nLIBLZMA_VERSION={n}"))
            } else {
                out.line(format_args!(
                    "{}\nbu-xz {version}",
                    bu_diag::version_line(name, version)
                ))
            }
        }
        b'M' => {
            let (ram, soft) = (options::ram(), options::soft_limit());
            let mt = match c.opt.mt_memory {
                0 => soft,
                n => n,
            };
            let mt = if c.decode == 0 { mt } else { mt.min(c.decode) };
            let cpus = bu_xz::processors();
            if c.robot {
                out.line(format_args!(
                    "{ram}\t{}\t{}\t{mt}\t{soft}\t{cpus}",
                    c.compress, c.decode
                ))
            } else {
                let bound = |n: usize| match n {
                    0 | usize::MAX => "Disabled".into(),
                    _ => format!("{} MiB ({n} B)", n.div_ceil(MIB)),
                };
                out.line(format_args!(
                    "Hardware information:
  Amount of physical memory (RAM):  {}
  Number of processor threads:      {cpus}

Memory usage limits:
  Compression:                      {}
  Decompression:                    {}
  Multi-threaded decompression:     {}
  Default for -T0:                  {}",
                    bound(ram),
                    bound(c.compress),
                    bound(c.decode),
                    bound(mt),
                    bound(soft)
                ))
            }
        }
        b'F' => out.0 = chain::help(),
        _ => {
            out.line(format_args!(
                "Usage: {name} [OPTION]... [FILE]...
Read a dash or no files from standard input.
  -z, -d, -t, -l       Compress, decode, verify, or list XZ indexes
  -c, --stdout         Send output to standard output
  -k, --keep           Leave the original file in place
  -f, --force          Replace existing destinations
  -S, --suffix=SUF     Choose a filename ending
  -F, --format=TYPE    auto, xz, lzma, raw, or lzip (decode only)
  -C, --check=TYPE     none, crc32, crc64, or sha256
  -0 to -9, -e         Choose a preset and optionally search longer
  -T, --threads=N      Set workers (0 selects automatically)
  -M, --memlimit=SIZE  Limit memory for coding
  -q, -v, -Q           Reduce messages, show details, or clear warning status
  -h, -H, -V           Print help, longer help, or the version"
            ));
            if c.info == b'H' {
                out.line(format_args!(
                    "  --files[=FILE]       Read newline-terminated names
  --files0[=FILE]      Read NUL-terminated names
  --single-stream      Stop at the first stream boundary
  --ignore-check       Skip the payload checksum
  --no-sparse          Write zero runs in full
  --no-sync            Leave it to the system when to write to the disk
  --block-size=SIZE    Bound the size of each XZ block
  --block-list=LIST    Set successive block lengths, each as SIZE or N:SIZE
                       with the filters of --filtersN
  --flush-timeout=MS   Flush pending LZMA2 data on idle input
  --filters=CHAIN      Set all filters at once
  --filters1=CHAIN to --filters9=CHAIN
                       Set the filters that --block-list names
  --filters-help       Show the filters, their settings, and what they take
  --lzma1, --lzma2     Set preset, dict, lc, lp, pb, mode, nice, mf, or depth
  --x86, --arm, --armthumb, --arm64, --powerpc, --ia64, --sparc, --riscv
                       Make machine code pack smaller, with an optional
                       start=ADDRESS
  --delta[=dist=N]     Difference bytes N positions apart
  --memlimit-compress, --memlimit-decompress, --memlimit-mt-decompress
                       Set individual memory budgets in bytes or percent
  --no-adjust          Preserve compression settings under memory pressure
  --robot              Write machine-readable reports
  --info-memory        Display processor and memory limits"
                ))
            }
        }
    }
    match bu_sys::Stdout.write_all(out.0.as_bytes()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            unprinted(name, &e);
            ExitCode::FAILURE
        }
    }
}
#[derive(Default)]
struct Report(String);
impl Report {
    fn line(&mut self, text: std::fmt::Arguments) {
        self.0 += &format!("{text}\n");
    }
}
/// A failure to print a listing or a report.
#[derive(Debug)]
pub(super) struct Unprinted(String);
impl From<&io::Error> for Unprinted {
    fn from(e: &io::Error) -> Self {
        Self(bu_diag::file_error(e))
    }
}
impl std::fmt::Display for Unprinted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Writing to standard output failed: {}", self.0)
    }
}
impl std::error::Error for Unprinted {}
pub(super) fn unprinted(name: &str, error: &io::Error) {
    if error.kind() != io::ErrorKind::BrokenPipe {
        bu_sys::eprintln!("{name}: {}", Unprinted::from(error));
    }
}
