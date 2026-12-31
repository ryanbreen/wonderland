//! man(1): find manual pages, format them, and give them to a pager.
#![forbid(unsafe_code)]
mod browser;
mod find;
mod pager;
mod view;

use bu_diag::{Diagnostics, FAILURE, SUCCESS, TROUBLE};
use bu_man::{
    command::{self, Command, Values},
    config::{self, Config},
    encoding, page, search,
};
use bu_opt::{Arg::*, Parsed, Spec};
use bu_roff::{Device, Named, Reach, Warnings};
use find::{Finder, Page, Wanted};
use std::{
    collections::HashSet,
    env,
    ffi::{OsStr, OsString},
    io::{self, IsTerminal, Read, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{self, Path, PathBuf},
    process::ExitCode,
};
use view::{Encoding, Format, Trouble};

const NAME: &str = "man";
const COMMAND: Command = Command {
    name: NAME,
    version: env!("CARGO_PKG_VERSION"),
    synopsis: "man [OPTION...] [SECTION] PAGE...",
    help: "\
Read a manual page, for example man 5 passwd.

Finding pages:
  -a, --all                every matching page, not only the first
  -e, --extension=EXT      only pages with this extension, such as 3pm or pm
  -i, --ignore-case        ignore case in names (the default)
  -I, --match-case         do not ignore case in names
  -L, --locale=LOCALE      look for translated pages for LOCALE
  -m, --systems=LIST       search other systems' pages
  -M, --manpath=PATH       search these directories
      --names-only         match names only with --regex and --wildcard
      --no-subpages        do not read man A B as man A-B
      --regex              PAGE is a regular expression
  -s, -S, --sections=LIST  search these sections in this order
      --wildcard           PAGE is a pattern, as in a shell

Doing something else than showing a page:
  -f, --whatis             the same as whatis(1)
  -k, --apropos            the same as apropos(1)
  -K, --global-apropos     show each page whose source has the text PAGE
  -l, --local-file         PAGE is a file, or - for standard input
  -R, --recode=ENCODING    print a page's source in this character set
  -w, --path, --where      print where a page is, or the search path

Showing pages:
  -7, --ascii              ignored for compatibility; use -E ascii
  -E, --encoding=ENCODING  use this character set
      --nh, --no-hyphenation     do not divide words
      --nj, --no-justification   leave the right margin ragged
  -p, --preprocessor=LIST  set equations (e) or pictures (p), whatever the page
                           asks for; tables (t) are always set
  -P, --pager=PAGER        use this program and its options to show the text
  -r, --prompt=STRING      the prompt for less
  -t, --troff              write the page for a printer, in PostScript
  -T, --troff-device[=NAME]
                           write the page for NAME, without a pager: ps, pdf,
                           html, xhtml, utf8, latin1, or ascii
  -H, --html[=BROWSER]     show the page in a web browser
  -X, --gxditview          show the page in a window, with gxditview
  -Z, --ditroff            write what groff -Z does, for -T or for a printer
      --warnings[=KINDS]   report problems in the page, of the kinds that nroff -w
                           knows (default: mac)

Other options:
  -C, --config-file=FILE   read FILE instead of ~/.manpath
  -D, --default            forget the options before this one
  -?, -h, --help           show this help and exit
      --usage              show the synopsis and exit
  -V, --version            show the version and exit
",
    options: &[
        Spec::new("all", Some('a'), Flag),
        Spec::new("extension", Some('e'), Required),
        Spec::new("ignore-case", Some('i'), Flag),
        Spec::new("match-case", Some('I'), Flag),
        Spec::new("locale", Some('L'), Required),
        Spec::new("systems", Some('m'), Required),
        Spec::new("manpath", Some('M'), Required),
        Spec::new("names-only", None, Flag),
        Spec::new("no-subpages", None, Flag),
        Spec::new("regex", None, Flag),
        Spec::new("sections", Some('s'), Required),
        Spec::short_value("sections", 'S'),
        Spec::new("wildcard", None, Flag),
        Spec::new("whatis", Some('f'), Flag),
        Spec::new("apropos", Some('k'), Flag),
        Spec::new("global-apropos", Some('K'), Flag),
        Spec::new("local-file", Some('l'), Flag),
        Spec::new("recode", Some('R'), Required),
        Spec::new("path", Some('w'), Flag),
        Spec::new("where", None, Flag),
        Spec::new("location", None, Flag),
        Spec::new("ascii", Some('7'), Flag),
        Spec::new("encoding", Some('E'), Required),
        Spec::new("no-hyphenation", None, Flag),
        Spec::new("nh", None, Flag),
        Spec::new("no-justification", None, Flag),
        Spec::new("nj", None, Flag),
        Spec::new("preprocessor", Some('p'), Required),
        Spec::new("pager", Some('P'), Required),
        Spec::new("prompt", Some('r'), Required),
        Spec::new("config-file", Some('C'), Required),
        Spec::new("default", Some('D'), Flag),
        Spec::new("help", Some('?'), Flag),
        Spec::short_only("help", 'h'),
        Spec::new("usage", None, Flag),
        Spec::new("version", Some('V'), Flag),
        Spec::new("ditroff", Some('Z'), Flag),
        Spec::new("gxditview", Some('X'), Optional),
        Spec::new("html", Some('H'), Optional),
        Spec::new("troff", Some('t'), Flag),
        Spec::new("troff-device", Some('T'), Optional),
        Spec::new("warnings", None, Optional),
        // These are refused by name.
        Spec::new("catman", Some('c'), Flag),
        Spec::new("debug", Some('d'), Flag),
        Spec::new("update", Some('u'), Flag),
        Spec::new("where-cat", Some('W'), Flag),
        Spec::new("location-cat", None, Flag),
    ],
};

/// man(1), "EXIT STATUS": no page matched.
const NO_MATCH: u8 = 16;
/// The formatter or the pager failed.
const CHILD: u8 = 3;

/// Why an option that is known is not available.
fn unavailable(option: &str) -> Option<&'static str> {
    Some(match option {
        "catman" => "-c: not supported; catman(8) formats pages ahead of time",
        "debug" => "-d: not supported; manpath -d shows the configuration",
        "update" => "-u: not supported; mandb(8) updates the index",
        "where-cat" => "-W: not supported; pages formatted ahead of time are not used",
        "location-cat" => {
            "--location-cat: not supported; pages formatted ahead of time are not used"
        }
        _ => return None,
    })
}

