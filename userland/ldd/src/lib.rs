#![forbid(unsafe_code)]
mod cache;
use bu_elf::{
    cli::{bad, run, Arg, Args, Result, Spec},
    Elf,
};
use std::{
    ffi::OsString,
    io::{ErrorKind, Write},
    process::ExitCode,
};
/// CMake looks in it for the long names, and for what it says about -r and -u, before it uses them.
const HELP: &str = "Usage: ldd [OPTIONS] FILE ...
Read the dependency graph without starting a program or its interpreter.
  -v, --verbose          include library requirements
  -d, --data-relocs      check data references
  -r, --function-relocs  process data and function relocations
  -u, --unused           print unused direct dependencies";
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::restore_sigpipe();
    let args: Vec<OsString> = argv.collect();
    #[cfg(target_os = "linux")]
    if args.len() == 2 && args[1] == "--version" {
        // Installers ask ldd for the version of the GNU C library, and take the last word of the
        // first line. Where there is no such library, they get a line without its name.
        if let Some(library) = getconf::library() {
            let own = bu_diag::version_line("ldd", env!("CARGO_PKG_VERSION"));
            return match writeln!(bu_sys::stdout(), "ldd (Wonderland, for GLIBC {library}) {library}\n{own}") {
                Ok(()) => ExitCode::SUCCESS,
                Err(_) => ExitCode::FAILURE,
            };
        }
    }
    run(
        "ldd",
        env!("CARGO_PKG_VERSION"),
        args.into_iter(),
        &[
            Spec::new("verbose", Some('v'), Arg::Flag),
            Spec::new("data-relocs", Some('d'), Arg::Flag),
            Spec::new("function-relocs", Some('r'), Arg::Flag),
            Spec::new("unused", Some('u'), Arg::Flag),
            Spec::new("version", None, Arg::Flag),
            Spec::new("help", None, Arg::Flag),
        ],
        HELP,
        execute,
    )
}

