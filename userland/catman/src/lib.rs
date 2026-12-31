//! catman(8): format manual pages ahead of time.
#![forbid(unsafe_code)]
use bu_flate::Format;
use bu_man::{
    command::{self, Command, Values},
    config::{self, Config},
    encoding,
    index::{self, Entry, Index, Kind},
    name, page,
    soelim::Expander,
};
use bu_opt::{Arg::*, Spec};
use bu_roff::{Named, Own, Reach, Readers};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, UNIX_EPOCH},
};

const NAME: &str = "catman";
const COMMAND: Command = Command {
    name: NAME,
    version: env!("CARGO_PKG_VERSION"),
    synopsis: "catman [OPTION...] [SECTION...]",
    help: "\
Format the manual pages of each SECTION ahead of time. Without SECTION, format
the sections in MANSECT, or else in the configuration file.

  -C, --config-file=FILE   read FILE instead of ~/.manpath
  -d, --debug              show the sections and how the search path was found
  -M, --manpath=PATH       format the hierarchies in PATH
  -?, -h, --help           show this help and exit
      --usage              show the synopsis and exit
  -V, --version            show the version and exit
",
    options: &[
        Spec::new("config-file", Some('C'), Required),
        Spec::new("debug", Some('d'), Flag),
        Spec::new("manpath", Some('M'), Required),
        Spec::new("help", Some('?'), Flag),
        Spec::short_only("help", 'h'),
        Spec::new("usage", None, Flag),
        Spec::new("version", Some('V'), Flag),
    ],
};

/// The length of a line on a terminal of 80 columns.
const WIDTH: &str = "79n";

/// catman(8): the sections when neither MANSECT nor a configuration has any.
const SECTIONS: &str = "1:n:l:8:3:0:2:3type:3posix:3pm:3perl:3am:5:4:9:6:7";

/// The status when a page could not be formatted.
const UNFORMATTED: u8 = 3;

fn complain(what: &str, path: &Path, error: &io::Error) {
    let reason = format!(": {}", bu_diag::file_error(error));
    let parts = [
        what.as_bytes(),
        path.as_os_str().as_bytes(),
        reason.as_bytes(),
    ];
    command::report(NAME, &command::message(&parts));
}

/// A page's source as it looks on a terminal of 80 columns. The files that it
/// includes come from the first of `roots`, its own hierarchy, or else from
/// the others, as man(1) has it.
fn format(text: &[u8], name: &Path, roots: &[PathBuf], reach: &Reach) -> io::Result<Vec<u8>> {
    let expander = Expander {
        command: NAME,
        here: false,
        hierarchies: roots.to_vec(),
        root: roots.first().cloned(),
        reach: reach.clone(),
    };
    let mut whole = Vec::new();
    expander
        .expand(name.as_os_str(), text, &mut whole)
        .map_err(|endless| io::Error::other(endless.reason()))?;
    let (locale, hyphens) = encoding::language(name).unzip();
    let settings = bu_roff::Settings {
        terminal: bu_roff::Terminal {
            overstrike: true,
            ..Default::default()
        },
        man: true,
        mandoc: true,
        tables: true,
        registers: vec![("LL".into(), WIDTH.into())],
        locales: locale.into_iter().collect(),
        hyphens,
        reach: reach.clone(),
        ..Default::default()
    };
    let document = (
        name.display().to_string(),
        encoding::detect(
            &whole,
            roots
                .first()
                .map_or("ISO-8859-1", |r| encoding::of_folder(r)),
        ),
    );
    // Problems in a page's source are its author's to see, with nroff(1).
    match bu_roff::nroff(&settings, &[document], &mut io::sink()) {
        (text, true) => Ok(text),
        _ => Err(io::Error::other("nroff(1) stops before its end")),
    }
}

/// The hierarchies to format pages of.
struct Hierarchies<'a> {
    /// The one that the pages are in comes first, and then the others in order.
    roots: &'a [PathBuf],
    named: &'a Named,
}