/// MANOPT's words. A backslash keeps the next character, such as a space, in
/// its word.
fn words(text: &OsStr) -> Vec<OsString> {
    let mut out = Vec::new();
    let mut word: Option<Vec<u8>> = None;
    let mut bytes = text.as_bytes().iter();
    while let Some(&b) = bytes.next() {
        match b {
            b'\\' => word.get_or_insert_default().extend(bytes.next()),
            b if b.is_ascii_whitespace() => out.extend(word.take().map(OsString::from_vec)),
            b => word.get_or_insert_default().push(b),
        }
    }
    out.extend(word.map(OsString::from_vec));
    out
}

/// Where a page goes that is no text for a terminal or a file.
enum Place {
    Output,
    Browser(Option<OsString>),
    Window,
}

/// What the display of pages needs from one to the next.
struct Session {
    format: Format,
    terminal: bool,
    place: Place,
    /// Ask before each page after the first.
    ask: bool,
    pager: Option<OsString>,
    prompt: Option<OsString>,
    recode: Option<String>,
    path_only: bool,
    /// The hierarchies in which pages include others.
    roots: Vec<PathBuf>,
    named: Named,
    /// What pages outside of any hierarchy are taken to be written for.
    locale: String,
    shown: bool,
    status: u8,
}

/// An answer to the question between pages.
enum Answer {
    View,
    Skip,
}

fn ask(title: &OsStr) -> io::Result<Answer> {
    let mut question = b"--Man-- next: ".to_vec();
    question.extend_from_slice(&command::shown(title.as_bytes()));
    question.extend_from_slice(b" [ view (return) | skip (Ctrl-D) | quit (Ctrl-C) ]\n");
    bu_sys::messages().write_all(&question)?;
    // Only up to the end of the line: the rest is for the pager.
    let mut byte = [0];
    let mut answer = Answer::Skip;
    while io::stdin().lock().read(&mut byte)? == 1 {
        answer = Answer::View;
        if byte[0] == b'\n' {
            break;
        }
    }
    Ok(answer)
}