use bu_elf::string;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};
fn expand(s: &[u8], origin: &Path, machine: u16) -> PathBuf {
    let mut out = Vec::new();
    let mut rest = s;
    while !rest.is_empty() {
        let mut matched = false;
        for (key, v) in [
            ("ORIGIN", origin.as_os_str().as_bytes()),
            ("LIB", b"lib".as_slice()),
            (
                "PLATFORM",
                if machine == 183 {
                    b"aarch64".as_slice()
                } else {
                    b"x86_64".as_slice()
                },
            ),
        ] {
            for token in [format!("\u{24}{key}"), format!("\u{24}{{{key}}}")] {
                if let Some(next) = rest.strip_prefix(token.as_bytes()) {
                    out.extend_from_slice(v);
                    rest = next;
                    matched = true;
                    break;
                }
            }
            if matched {
                break;
            }
        }
        if !matched {
            out.push(rest[0]);
            rest = &rest[1..]
        }
    }
    PathBuf::from(OsStr::from_bytes(&out))
}
type Search = Vec<PathBuf>;
struct Library {
    needed: Vec<Vec<u8>>,
    paths: Search,
    inherited: Search,
    imports: Vec<Vec<u8>>,
    exports: Vec<Vec<u8>>,
    versions: Vec<(Vec<u8>, Vec<u8>)>,
    provides: HashSet<Vec<u8>>,
}
fn inspect(e: &Elf, path: &Path, parents: &[PathBuf], a: &Args) -> Result<Library> {
    let entries = e.dynamic().map_err(bad)?;
    let origin = path.parent().unwrap_or(Path::new("."));
    let mut paths = Vec::new();
    let mut needed = vec![];
    let mut run = None;
    let mut rpath = None;
    for &(tag, v) in &entries {
        if matches!(tag, 1 | 15 | 29) {
            let s = string(e.dynstr(&entries).map_err(bad)?, v).map_err(bad)?;
            match tag {
                1 => needed.push(expand(s, origin, e.machine).as_os_str().as_bytes().to_vec()),
                15 => rpath = Some(s),
                _ => run = Some(s),
            }
        }
    }
    let split = |val: &[u8]| {
        val.split(|&b| b == b':' || b == b';')
            .map(|s| expand(s, origin, e.machine))
            .collect::<Vec<_>>()
    };
    if run.is_none() {
        if let Some(s) = rpath {
            paths.extend(split(s))
        }
        paths.extend_from_slice(parents)
    }
    let inherited = paths.clone();
    if let Some(s) = std::env::var_os("LD_LIBRARY_PATH") {
        paths.extend(split(s.as_bytes()))
    }
    if let Some(s) = run {
        paths.extend(split(s))
    }
    let (mut imports, mut exports) = (vec![], vec![]);
    if a.has("unused") || a.has("function-relocs") || a.has("data-relocs") {
        // Undefined calls can have STT_NOTYPE. DT_JMPREL identifies lazy
        // references even when the symbol carries no function type.
        let data_only = !a.has("function-relocs") && !a.has("unused");
        for (index, table) in e.sections.iter().enumerate().filter(|(_, s)| s.kind == 11) {
            let mut lazy = HashSet::new();
            if data_only {
                for rel in e.sections.iter().filter(|s| {
                    matches!(s.kind, 4 | 9)
                        && s.link as usize == index
                        && entries.contains(&(23, s.addr))
                }) {
                    for row in e.relocations(rel).map_err(bad)? {
                        lazy.insert(row.index as usize);
                    }
                }
            }
            for (i, s) in e.symbols(table).map_err(bad)?.into_iter().enumerate() {
                if s.bind() == 0 || s.name.is_empty() {
                    continue;
                }
                if s.shndx != 0 {
                    exports.push(s.name.to_vec())
                } else if s.bind() != 2 && (!data_only || (s.kind() != 2 && !lazy.contains(&i))) {
                    imports.push(s.name.to_vec())
                }
            }
        }
    }
    let mut versions = Vec::new();
    let mut provides = HashSet::new();
    if a.has("verbose") {
        let info = e.versions().map_err(bad)?;
        for need in info.needs {
            for item in need.requirements {
                versions.push((need.file.to_vec(), item.name.to_vec()));
            }
        }
        provides.extend(info.definitions.iter().map(|d| d.name.to_vec()));
    }
    Ok(Library {
        versions,
        provides,
        needed,
        paths,
        inherited,
        imports,
        exports,
    })
}
fn execute(a: &Args, w: &mut dyn Write) -> Result {
    if a.0.operands.is_empty() {
        return Err(bad(
            "missing file arguments\nTry 'ldd --help' for more information.",
        ));
    }
    let mut result = Ok(());
    for file in a.files() {
        if a.0.operands.len() > 1 {
            w.write_all(file.as_bytes())?;
            writeln!(w, ":")?
        }
        if let Err(e) = list(a, file, w) {
            w.flush()?;
            complain(file, &e);
            result = Err(bad(""))
        }
    }
    result
}

/// What is wrong with a file, in the words of the reference, which names it by its path.
/// An error without a text has been reported.
fn complain(file: &OsStr, e: &std::io::Error) {
    let mut path = PathBuf::from(file);
    if !file.as_bytes().contains(&b'/') {
        path = Path::new(".").join(path)
    }
    let mut text = b"ldd: ".to_vec();
    match (e.kind(), e.to_string().as_str()) {
        (_, "") => return,
        (ErrorKind::PermissionDenied, _) => {
            text.extend(b"error: you do not have read permission for `");
            text.extend(path.as_os_str().as_bytes());
            text.push(b'\'')
        }
        _ => {
            text.extend(path.as_os_str().as_bytes());
            text.extend(b": ");
            text.extend(bu_diag::file_error(e).bytes())
        }
    }
    text.push(b'\n');
    let _ = bu_sys::messages().lock().write_all(&text);
}