/// Write one formatted page, unless the one there is as new as its source. `readers` can read
/// it there, so a page with something that they may not read is left out.
fn update(
    entry: &Entry,
    hierarchies: &Hierarchies,
    cats: &Path,
    readers: Readers,
) -> io::Result<()> {
    let roots = hierarchies.roots;
    let file = name::file(&entry.name, &entry.extension);
    let directory = roots[0].join(format!("man{}", entry.section));
    let source = match page::find(&directory.join(&file)) {
        Ok(source) => source,
        // mandb(8) drops the entry of a page that is gone.
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    // Whoever can write to a hierarchy can put a link in it that leads anywhere, or a page
    // that names any file. The place of the page counts for nothing, and only what is open
    // from here on.
    let reach = Reach::below(Some(&roots[0]), hierarchies.named, Own::default());
    let reach = reach.for_readers(readers);
    let page = match reach.open(&source) {
        Err(e) if bu_roff::is_refusal(&e) => return Ok(()),
        opened => opened?,
    };
    let modified = page.metadata()?.mtime();
    let mut target = cats.join(&file).into_os_string();
    target.push(".gz");
    let target = PathBuf::from(target);
    if fs::metadata(&target).is_ok_and(|m| m.mtime() == modified) {
        return Ok(());
    }
    let text = format(&page::read_open(page, &source)?, &source, roots, &reach);
    if reach.is_private() {
        return Ok(());
    }
    let text = text?;
    let mut packed = Vec::new();
    bu_flate::encode(&mut &text[..], &mut packed, Format::Gzip, 9, None, 0)?;
    // A reader sees the old page or the new one whole.
    bu_sys::replace_file(&target, 0o666, |file| {
        file.write_all(&packed)?;
        file.set_modified(UNIX_EPOCH + Duration::from_secs(modified.max(0) as u64))
    })
}

/// Whether files can be made in a directory, which is made if need be.
fn writable(directory: &Path) -> io::Result<()> {
    fs::create_dir_all(directory)?;
    bu_sys::ScratchFile::random(directory, OsStr::new(".trial."), "", 0o600).map(drop)
}

/// Format one section of the first of the hierarchies, and return the status it calls
/// for.
fn section(index: &Index, name: &str, hierarchies: &Hierarchies, cache: &Path) -> io::Result<u8> {
    let mut entries: Vec<&Entry> = index
        .entries
        .iter()
        .filter(|e| e.kind == Kind::Page && e.section == name)
        .collect();
    if entries.is_empty() {
        return Ok(0);
    }
    entries.sort_by(|a, b| (&a.name, &a.extension).cmp(&(&b.name, &b.extension)));
    let cats = cache.join(format!("cat{name}"));
    if let Err(e) = writable(&cats) {
        complain("cannot write within ", &cats, &e);
        return Ok(bu_diag::FAILURE);
    }
    let readers = match bu_roff::is_public(&cats) {
        true => Readers::Everybody,
        false => Readers::Hierarchy,
    };
    let mut out = bu_sys::stdout();
    let title = format!("\nUpdating cat files for section {name} of man hierarchy ");
    out.write_all(
        &[
            title.as_bytes(),
            hierarchies.roots[0].as_os_str().as_bytes(),
            b"\n",
        ]
        .concat(),
    )?;
    let mut status = 0;
    for (i, entry) in entries.iter().enumerate() {
        let end = if i + 1 < entries.len() { ", " } else { ".\n" };
        let name = name::encode(&entry.name);
        out.write_all(&[&name, end.as_bytes()].concat())?;
        out.flush()?;
        if let Err(e) = update(entry, hierarchies, &cats, readers) {
            complain("cannot format ", Path::new(OsStr::from_bytes(&name)), &e);
            status = UNFORMATTED;
        }
    }
    Ok(status)
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match COMMAND.parse(&args) {
        Ok(parsed) => parsed,
        Err(status) => return status,
    };
    let config = match Config::read(NAME, parsed.last("config-file")) {
        Ok(config) => config,
        Err(status) => return status,
    };
    let given = |list: &str| -> Vec<String> {
        list.split(':')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let mut sections: Vec<String> = parsed
        .operands
        .iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    if sections.is_empty() {
        sections = given(&env::var("MANSECT").unwrap_or_default());
    }
    if sections.is_empty() {
        sections.clone_from(&config.sections);
    }
    if sections.is_empty() {
        sections = given(SECTIONS);
    }
    if parsed.has("debug") {
        let _ = writeln!(io::stderr(), "sections: {}", sections.join(" "));
        let _ = io::stderr().write_all(config.trace.as_bytes());
    }
    let manpath = env::var_os("MANPATH").filter(|p| !p.is_empty());
    let paths = match parsed.last("manpath") {
        Some(list) => config::split(list),
        None if manpath.is_some() => {
            config::search_path(&config, manpath.as_deref(), env::var_os("PATH").as_deref()).0
        }
        None => config.global(),
    };
    let mut hierarchies: Vec<PathBuf> = Vec::new();
    for path in paths {
        match config::absolute(&path) {
            Ok(pages) if !pages.is_dir() => (),
            Ok(pages) if hierarchies.iter().any(|d| config::same(d, &pages)) => (),
            Ok(pages) => hierarchies.push(pages),
            Err(e) => {
                command::report(NAME, bu_diag::file_error(&e).as_bytes());
                return ExitCode::FAILURE;
            }
        }
    }
    let named = Named::open(&hierarchies);
    let mut statuses = Vec::new();
    for pages in &hierarchies {
        // Its own files come first, and then those of the others in order.
        let others = hierarchies.iter().filter(|other| *other != pages);
        let roots: Vec<_> = [pages].into_iter().chain(others).cloned().collect();
        let hierarchies = Hierarchies {
            roots: &roots,
            named: &named,
        };
        let cache = config.cache(pages);
        let file = cache.join(index::FILE);
        let index = match Index::read(&file) {
            Ok(index) => index,
            Err(e) => {
                complain("cannot read database ", &file, &e);
                continue;
            }
        };
        for name in &sections {
            match section(&index, name, &hierarchies, &cache) {
                Ok(status) => statuses.push(status),
                Err(e) => {
                    let diag = bu_diag::Diagnostics(NAME);
                    return diag.finish(Err(e), bu_diag::FAILURE);
                }
            }
        }
    }
    // An operational error matters more than a page's.
    [bu_diag::FAILURE, UNFORMATTED]
        .into_iter()
        .find(|status| statuses.contains(status))
        .unwrap_or_default()
        .into()
}