/// `man: NAME: reason`.
fn complain(name: &OsStr, reason: &str) {
    let parts = [name.as_bytes(), b": ", reason.as_bytes()];
    command::report(NAME, &command::message(&parts));
}

impl Session {
    fn trouble(&mut self, name: &OsStr, trouble: &Trouble) {
        match trouble {
            Trouble::Read(e) => {
                let reason = match e.kind() {
                    io::ErrorKind::UnexpectedEof | io::ErrorKind::InvalidData => {
                        "the compressed data is damaged".to_owned()
                    }
                    _ => bu_diag::file_error(e),
                };
                complain(name, &reason);
                self.fail(TROUBLE);
            }
            Trouble::Page(reason) => {
                complain(name, reason);
                self.fail(CHILD);
            }
        }
    }

    /// A page that is missing counts for less than any other failure.
    fn fail(&mut self, status: u8) {
        if self.status == 0 || self.status == NO_MATCH {
            self.status = status;
        }
    }

    /// Show one page, whose file has `text`. The error is one of writing the
    /// output.
    fn show(&mut self, found: &Page, text: io::Result<Vec<u8>>) -> io::Result<()> {
        if self.path_only {
            let mut line = Vec::new();
            // A hierarchy may be relative. The name should work anywhere.
            if !found.extension.is_empty() && found.file.is_relative() {
                line = env::current_dir()?.into_os_string().into_vec();
                line.push(b'/');
            }
            line.extend_from_slice(found.file.as_os_str().as_bytes());
            line.push(b'\n');
            return bu_sys::stdout().write_all(&line);
        }
        let reach = page::reach(&found.file, &found.root, &self.named);
        match view::source(found, text, &self.roots, reach.clone()) {
            Ok(source) => self.display(found, &source, reach),
            Err(e) => {
                self.trouble(found.file.as_os_str(), &e);
                Ok(())
            }
        }
    }

    fn display(&mut self, page: &Page, source: &[u8], reach: Reach) -> io::Result<()> {
        let (name, title) = (page.file.as_os_str(), &page.title());
        let file = path::absolute(&page.file).unwrap_or_default();
        let assumed = match page.extension.is_empty() {
            true => encoding::of_file(&file, &self.locale),
            false => encoding::of_folder(&page.root),
        };
        let text = match &self.recode {
            Some(set) => match encoding::recode(source, assumed, set) {
                Ok(text) => return bu_sys::stdout().write_all(&text),
                Err(e) => {
                    command::report(NAME, e.to_string().as_bytes());
                    self.fail(TROUBLE);
                    return Ok(());
                }
            },
            None => match view::format(
                source,
                assumed,
                encoding::language(&file),
                reach,
                &self.format,
            ) {
                Ok((text, fine)) => {
                    if !fine {
                        complain(name, "a preprocessor failed: some of it may be missing");
                        self.fail(CHILD);
                    }
                    let asked = view::requested(source);
                    let asked = self.format.filters.as_ref().unwrap_or(&asked);
                    if let Some(program) = view::missing(asked) {
                        complain(
                            name,
                            &format!("needs {program}, which is not available: some of it is shown as its source"),
                        );
                    }
                    text
                }
                Err(e) => {
                    self.trouble(name, &e);
                    return Ok(());
                }
            },
        };
        let text = match self.format.width {
            Some(_) => view::squeeze(text),
            None => text,
        };
        let shown = match &self.place {
            Place::Browser(own) => browser::display(&text, own.as_deref(), page.base()),
            Place::Window => pager::window(&text, title),
            Place::Output if self.terminal => Ok(()),
            Place::Output => return bu_sys::stdout().write_all(&text),
        };
        if !matches!(self.place, Place::Output) {
            if let Err(e) = shown {
                complain(name, &e.to_string());
                self.fail(CHILD);
            }
            return Ok(());
        }
        if self.ask && std::mem::replace(&mut self.shown, true) {
            if let Answer::Skip = ask(title)? {
                return Ok(());
            }
        }
        let less = pager::less(title, self.prompt.as_deref());
        let charset = self.format.encoding.less();
        if let Err(e) = pager::display(&text, self.pager.as_deref(), title, &less, charset) {
            Diagnostics(NAME).error(e, CHILD);
            self.fail(CHILD);
        }
        Ok(())
    }
}