/// The room that the kernel's own library takes, and about that of the loader.
const VDSO: u64 = 0x2000;
const LOADER: u64 = 0x40000;

/// Where the libraries would be in a process, each below the one before. The system moves them in
/// each process, so such an address holds for none, but scripts take the lines apart by it.
struct Places {
    top: u64,
}

impl Places {
    fn new(machine: u16) -> Places {
        let top = match machine {
            183 => 0xffff_ffff_0000,
            _ => 0x7fff_ffff_0000,
        };
        Places { top }
    }

    fn next(&mut self, size: u64) -> String {
        let pages = size.div_ceil(0x1_0000).clamp(1, 0x1_0000);
        self.top = self.top.saturating_sub(pages * 0x1_0000);
        format!(" (0x{:016x})", self.top)
    }
}

/// What one file needs.
fn list(a: &Args, name: &OsStr, w: &mut dyn Write) -> Result {
    if !std::fs::metadata(name)?.is_file() {
        return Err(bad("not regular file"));
    }
    let bytes = std::fs::read(name)?;
    let file = name.as_bytes();
    // A file of another format is no program that loads a library, whatever else it is.
    let elf = Elf::parse(&bytes).ok();
    let Some(e) = &elf.filter(|e| e.programs.iter().any(|p| p.kind == 2)) else {
        w.flush()?;
        bu_sys::eprintln!("\tnot a dynamic executable");
        return Err(bad(""));
    };
    let path = Path::new(name).canonicalize()?;
    let root = inspect(e, &path, &[], a)?;
    let interpreter = e
        .programs
        .iter()
        .find(|p| p.kind == 3)
        .map(|p| string(p.data, 0).map_err(bad))
        .transpose()?;
    let mut places = Places::new(e.machine);
    if root.needed.is_empty() && interpreter.is_none() && !a.has("unused") {
        writeln!(w, "\tstatically linked")?
    }
    if !a.has("unused")
        && interpreter.is_some_and(|p| {
            p.rsplit(|&b| b == b'/')
                .next()
                .is_some_and(|name| name.starts_with(b"ld-linux-"))
        })
    {
        writeln!(w, "\tlinux-vdso.so.1{}", places.next(VDSO))?;
    }
    let cache = cache::Cache::read();
    let triple = if e.machine == 183 {
        "aarch64-linux-gnu"
    } else {
        "x86_64-linux-gnu"
    };
    // Where the loader looks after everything else.
    let system = ["/lib", "/usr/lib"].map(|dir| Path::new(dir).join(triple));
    let system = system.into_iter().chain(["/lib".into(), "/usr/lib".into()]);
    let system: Vec<_> = system.collect();
    let mut reports = Vec::new();
    let mut libraries = HashMap::new();
    let mut seen = HashSet::new();
    let mut definitions = HashMap::new();
    let mut refs = vec![];
    let mut direct = vec![];
    let mut listed = false;
    let mut queue = VecDeque::from([(path, root)]);
    while let Some((owner, lib)) = queue.pop_front() {
        if !lib.versions.is_empty() {
            let label = if seen.is_empty() {
                if file.contains(&b'/') {
                    file.to_vec()
                } else {
                    [b"./".as_slice(), file].concat()
                }
            } else {
                owner.as_os_str().as_bytes().to_vec()
            };
            reports.push((label, lib.versions));
        }
        for name in lib.exports {
            definitions.entry(name).or_insert_with(|| owner.clone());
        }
        for name in lib.imports {
            refs.push((owner.clone(), name))
        }
        let first = seen.is_empty();
        for name in lib.needed {
            if !seen.insert(name.clone()) {
                continue;
            }
            let dep = Path::new(OsStr::from_bytes(&name));
            let mut found = None;
            let mut size = 0;
            let loader = interpreter.filter(|path| {
                name == *path || Some(name.as_slice()) == path.rsplit(|&b| b == b'/').next()
            });
            let candidates = if let Some(path) = loader {
                vec![PathBuf::from(OsStr::from_bytes(path))]
            } else if name.contains(&b'/') {
                vec![dep.to_owned()]
            } else {
                let own = lib.paths.iter().map(|p| p.join(dep));
                let last = system.iter().map(|p| p.join(dep));
                own.chain(cache.find(&name)).chain(last).collect()
            };
            for path in candidates {
                if !path.is_file() {
                    continue;
                }
                let Ok(bytes) = std::fs::read(&path) else {
                    continue;
                };
                let Ok(child) = Elf::parse(&bytes) else {
                    continue;
                };
                if child.machine != e.machine || child.kind != 3 {
                    continue;
                }
                let mut childlib = inspect(&child, &path, &lib.inherited, a)?;
                let loaded = child.programs.iter().filter(|p| p.kind == 1);
                let end = loaded.map(|p| p.addr.saturating_add(p.memsz)).max();
                size = end.unwrap_or(0);
                if a.has("verbose") {
                    libraries.insert(
                        name.clone(),
                        (path.clone(), std::mem::take(&mut childlib.provides)),
                    );
                }
                queue.push_back((path.clone(), childlib));
                if first {
                    direct.push(path.clone())
                }
                found = Some(path);
                break;
            }
            if a.has("unused") {
                continue;
            }
            w.write_all(b"\t")?;
            // One that is named by its path, as the loader is, has no other name.
            let whole = found.is_some() && name.contains(&b'/');
            listed |= loader.is_some();
            if let Some(path) = loader.or(whole.then_some(name.as_slice())) {
                w.write_all(path)?;
            } else {
                w.write_all(&name)?;
                w.write_all(b" => ")?;
                match &found {
                    Some(path) => w.write_all(path.as_os_str().as_bytes())?,
                    None => w.write_all(b"not found")?,
                }
            }
            if loader.is_some() || found.is_some() {
                w.write_all(places.next(size).as_bytes())?;
            }
            writeln!(w)?;
        }
    }
    if let Some(path) = interpreter.filter(|_| !listed && !a.has("unused")) {
        w.write_all(b"\t")?;
        w.write_all(path)?;
        writeln!(w, "{}", places.next(LOADER))?;
    }
    if !a.has("unused") && !reports.is_empty() {
        writeln!(w, "\n\tVersion information:")?;
        for (owner, requirements) in reports {
            write!(w, "\t")?;
            w.write_all(&owner)?;
            writeln!(w, ":")?;
            for (name, version) in requirements {
                write!(w, "\t\t")?;
                w.write_all(&name)?;
                write!(w, " (")?;
                w.write_all(&version)?;
                write!(w, ") => ")?;
                match libraries.get(&name) {
                    Some((path, provided)) if provided.contains(&version) => {
                        w.write_all(path.as_os_str().as_bytes())?
                    }
                    _ => write!(w, "not found")?,
                }
                writeln!(w)?;
            }
        }
    }
    let mut used = HashSet::new();
    for (owner, name) in refs {
        if let Some(path) = definitions.get(&name) {
            if *path != owner {
                used.insert(path);
            }
        } else if !a.has("unused") {
            write!(w, "undefined symbol: ")?;
            w.write_all(&name)?;
            write!(w, "\t(")?;
            w.write_all(owner.as_os_str().as_bytes())?;
            writeln!(w, ")")?
        }
    }
    if a.has("unused") {
        direct.retain(|p| !used.contains(p));
        if !direct.is_empty() {
            writeln!(w, "Unused direct dependencies:")?;
            for p in direct {
                write!(w, "\t")?;
                w.write_all(p.as_os_str().as_bytes())?;
                writeln!(w)?
            }
            return Err(bad(""));
        }
    }
    Ok(())
}
