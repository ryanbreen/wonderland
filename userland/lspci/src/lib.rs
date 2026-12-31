//! lspci(8), pcilib(7). The kernel supplies raw configuration bytes and says
//! which driver has each function (Breenix: kernel/src/fs/procfs/bus.rs).
#![forbid(unsafe_code)]
mod access;
mod config;
mod lookup;
mod map;
mod names;
mod newer;
mod older;
mod read;
mod registers;
mod select;
mod tree;
mod vpd;
use bu_opt::{Arg::Flag, Spec};
use access::Method;
use names::{Mode, Names};
use read::Function;
use std::{
    borrow::Cow,
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

const HELP: &str = "Usage: lspci [OPTION]...
List PCI functions in address order.
  -mm      print fields in quotes, for scripts
  -m       the older form of -mm
  -t       draw the buses and bridges as a tree
  -v       add configuration details, and include -k
  -vv      decode the registers and the capabilities too, and -vvv shows
           also what is switched off
  -k       include the subsystem, the bound driver, and the kernel modules
  -x       add the standard header in hexadecimal
  -xxx     add all 256 bytes, and -xxxx all 4096
  -b       show addresses and interrupts as the registers give them
  -D       always print the domain
  -P       print the bridges on the way to each function, -PP with their buses
  -n       print bare numeric codes
  -nn      put numeric codes in brackets after the names
  -s [[[DOMAIN]:]BUS:][SLOT][.FUNCTION]
           list only what is at that address
  -d [VENDOR]:[DEVICE][:CLASS[:INTERFACE]]
           list only what has those codes
  -M       map the buses: what each bridge leads to, and what is wrong with it
  -q       ask over the network for names that the list does not have, and
           keep them; -qq forgets those that were kept
  -Q       ask also for names that the list has
  -i FILE  read names from FILE instead of the system's pci.ids
  -p FILE  read which modules drive what from FILE, a modules.pcimap
  -F FILE  read the functions from FILE, as -x prints them
  -A WAY   how to read the functions; -A help lists the ways
  -O NAME=VALUE
           set a parameter; -O help lists them
  -G       say on standard error what is read
";

const OPTIONS: [Spec; 23] = [
    Spec::short_only("verbose", 'v'),
    Spec::short_only("kernel", 'k'),
    Spec::short_only("numeric", 'n'),
    Spec::short_only("machine", 'm'),
    Spec::short_only("tree", 't'),
    Spec::short_only("hex", 'x'),
    Spec::short_only("registers", 'b'),
    Spec::short_only("domain", 'D'),
    Spec::short_only("path", 'P'),
    Spec::short_only("map", 'M'),
    Spec::short_only("ask", 'q'),
    Spec::short_only("ask-anyway", 'Q'),
    Spec::short_only("trace", 'G'),
    Spec::short_value("way", 'A'),
    Spec::short_value("parameter", 'O'),
    Spec::short_value("ports", 'H'),
    Spec::short_value("modules", 'p'),
    Spec::short_value("slot", 's'),
    Spec::short_value("codes", 'd'),
    Spec::short_value("names", 'i'),
    Spec::short_value("dump", 'F'),
    Spec::new("help", None, Flag),
    Spec::new("version", None, Flag),
];

struct List {
    names: Names,
    verbose: usize,
    kernel: bool,
    machine: usize,
    tree: bool,
    hex: usize,
    registers: bool,
    path: usize,
    domains: bool,
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diag = bu_diag::Diagnostics("lspci");
    let args: Vec<_> = argv.skip(1).collect();
    let flags = match bu_opt::parse_native(&OPTIONS, &args, false, |_| false) {
        Ok(p) => p,
        Err(msg) => {
            let _ = io::stderr()
                .lock()
                .write_all(&[b"lspci: " as &[u8], msg.as_encoded_bytes(), b"\n"].concat());
            return ExitCode::FAILURE;
        }
    };
    let count = |name| flags.options.iter().filter(|o| o.name == name).count();
    let last = |name| {
        let mut found = flags.options.iter().filter(|o| o.name == name);
        found.next_back()?.value.map(Path::new)
    };
    if count("help") > 0 {
        return diag.report_help(HELP, 0);
    }
    if count("version") > 0 {
        return diag.report_version(env!("CARGO_PKG_VERSION"), 0);
    }
    if !flags.operands.is_empty() {
        return diag.error("unexpected operand", 1);
    }
    let root = env::var_os("BREENIX_BUS_ROOT").map(PathBuf::from);
    let mut access = access::Access::new(root.as_deref().unwrap_or(Path::new("/")));
    let mut select = select::Select::default();
    for option in &flags.options {
        let value = option.value.unwrap_or_default().to_string_lossy();
        let done = match option.name {
            "slot" => select.slot(&value).map_err(|e| format!("-s: {e}")),
            "codes" => select.codes(&value).map_err(|e| format!("-d: {e}")),
            "way" | "parameter" if value == "help" => {
                return diag.report_help(&access.help(option.name == "way"), 0);
            }
            "way" => access.way(&value),
            "parameter" => access.set(&value),
            "dump" => access.dump(option.value.unwrap_or_default()),
            "ports" => access.way(&format!("intel-conf{value}")),
            _ => Ok(()),
        };
        if let Err(e) = done {
            return diag.error(e, 1);
        }
    }
    let map = count("map") > 0;
    if map && count("tree") + count("path") > 0 {
        return diag.error("-M finds the buses by itself, so -t and -P do not go with it", 1);
    }
    let trace = |what: &str, path: &Path| {
        if count("trace") > 0 {
            let _ = writeln!(io::stderr(), "lspci: {what}: {}", path.display());
        }
    };
    let details = if count("machine") == 0 { count("verbose") } else { 0 };
    let need = read::Need {
        bytes: match (count("hex"), details) {
            (4.., _) => 4096,
            (0..=2, 0) => 64,
            _ => 256,
        },
        board: count("kernel") + count("machine") > 0,
        extended: match details {
            0 => None,
            1 => Some(12),
            _ => Some(4096),
        },
        drivers: count("kernel") + count("verbose") > 0,
        place: count("verbose") > 0,
        // The records of -vmm name a driver and its modules only with -k.
        modules: count("kernel") > 0 || details > 0,
    };
    let functions = match access.file() {
        Some(file) => {
            trace("Functions", file);
            let text = match fs::read(file) {
                Ok(text) => text,
                Err(e) => {
                    let (file, e) = (file.display(), bu_diag::file_error(&e));
                    return diag.error(format_args!("dump: Cannot open {file}: {e}"), 1);
                }
            };
            match read::dump(&text) {
                Ok(found) => found,
                Err(()) => return diag.error("dump: Malformed line", 1),
            }
        }
        None if root.is_none() && cfg!(target_os = "macos") => {
            return diag.error("not supported on macOS", 1);
        }
        None if root.is_none() && cfg!(target_os = "freebsd") => {
            return diag.error("not supported on FreeBSD", 1);
        }
        None => {
            if access.method == Method::Dump {
                return diag.error("-A dump needs the file that -F or -O dump.name= names", 1);
            }
            if access.source.method != read::Method::Sys {
                trace("Functions", &access.source.proc);
            }
            if access.source.method != read::Method::Proc {
                trace("Functions", &access.source.sys);
            }
            if let Some(file) = last("modules") {
                trace("Modules", file);
                access.source.map = match fs::read(file) {
                    Ok(map) => Some(map),
                    Err(e) => {
                        let (file, e) = (file.display(), bu_diag::file_error(&e));
                        return diag.error(format_args!("Cannot open {file}: {e}"), 1);
                    }
                };
            }
            match read::kernel(&access.source, need) {
                Ok(found) => found,
                Err(e) => return diag.finish(Err(e), 0),
            }
        }
    };
    let mode = match count("numeric") {
        0 => Mode::Names,
        1 => Mode::Numbers,
        _ => Mode::Both,
    };
    // Without details, a code alone and a tree have no names.
    let nameless =
        details + count("machine") == 0 && (mode == Mode::Numbers || count("tree") > 0);
    let nameless = nameless && count("verbose") == 0;
    let (file, text) = match last("names") {
        _ if nameless => (PathBuf::new(), Vec::new()),
        Some(file) => (file.to_owned(), names::read(file).unwrap_or_default()),
        None => names::LISTS
            .iter()
            .map(|list| access.source.root.join(list))
            .find_map(|list| names::read(&list).ok().map(|text| (list, text)))
            .unwrap_or_default(),
    };
    if !file.as_os_str().is_empty() {
        trace("Names", &file);
    }
    let mut names = match Names::new(mode, &text) {
        Ok(names) => names,
        Err(line) => {
            let file = file.display();
            return diag.error(format_args!("Parse error at {file}, line {line}"), 1);
        }
    };
    let chosen: Vec<_> = functions.iter().map(|f| select.takes(f)).collect();
    if !nameless && mode != Mode::Numbers {
        let (some, all) = (count("ask"), count("ask-anyway") > 0);
        let ask = (some > 0 || all).then(|| access.domain.clone());
        if let Some(file) = access.kept() {
            trace("Names kept", &file);
            let mut lookup = lookup::Lookup::new(file, ask, some > 1);
            let chosen = functions.iter().zip(&chosen).filter(|(_, chosen)| **chosen);
            let details = count("verbose") + count("kernel") + count("machine") > 0;
            names.learn(chosen.map(|(f, _)| f), &mut lookup, (all, details));
            lookup.save();
        }
    }
    let list = List {
        names,
        verbose: count("verbose"),
        kernel: count("kernel") > 0,
        machine: count("machine"),
        tree: count("tree") > 0,
        hex: count("hex"),
        registers: count("registers") > 0,
        path: count("path"),
        domains: count("domain") > 0
            || match map {
                true => select.domain() != 0,
                false => functions.iter().any(|f| f.domain != 0),
            },
    };
    diag.finish(
        bu_diag::stdout(|out| match map {
            true => map::show(out, &functions, &select, &|out, f| list.one(out, &functions, f)),
            false => list.show(out, &functions, &chosen),
        }),
        0,
    )
}

impl List {
    fn show(&self, out: &mut dyn Write, all: &[Function], chosen: &[bool]) -> io::Result<()> {
        if self.tree {
            return tree::show(out, all, chosen, &|f| match self.verbose {
                0 => String::new(),
                _ => format!("  {}", self.names.vendor_device(f.chip())),
            });
        }
        for (f, _) in all.iter().zip(chosen).filter(|(_, chosen)| **chosen) {
            self.one(out, all, f)?;
        }
        Ok(())
    }

    fn one(&self, out: &mut dyn Write, all: &[Function], f: &Function) -> io::Result<()> {
        let address = self.address(all, f);
        match (self.machine, self.verbose) {
            (0, _) => self.plain(out, f, &address)?,
            (_, 0) => self.quoted(out, f, &address)?,
            _ => self.records(out, f, &address)?,
        }
        if self.hex > 0 {
            self.bytes(out, f)?;
        }
        if self.hex > 0 || self.verbose > 0 {
            writeln!(out)?;
        }
        Ok(())
    }

    fn address(&self, all: &[Function], f: &Function) -> String {
        let mut text = String::new();
        if self.domains {
            text += &format!("{:04x}:", f.domain);
        }
        let bridges = match self.path {
            0 => Vec::new(),
            _ => tree::path(all, f.domain, f.bus),
        };
        for (i, f) in bridges.iter().map(|&i| &all[i]).chain([f]).enumerate() {
            if i > 0 {
                text += "/";
            }
            if i == 0 || self.path > 1 {
                text += &format!("{:02x}:", f.bus);
            }
            text += &format!("{:02x}.{}", f.slot, f.function);
        }
        text
    }

    fn plain(&self, out: &mut dyn Write, f: &Function, address: &str) -> io::Result<()> {
        let (names, class, interface) = (&self.names, f.word(10), f.raw[9]);
        write!(out, "{address} {}: ", names.class(class))?;
        write!(out, "{}", names.vendor_device(f.chip()))?;
        if f.raw[8] != 0 {
            write!(out, " (rev {:02x})", f.raw[8])?;
        }
        if self.verbose > 0 {
            match names.interface(class, interface) {
                Some(name) => write!(out, " (prog-if {interface:02x} [{name}])")?,
                None if interface != 0 => write!(out, " (prog-if {interface:02x})")?,
                None => {}
            }
        }
        writeln!(out)?;
        let kernel = self.kernel || self.verbose > 0;
        if kernel {
            if let Some(label) = &f.system.label {
                writeln!(out, "\tDeviceName: {label}")?;
            }
            if let Some(board) = f.board() {
                writeln!(out, "\tSubsystem: {}", names.whole_board(f.chip(), board))?;
            }
        }
        if self.verbose > 0 {
            if let Some(slot) = &f.system.slot {
                writeln!(out, "\tPhysical Slot: {slot}")?;
            }
            let shown = config::Shown {
                registers: self.registers,
                verbose: self.verbose,
            };
            config::show(out, f, names, &shown)?;
        }
        if let Some(driver) = f.system.driver.as_ref().filter(|_| kernel) {
            writeln!(out, "\tKernel driver in use: {driver}")?;
        }
        if kernel && !f.system.modules.is_empty() {
            writeln!(out, "\tKernel modules: {}", f.system.modules.join(", "))?;
        }
        Ok(())
    }

    fn quoted(&self, out: &mut dyn Write, f: &Function, address: &str) -> io::Result<()> {
        let (names, chip) = (&self.names, f.chip());
        write!(out, "{address}")?;
        for field in [
            names.class(f.word(10)),
            names.vendor(chip.0),
            names.device(chip.0, chip.1),
        ] {
            write!(out, " {}", quote(&field))?;
        }
        if f.raw[8] != 0 {
            write!(out, " -r{:02x}", f.raw[8])?;
        }
        write!(out, " -p{:02x}", f.raw[9])?;
        match f.board() {
            Some(board) => writeln!(
                out,
                " {} {}",
                quote(&names.board_vendor(board.0)),
                quote(&names.board(chip, board))
            ),
            None => writeln!(out, " \"\" \"\""),
        }
    }

    fn records(&self, out: &mut dyn Write, f: &Function, address: &str) -> io::Result<()> {
        let (names, chip, board) = (&self.names, f.chip(), f.board());
        // The older form calls the address a device too.
        let slot = if self.machine > 1 { "Slot" } else { "Device" };
        let two = |byte: u8| format!("{byte:02x}");
        let mut show = |tag: &str, value: Option<String>| match value {
            Some(value) => writeln!(out, "{tag}:\t{value}"),
            None => Ok(()),
        };
        for (tag, value) in [
            (slot, Some(address.to_owned())),
            ("Class", Some(names.class(f.word(10)))),
            ("Vendor", Some(names.vendor(chip.0))),
            ("Device", Some(names.device(chip.0, chip.1))),
            ("SVendor", board.map(|board| names.board_vendor(board.0))),
            ("SDevice", board.map(|board| names.board(chip, board))),
            ("PhySlot", f.system.slot.clone()),
            ("Rev", (f.raw[8] != 0).then(|| two(f.raw[8]))),
            ("ProgIf", Some(two(f.raw[9]))),
            ("Driver", f.system.driver.clone().filter(|_| self.kernel)),
        ] {
            show(tag, value)?;
        }
        for module in f.system.modules.iter().filter(|_| self.kernel) {
            show("Module", Some(module.clone()))?;
        }
        show("NUMANode", f.system.numa.clone())?;
        show("IOMMUGroup", f.system.group.clone())
    }

    fn bytes(&self, out: &mut dyn Write, f: &Function) -> io::Result<()> {
        let most = match self.hex {
            1 if f.header() == 2 => 128,
            1 | 2 => 64,
            3 => 256,
            _ => 4096,
        };
        if f.known < 64 {
            return writeln!(out, "WARNING: Cannot show hex-dump of the config space");
        }
        for (i, row) in f.raw[..f.known.min(most)].chunks(16).enumerate() {
            write!(out, "{:02x}:", i * 16)?;
            for byte in row {
                write!(out, " {byte:02x}")?;
            }
            writeln!(out)?;
        }
        Ok(())
    }
}

/// A field for a script to read, with a backslash before quotes and backslashes.
fn quote(field: &str) -> Cow<'static, str> {
    let field = field.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{field}\"").into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_lists_every_option() {
        let hidden = bu_opt::unlisted(&OPTIONS, HELP);
        assert_eq!(hidden, ["-H", "--help", "--version"]);
    }

    #[test]
    fn registers_that_end_anywhere_are_no_harm() {
        let names = Names::new(Mode::Both, b"").ok().unwrap();
        // Each capability alone, with every length that its registers can be cut to.
        let mut raw = vec![0x5a; 512];
        raw[6] = 0x10;
        raw[14] = 0;
        raw[52] = 0x40;
        for (at, ids) in [(0x40, 0..=0x15), (0x100, 0..=0x37)] {
            for id in ids {
                raw[at] = id;
                raw[at + 1] = 0;
                if at == 0x100 {
                    // The list of the first 256 bytes has PCI Express alone.
                    (raw[0x40], raw[0x41]) = (0x10, 0);
                    (raw[at + 2], raw[at + 3]) = (1, 0);
                }
                for known in at + 4..=at + 80 {
                    let mut text = "00:00.0 x\n00:".to_owned();
                    for byte in &raw[..known] {
                        text += &format!(" {byte:02x}");
                    }
                    let all = read::dump(text.as_bytes()).unwrap();
                    let shown = config::Shown {
                        registers: false,
                        verbose: 3,
                    };
                    config::show(&mut io::sink(), &all[0], &names, &shown).unwrap();
                }
            }
        }
    }

    /// A file of a fixture, whose text has no escape but that of a line's end.
    fn fixture(path: &str) -> Vec<u8> {
        let all = include_str!("../suite/fixtures/ways.json");
        let at = all.find(&format!("\"path\": \"{path}\"")).unwrap();
        let (_, text) = all[at..].split_once("\"text\": \"").unwrap();
        text.split_once('"').unwrap().0.replace("\\n", "\n").into()
    }

    #[test]
    fn damaged_dumps_are_no_harm() {
        let names = Names::new(Mode::Both, b"").ok().unwrap();
        let files = ["older", "newer", "map"].map(fixture);
        bu_damage::run("dumps", 3_000, 4 << 20, &files, |raw| {
            let Ok(all) = read::dump(raw) else {
                return;
            };
            for f in &all {
                let shown = config::Shown {
                    registers: f.slot % 2 == 0,
                    verbose: 3,
                };
                config::show(&mut io::sink(), f, &names, &shown).unwrap();
            }
            let select = select::Select::default();
            map::show(&mut io::sink(), &all, &select, &|_, _| Ok(())).unwrap();
        });
    }

    #[test]
    fn a_bridge_that_leads_to_its_own_bus_ends_the_path() {
        // A bridge on bus 1 claims bus 1 and up, and one on bus 0 claims bus 1.
        let dump = |address: &str, bus: &str| {
            format!(
                "{address} x\n00: 11 11 02 00 00 00 00 00 00 00 04 06 00 00 01 00\n\
                 10: 00 00 00 00 00 00 00 00 {bus} 00\n30: 00\n\n"
            )
        };
        let text = dump("00:00.0", "00 01 02") + &dump("01:00.0", "01 01 02");
        let all = read::dump(text.as_bytes()).unwrap();
        assert_eq!(tree::path(&all, 0, 1), [0]);
        assert_eq!(tree::path(&all, 0, 2), [0]);
        let mut out = Vec::new();
        tree::show(&mut out, &all, &[true, true], &|_| String::new()).unwrap();
        let tree = "-[0000:00]---00.0-[01-02]----00.0-[01-02]--\n";
        assert_eq!(String::from_utf8(out).unwrap(), tree);
    }
}