/// How operands are to be read.
struct Lookup<'a> {
    finder: Finder<'a>,
    regex: bool,
    wildcard: bool,
    /// Text in the source of pages (-K).
    everywhere: bool,
    all: bool,
    subpages: bool,
}

/// Whether a page's source has the text, or matches the expression.
struct Text {
    regex: Option<bu_regex::Regex>,
    literal: String,
    ignore_case: bool,
}

impl Text {
    fn is_in(&self, source: &[u8]) -> bool {
        match &self.regex {
            Some(regex) => source
                .split(|&b| b == b'\n')
                .any(|line| regex.is_match_bytes(line).unwrap_or(false)),
            None => {
                let source = bu_man::name::decode(source);
                if self.ignore_case {
                    source.to_lowercase().contains(&self.literal)
                } else {
                    source.contains(&self.literal)
                }
            }
        }
    }
}

impl Lookup<'_> {
    /// The pages for an operand, or the status of an expression that is wrong.
    fn matches(&self, word: &OsStr, section: Option<&str>) -> Result<Vec<Page>, u8> {
        let exact_case = !self.finder.ignore_case;
        let expression = || search::compile(NAME, word, exact_case).ok_or(TROUBLE);
        if self.everywhere {
            let literal = bu_man::name::decode(word.as_bytes());
            let text = Text {
                regex: if self.regex {
                    Some(expression()?)
                } else {
                    None
                },
                literal: if exact_case {
                    literal
                } else {
                    literal.to_lowercase()
                },
                ignore_case: !exact_case,
            };
            let mut seen = HashSet::new();
            let mut pages = self.finder.every(section);
            pages.retain_mut(|found| {
                let Ok(source) = page::read(&found.file) else {
                    return false;
                };
                text.is_in(&source)
                    && seen.insert(found.file.canonicalize().unwrap_or(found.file.clone()))
            });
            return Ok(pages);
        }
        if self.regex {
            return Ok(self.finder.find(&Wanted::Regex(expression()?), section));
        }
        if self.wildcard {
            let pattern = bu_man::name::decode(word.as_bytes());
            return Ok(self.finder.find(&Wanted::Wildcard(pattern), section));
        }
        let pages = self.finder.find(&Wanted::Name(word), section);
        if pages.is_empty() && section.is_none() {
            if let Some((name, section)) = self.finder.split(word) {
                return Ok(self.finder.find(&Wanted::Name(name), Some(&section)));
            }
        }
        Ok(pages)
    }

    /// `man git diff` reads git-diff(1) when there is one.
    fn subpage(&self, word: &OsStr, next: &OsStr, section: Option<&str>) -> Option<Vec<Page>> {
        [b"-", b"_"].into_iter().find_map(|dash| {
            let name = [word.as_bytes(), dash, next.as_bytes()].concat();
            let pages = self
                .finder
                .find(&Wanted::Name(OsStr::from_bytes(&name)), section);
            (!pages.is_empty()).then_some(pages)
        })
    }

    /// Show the pages in turn, or the first that leads somewhere. Returns
    /// whether there was one.
    fn show(&self, pages: Vec<Page>, session: &mut Session) -> io::Result<bool> {
        let every = self.all || self.regex || self.wildcard || self.everywhere;
        let mut seen = HashSet::new();
        for mut found in pages {
            let Some((file, text)) = find::resolve(NAME, &found, &session.named) else {
                continue;
            };
            if !seen.insert(file.clone()) {
                continue;
            }
            found.file = file;
            session.show(&found, text)?;
            if !every {
                break;
            }
        }
        Ok(!seen.is_empty())
    }

    fn run(&self, operands: &[&OsStr], session: &mut Session) -> io::Result<()> {
        let mut section = None;
        let mut words = operands.iter().copied().peekable();
        while let Some(word) = words.next() {
            if let (Some(next), true) = (words.peek(), self.finder.is_section(word)) {
                let given = word.to_str();
                // A page with a section's name is meant when the next word is
                // no page of that section.
                let page = || self.finder.find(&Wanted::Name(word), section.as_deref());
                let there = |word| !self.finder.find(&Wanted::Name(word), given).is_empty();
                let plain = !(self.regex || self.wildcard || self.everywhere);
                if !plain || there(next) || page().is_empty() {
                    section = given.map(str::to_owned);
                    continue;
                }
            }
            if word.as_bytes().contains(&b'/') && !self.everywhere {
                if !local(Path::new(word), session)? {
                    missing(word, None);
                    session.fail(NO_MATCH);
                }
                continue;
            }
            let plain = !(self.regex || self.wildcard || self.everywhere);
            let next = words.peek().filter(|_| plain && self.subpages);
            let pages = match next.and_then(|next| self.subpage(word, next, section.as_deref())) {
                Some(pages) => {
                    words.next();
                    pages
                }
                None => match self.matches(word, section.as_deref()) {
                    Ok(pages) => pages,
                    Err(status) => {
                        session.fail(status);
                        continue;
                    }
                },
            };
            if self.show(pages, session)? {
                continue;
            }
            missing(word, section.as_deref());
            let number = word.as_bytes().first().is_some_and(u8::is_ascii_digit);
            if section.is_none() && operands.len() == 1 && number && self.finder.is_section(word) {
                let mut hint =
                    b"(Alternatively, what manual page do you want from section ".to_vec();
                hint.extend_from_slice(word.as_bytes());
                hint.extend_from_slice(b"?)\nFor example, try 'man man'.\n");
                bu_sys::messages().write_all(&hint)?;
                session.fail(FAILURE);
            } else if session.status == 0 {
                session.status = NO_MATCH;
            }
        }
        Ok(())
    }
}

fn missing(word: &OsStr, section: Option<&str>) {
    let mut line = b"No manual entry for ".to_vec();
    line.extend_from_slice(&command::shown(word.as_bytes()));
    if let Some(section) = section {
        line.extend_from_slice(b" in section ");
        line.extend_from_slice(section.as_bytes());
    }
    line.push(b'\n');
    let _ = io::stderr().write_all(&line);
}

/// Show a page file, or `-` for standard input. Returns whether it is there.
fn local(file: &Path, session: &mut Session) -> io::Result<bool> {
    let name = file.as_os_str();
    if name == "-" && session.path_only {
        bu_sys::stdout().write_all(b"-\n")?;
        return Ok(true);
    }
    if name == "-" {
        match page::standard_input() {
            Ok(text) => {
                let page = Page {
                    root: PathBuf::new(),
                    file: name.into(),
                    name: "(stdin)".into(),
                    extension: OsString::new(),
                };
                session.show(&page, Ok(text))?;
            }
            Err(e) => session.trouble(name, &Trouble::Read(e)),
        }
        return Ok(true);
    }
    if let Err(e) = view::local(file) {
        complain(name, &bu_diag::file_error(&e));
        return Ok(false);
    }
    let found = Page {
        root: page::hierarchy(file),
        file: file.to_owned(),
        name: file.file_name().unwrap_or(name).to_owned(),
        extension: OsString::new(),
    };
    let text = match session.path_only {
        true => Ok(Vec::new()),
        false => page::read(file),
    };
    session.show(&found, text)?;
    Ok(true)
}

/// The value of an option as text, which these options' values are.
fn text(parsed: &Parsed<'_>, name: &str) -> Option<String> {
    parsed
        .last(name)
        .map(|value| value.to_string_lossy().into_owned())
}

fn run(parsed: &Parsed<'_>) -> Result<u8, ExitCode> {
    let diag = Diagnostics(NAME);
    let (exact, keyword) = (parsed.has("whatis"), parsed.has("apropos"));
    if exact && keyword {
        return Err(COMMAND.usage("-f -k : incompatible options"));
    }
    let config = Config::read(NAME, parsed.last("config-file"))?;
    let (roots, _) = search::paths(&config, parsed);
    let mut unique: Vec<PathBuf> = Vec::new();
    for root in roots {
        if !unique.contains(&root) {
            unique.push(root);
        }
    }
    let roots = unique;
    let sections = parsed
        .last("sections")
        .filter(|list| !list.is_empty())
        .map(search::sections)
        .unwrap_or_default();
    let output = |result: io::Result<u8>| match result {
        Ok(status) => Ok(status),
        // The reader, such as head(1), has enough.
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(SUCCESS),
        Err(e) => Err(diag.error(bu_diag::file_error(&e), TROUBLE)),
    };
    if exact || keyword {
        if parsed.operands.is_empty() {
            let command = if exact { "whatis" } else { "apropos" };
            let _ = writeln!(bu_sys::stdout(), "{command} what?");
            return Err(FAILURE.into());
        }
        let options = search::Options {
            summaries: keyword,
            regex: parsed.has("regex"),
            wildcard: parsed.has("wildcard"),
            sections,
            ..Default::default()
        };
        return output(search::run(
            NAME,
            &config,
            &roots,
            &parsed.operands,
            &options,
        ));
    }
    let path_only = ["path", "where", "location"].iter().any(|o| parsed.has(o));
    if parsed.operands.is_empty() {
        if path_only {
            let mut line = config::join(&roots);
            line.push(b'\n');
            return output(bu_sys::stdout().write_all(&line).map(|()| 0));
        }
        let _ = writeln!(
            io::stderr(),
            "What manual page do you want?\nFor example, try 'man man'."
        );
        return Err(FAILURE.into());
    }
    let mut session = session(parsed, path_only, &roots)?;
    let sections = if sections.is_empty() {
        env::var_os("MANSECT")
            .map(|list| search::sections(&list))
            .unwrap_or_default()
    } else {
        sections
    };
    let mut finder = Finder::new(&config, &roots, sections);
    finder.extension = text(parsed, "extension").filter(|e| !e.is_empty());
    finder.names_only = parsed.has("names-only");
    let case = parsed
        .options
        .iter()
        .rfind(|o| matches!(o.name, "ignore-case" | "match-case"));
    finder.ignore_case = case.is_none_or(|o| o.name == "ignore-case");
    let lookup = Lookup {
        finder,
        regex: parsed.has("regex"),
        wildcard: parsed.has("wildcard"),
        everywhere: parsed.has("global-apropos"),
        all: parsed.has("all"),
        subpages: !parsed.has("no-subpages"),
    };
    let result = if parsed.has("local-file") {
        parsed.operands.iter().try_for_each(|file| {
            // As in the reference, the last file decides.
            session.status = 0;
            if !local(Path::new(file), &mut session)? {
                session.fail(NO_MATCH);
            }
            Ok(())
        })
    } else {
        lookup.run(&parsed.operands, &mut session)
    };
    output(result.map(|()| session.status))
}

/// The warnings that --warnings chooses: kinds with commas between, and with a !
/// before one that is not wanted.
fn warnings(parsed: &Parsed<'_>) -> Warnings {
    let mut warnings = Warnings::default();
    if !parsed.has("warnings") {
        return warnings;
    }
    let list = text(parsed, "warnings").unwrap_or_else(|| "mac".into());
    for kind in list.split(',').map(str::trim).filter(|k| !k.is_empty()) {
        let (kind, on) = match kind.strip_prefix('!') {
            Some(kind) => (kind, false),
            None => (kind, true),
        };
        if !warnings.choose(kind, on) {
            bu_sys::eprintln!("troff: error: unrecognized warning category '{kind}'");
        }
    }
    warnings
}

fn session(parsed: &Parsed<'_>, path_only: bool, roots: &[PathBuf]) -> Result<Session, ExitCode> {
    let diag = Diagnostics(NAME);
    // man(1): eqn, grap, pic, refer, tbl, and vgrind.
    let filters = text(parsed, "preprocessor")
        .or_else(|| env::var("MANROFFSEQ").ok())
        .filter(|list| !list.is_empty());
    if let Some(list) = &filters {
        if let Some(program) = view::missing(list) {
            return Err(diag.error(
                format!("can't execute {program}: No such file or directory"),
                CHILD,
            ));
        }
        if let Some(other) = list.chars().find(|c| !"ept".contains(*c)) {
            bu_sys::eprintln!("{NAME}: ignoring unknown preprocessor '{other}'");
        }
    }
    // Of the options that name a device, the last one does. Its output is as it is.
    let last = parsed
        .options
        .iter()
        .rfind(|o| matches!(o.name, "troff-device" | "html" | "gxditview"));
    let device = match last {
        Some(option) if option.name == "html" => Some("html".into()),
        Some(option) if option.name == "troff-device" => {
            Some(option.value.map_or("ps".into(), OsStr::to_string_lossy))
        }
        Some(_) => Some("ps".into()),
        None => (parsed.has("troff") || parsed.has("ditroff")).then(|| "ps".into()),
    };
    let place = match last {
        Some(option) if option.name == "html" => Place::Browser(option.value.map(OsStr::to_owned)),
        Some(option) if option.name == "gxditview" => Place::Window,
        _ => Place::Output,
    };
    let raw = match &device {
        Some(name) => match Device::named(name) {
            // A character set is one of a terminal.
            Some(device)
                if !device.is_terminal()
                    && parsed.has("encoding")
                    && matches!(place, Place::Output) =>
            {
                None
            }
            Some(device) => Some(device),
            None => return Err(diag.error(format!("-T: device '{name}' is not available"), CHILD)),
        },
        None => None,
    };
    let device = device.filter(|_| raw.is_some_and(|raw| !raw.is_terminal()));
    let terminal = raw.is_none() && io::stdout().is_terminal();
    let encoding = if let Some(device) = raw {
        Some(Encoding {
            device,
            convert: None,
        })
    } else if let Some(name) = text(parsed, "encoding") {
        let known = Encoding::named(&name);
        if known.is_none() {
            return Err(COMMAND.usage(format!("-E: unknown character set '{name}'")));
        }
        known
    } else if env::var_os("TERM").is_some_and(|v| v == "breenix") {
        // The font of Breenix's console, which has its own terminal type.
        Encoding::named("ascii")
    } else {
        None
    };
    let kept = |name: &str| env::var_os(name).is_some_and(|v| !v.is_empty());
    Ok(Session {
        format: Format {
            // The last column stays free, so that a full line does not wrap.
            width: raw
                .is_none()
                .then(|| search::width().saturating_sub(1).max(1)),
            encoding: encoding.unwrap_or_else(Encoding::of_locale),
            hyphenate: !(parsed.has("no-hyphenation") || parsed.has("nh")),
            justify: !(parsed.has("no-justification") || parsed.has("nj")),
            plain: raw.is_none() && !terminal && !kept("MAN_KEEP_FORMATTING"),
            warnings: (!terminal || kept("MAN_KEEP_STDERR")).then(|| warnings(parsed)),
            filters,
            device: device.map(Into::into),
            intermediate: matches!(place, Place::Window) || raw.is_some() && parsed.has("ditroff"),
        },
        terminal,
        place,
        ask: terminal && io::stdin().is_terminal(),
        pager: parsed.last("pager").map(OsStr::to_owned),
        prompt: parsed.last("prompt").map(OsStr::to_owned),
        recode: text(parsed, "recode"),
        path_only,
        roots: roots.to_owned(),
        named: Named::open(roots),
        locale: text(parsed, "locale")
            .or_else(|| config::locales().pop())
            .unwrap_or_default(),
        shown: false,
        status: 0,
    })
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let mut args = env::var_os("MANOPT").map_or_else(Vec::new, |text| words(&text));
    args.extend(argv.skip(1));
    let mut parsed = match COMMAND.parse(&args) {
        Ok(parsed) => parsed,
        Err(status) => return status,
    };
    if let Some(last) = parsed.options.iter().rposition(|o| o.name == "default") {
        parsed.options.drain(..=last);
    }
    if let Some(reason) = parsed.options.iter().find_map(|o| unavailable(o.name)) {
        return Diagnostics(NAME).error(reason, FAILURE);
    }
    if let Err(e) = bu_sys::outlive_reader() {
        return Diagnostics(NAME).error(e, FAILURE);
    }
    match run(&parsed) {
        Ok(status) => status.into(),
        Err(status) => status,
    }
}
