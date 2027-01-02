//! Functions about the last keys, the command line that is typed, the calls that led here, the
//! copies for -r, and the terminal: Vim's reference manual, builtin.txt.
use super::{
    builtin::number,
    commands::after_address,
    editing::{dictionary, item},
    interrupt::INTERRUPTED,
    recovery,
    script::{Thrown, THROWN},
    startup::Source,
    value::Value,
    Editor, Result,
};
use bu_bytes::ByteSlice;
use std::{
    cell::{Cell, RefCell},
    ffi::OsStr,
    io::Write,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
};
use Value::{List, Number, Text};

thread_local! {
    /// What setcellwidths() says, from the lowest character to the highest one, and whether it
    /// says anything.
    static WIDTHS: RefCell<Vec<[i64; 3]>> = const { RefCell::new(Vec::new()) };
    static ANY: Cell<bool> = const { Cell::new(false) };
}

/// How many columns a character has: as the locale says it, or a script.
pub fn width_of(c: char) -> i8 {
    if !ANY.get() || c < '\u{80}' {
        return bu_locale::wcwidth(c);
    }
    let n = i64::from(u32::from(c));
    let own = WIDTHS.with_borrow(|all| {
        let at = all.partition_point(|part| part[0] <= n).checked_sub(1)?;
        (n <= all[at][1]).then_some(all[at][2] as i8)
    });
    own.unwrap_or_else(|| bu_locale::wcwidth(c))
}

fn set_widths(all: Vec<[i64; 3]>) -> Vec<[i64; 3]> {
    ANY.set(!all.is_empty());
    WIDTHS.replace(all)
}

/// Where the word starts that a command line ends with, and what kind of name it is.
/// Vim's reference manual, cmdline-completion and :command-completion.
pub(crate) fn kind_of_word(editor: &Editor, line: &[u8]) -> (usize, Vec<u8>) {
    let mut rest = line;
    loop {
        let Some(after) = after_address(rest) else {
            return (0, Vec::new());
        };
        let from = line.len() - after.len();
        if let Some(shell) = after.strip_prefix(b"!") {
            return shell_word(line, shell);
        }
        let letters = after.iter().take_while(|b| b.is_ascii_alphabetic()).count();
        let own = editor.has_command(
            &after[..after
                .iter()
                .take_while(|b| b.is_ascii_alphanumeric())
                .count()],
        );
        let letters = if own > 0 {
            after
                .iter()
                .take_while(|b| b.is_ascii_alphanumeric())
                .count()
        } else {
            letters
        };
        let (name, args) = after.split_at(letters);
        if args.is_empty() {
            return (from, b"command".to_vec());
        }
        if name.is_empty() {
            return (from, Vec::new());
        }
        let blank = |line: &[u8]| {
            let bare = |at: &usize| *at == 0 || line[at - 1] != b'\\';
            let at = (0..line.len())
                .filter(bare)
                .rfind(|at| matches!(line[*at], b' ' | b'\t'));
            at.map_or(0, |at| at + 1)
        };
        let words = args.strip_prefix(b"!").unwrap_or(args).trim_ascii_start();
        let start = line.len() - words.len();
        let last = start + blank(words);
        if own > 0 {
            let kind = editor
                .own_completes(name)
                .map_or(Vec::new(), |(kind, call)| match call.is_empty() {
                    true => kind.to_vec(),
                    false => [kind, b",", call].concat(),
                });
            return (last, kind);
        }
        let full = super::endings::command_named(name).unwrap_or_default();
        if full == "substitute" || full == "global" || full == "vglobal" {
            return (from, Vec::new());
        }
        let bar = (0..words.len()).filter(|at| *at == 0 || words[at - 1] != b'\\');
        let bar = bar.filter(|at| words[*at] == b'|').next_back();
        let kind = match full {
            "aboveleft" | "belowright" | "botright" | "bufdo" | "argdo" | "confirm" | "hide"
            | "keepalt" | "keepjumps" | "keepmarks" | "leftabove" | "lockmarks" | "noautocmd"
            | "rightbelow" | "silent" | "tab" | "tabdo" | "topleft" | "verbose" | "vertical"
            | "windo" => {
                rest = words;
                continue;
            }
            "call" | "echo" | "echomsg" | "echon" | "echoerr" | "elseif" | "eval" | "execute"
            | "if" | "let" | "return" | "unlet" | "while" | "for" | "const" | "throw" => {
                let part = |b: &u8| b.is_ascii_alphanumeric() || b"_:#&$".contains(b);
                let at = words.iter().rposition(|b| !part(b)).map_or(0, |at| at + 1);
                let first = words[..at].trim_ascii().is_empty();
                let kind: &[u8] = match full {
                    "call" if first => b"function",
                    "let" | "const" | "for" if first => b"var",
                    "unlet" => b"var",
                    _ => b"expression",
                };
                return (start + at, kind.to_vec());
            }
            _ if bar.is_some() => {
                rest = &words[bar.unwrap_or(0) + 1..];
                continue;
            }
            "emenu" | "popup" => return (last, b"menu".to_vec()),
            name if name.ends_with("menu") => return (last, b"menu".to_vec()),
            "set" | "setlocal" | "setglobal" => {
                let word = &line[last..];
                return match word.iter().position(|b| *b == b'=') {
                    None => (last, b"option".to_vec()),
                    Some(at) => {
                        let name = &word[..at];
                        let name = match name.split_last() {
                            Some((b'+' | b'-' | b'^', name)) => name,
                            _ => name,
                        };
                        let files = [
                            &b"backupdir"[..],
                            b"cdpath",
                            b"dictionary",
                            b"directory",
                            b"path",
                            b"runtimepath",
                            b"spellfile",
                            b"tags",
                            b"thesaurus",
                            b"undodir",
                        ];
                        let full = super::settings::full_name_of(name);
                        let files = full.is_some_and(|name| files.contains(&name.as_bytes()));
                        let word = &word[at + 1..];
                        let comma = word.iter().rposition(|b| *b == b',').map_or(0, |at| at + 1);
                        let kind = if files { b"file".to_vec() } else { Vec::new() };
                        (last + at + 1 + if files { comma } else { 0 }, kind)
                    }
                };
            }
            "edit" | "ex" | "visual" | "view" | "next" | "read" | "write" | "update" | "wq"
            | "Explore" | "Sexplore" | "Vexplore" | "Texplore" | "xit" | "exit" | "saveas"
            | "split" | "vsplit" | "sview" | "new" | "vnew" | "tabnew" | "tabedit" | "source"
            | "recover" | "args" | "argadd" | "argedit" | "badd" | "balt" | "arglocal"
            | "argglobal" | "mksession" | "mkview" | "mkexrc" | "mkvimrc" | "file" | "wnext"
            | "diffsplit" | "diffpatch" | "cfile" | "lfile" | "make" | "grep" | "vimgrep"
            | "find" | "sfind" => {
                if let Some(shell) = words.strip_prefix(b"!") {
                    return shell_word(line, shell);
                }
                "file"
            }
            "argdelete" => "arglist",
            "cd" | "chdir" | "lcd" | "tcd" => "dir_in_path",
            "buffer" | "sbuffer" | "bdelete" | "bwipeout" | "bunload" => "buffer",
            "diffget" | "diffput" => "diff_buffer",
            "setfiletype" => "filetype",
            "colorscheme" => "color",
            "compiler" => "compiler",
            "behave" => "behave",
            "highlight" | "match" => "highlight",
            "sign" => "sign",
            "tag" | "stag" | "tselect" | "stselect" | "tjump" | "stjump" => "tag",
            "help" => "help",
            "autocmd" | "doautocmd" => "event",
            "augroup" => "augroup",
            "history" => "history",
            "messages" => "messages",
            "packadd" => "packadd",
            "runtime" => "runtime",
            "scriptnames" => "scriptnames",
            "terminal" => return shell_word(line, words),
            "language" => {
                let word = &line[last..];
                return match words.trim_ascii_start().len() == word.len() {
                    // The first one can be a kind too.
                    true => (last, b"language".to_vec()),
                    false => (last, b"locale".to_vec()),
                };
            }
            "" if super::maps::NAMES.iter().any(|own| own.as_bytes() == name) => "mapping",
            _ if super::maps::NAMES.contains(&full) => "mapping",
            _ => "",
        };
        return (last, kind.into());
    }
}
fn shell_word(line: &[u8], shell: &[u8]) -> (usize, Vec<u8>) {
    let start = line.len() - shell.trim_ascii_start().len();
    match line[start..]
        .iter()
        .rposition(|b| matches!(b, b' ' | b'\t'))
    {
        None => (start, b"shellcmd".to_vec()),
        Some(at) => (start + at + 1, b"file".to_vec()),
    }
}

impl Editor {
    pub(crate) fn on_further(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        let nothing = || Text(Vec::new());
        Ok(Some(match name {
            // What only a graphical window has.
            b"browse" | b"browsedir" | b"getfontname" | b"getmouseshape" | b"windowsversion"
            // No other program can send commands here.
            | b"serverlist" => {
                nothing()
            }
            b"foreground" | b"getimstatus" | b"cscope_connection" => Number(0),
            b"getcellpixels" => {
                let size = bu_sys::terminal::window_size(std::os::fd::AsFd::as_fd(&std::io::stdout()));
                let each = |all: u16, cells: u16| number(usize::from(all / cells.max(1)));
                size.map_or(Vec::new(), |size| {
                    vec![each(size.ws_xpixel, size.ws_col), each(size.ws_ypixel, size.ws_row)]
                })
                .into()
            }
            // vi does not ask the terminal, and says that it does not know.
            b"terminalprops" => {
                let names =
                    ["cursor_style", "cursor_blink_mode", "underline_rgb", "mouse", "kitty"];
                dictionary(names.map(|name| (name, Text(b"u".to_vec()))))
            }
            b"echoraw" => {
                let text = given[0].text()?;
                if self.ask {
                    self.say_pending(out)?;
                    let mut screen = std::io::stdout().lock();
                    screen.write_all(&text).and_then(|()| screen.flush()).map_err(|_| super::WRITE)?;
                }
                Number(0)
            }
            b"interrupt" if self.trying > 0 => {
                self.thrown = Some(Thrown {
                    text: b"Vim:Interrupt".to_vec(),
                    place: self.throw_place(),
                    chain: self.chain(),
                    error: Some(INTERRUPTED),
                    open: false,
                });
                return Err(THROWN);
            }
            b"interrupt" => return Err(INTERRUPTED),
            b"getcharmod" => Number(self.key_signs),
            b"getcharsearch" => dictionary([
                ("char", Text(self.looked_for.1.clone())),
                ("forward", self.looked_for.0.is_ascii_lowercase().into()),
                ("until", self.looked_for.0.eq_ignore_ascii_case(&b't').into()),
            ]),
            b"setcharsearch" => {
                if let Some(text) = item(&given[0], "char") {
                    let text = text.text()?;
                    let end = text.units().next().map_or(0, bu_bytes::Unit::width);
                    self.looked_for.1 = text[..end].to_vec();
                }
                let (mut forward, mut until) =
                    (self.looked_for.0.is_ascii_lowercase(), self.looked_for.0.eq_ignore_ascii_case(&b't'));
                for (name, on) in [("forward", &mut forward), ("until", &mut until)] {
                    if let Some(value) = item(&given[0], name) {
                        *on = value.number()? != 0;
                    }
                }
                self.looked_for.0 = match (forward, until) {
                    (true, true) => b't',
                    (true, false) => b'f',
                    (false, true) => b'T',
                    (false, false) => b'F',
                };
                Number(0)
            }
            b"getcellwidths" => {
                let all = WIDTHS.with_borrow(Clone::clone).into_iter();
                all.map(|part| part.map(Number).to_vec().into()).collect::<Vec<_>>().into()
            }
            b"setcellwidths" => {
                self.set_cell_widths(&given[0])?;
                Number(0)
            }
            b"getcmdcompltype" | b"getcmdcomplpat" => {
                let line = match &self.typing {
                    Some((b':', line, at)) => line[..(*at).min(line.len())].to_vec(),
                    _ => return Ok(Some(nothing())),
                };
                let (from, kind) = kind_of_word(self, &line);
                Text(if name == b"getcmdcompltype" { kind } else { line[from..].to_vec() })
            }
            // Nothing runs while input() asks.
            b"getcmdprompt" => nothing(),
            b"getstacktrace" => self.stack_of_calls(out),
            b"swapfilelist" => {
                let mut all = Vec::new();
                for folder in recovery::folders(self.value("directory")) {
                    let folder = super::files::expanded(&folder);
                    let Ok(names) = std::fs::read_dir(Path::new(OsStr::from_bytes(&folder))) else {
                        continue;
                    };
                    let names = names.filter_map(|entry| Some(entry.ok()?.path()));
                    let mut names: Vec<_> = names.filter(|path| recovery::is_copy(path)).collect();
                    names.sort();
                    all.extend(names.into_iter().map(|path| Text(path.as_os_str().as_bytes().into())));
                }
                all.into()
            }
            b"swapinfo" => {
                let path = given[0].text()?;
                let path = Path::new(OsStr::from_bytes(&path));
                let failed = |why: &str| dictionary([("error", Text(why.into()))]);
                let Ok(meta) = std::fs::metadata(path) else {
                    return Ok(Some(failed("Cannot open file")));
                };
                if !meta.is_file() || meta.len() == 0 {
                    return Ok(Some(failed("Cannot read file")));
                }
                let Some((file, process)) = recovery::copy_of(path) else {
                    return Ok(Some(failed("Not a swap file")));
                };
                let host = self.builtin(b"hostname", Vec::new(), out)?;
                let user = bu_sys::owner_name(meta.uid()).unwrap_or_default();
                dictionary([
                    ("version", Text(b"vi".to_vec())),
                    ("user", Text(user.as_bytes().into())),
                    ("host", host),
                    ("fname", Text(file)),
                    ("pid", Number(process.map_or(0, i64::from))),
                    ("mtime", Number(meta.mtime())),
                    ("inode", Number(meta.ino() as i64)),
                    ("dirty", Number(1)),
                ])
            }
            _ => return Ok(None),
        }))
    }
    fn set_cell_widths(&mut self, wanted: &Value) -> Result<()> {
        let List(list) = wanted else {
            return Err("E1211: List required for argument 1");
        };
        let mut all: Vec<[i64; 3]> = Vec::new();
        for (at, part) in list.items.borrow().iter().enumerate() {
            let mut wrong =
                |what: &str| self.blame(format!("List item {at} {what}").as_bytes(), "E1109:");
            let List(part) = part else {
                return Err(wrong("is not a List"));
            };
            let part = part.items.borrow();
            let numbers: Vec<_> = part
                .iter()
                .filter_map(|n| if let Number(n) = n { Some(*n) } else { None })
                .collect();
            if numbers.first().is_some_and(|low| *low < 0x80) {
                return Err("E1114: Only values of 0x80 and higher supported");
            }
            let [low, high, width] = numbers[..] else {
                let what = format!("List item {at} does not contain 3 numbers");
                return Err(self.blame(what.as_bytes(), "E1110:"));
            };
            if part.len() != 3 {
                let what = format!("List item {at} does not contain 3 numbers");
                return Err(self.blame(what.as_bytes(), "E1110:"));
            }
            if high < low {
                let what = format!("List item {at} range invalid");
                return Err(self.blame(what.as_bytes(), "E1111:"));
            }
            if !(1..=2).contains(&width) {
                let what = format!("List item {at} cell width invalid");
                return Err(self.blame(what.as_bytes(), "E1112:"));
            }
            all.push([low, high, width]);
        }
        all.sort_unstable();
        if let Some(pair) = all.windows(2).find(|pair| pair[1][0] <= pair[0][1]) {
            let what = format!("Overlapping ranges for {:#x}", pair[1][0]);
            return Err(self.blame(what.as_bytes(), "E1113:"));
        }
        let before = set_widths(all);
        for (option, error) in [
            ("listchars", "E834: Conflicts with value of 'listchars'"),
            ("fillchars", "E835: Conflicts with value of 'fillchars'"),
        ] {
            let value = self.value(option);
            let fits = match option {
                "listchars" => super::ListChars::parse(value).is_some(),
                _ => super::settings::FillChars::parse(value).is_some(),
            };
            if !fits {
                set_widths(before);
                return Err(error);
            }
        }
        self.settings.version += 1;
        Ok(())
    }
    /// getstacktrace(): the scripts, events, and functions that led here.
    fn stack_of_calls(&mut self, out: &mut dyn Write) -> Value {
        let sources = self.sources.clone();
        let step = |source: &Source| {
            let event = source
                .name
                .windows(14)
                .any(|part| part == b" Autocommands ");
            let mut parts = Vec::new();
            let (mut file, row) = (source.file.clone(), source.from.1 + source.row);
            if source.function {
                let script = self.scripts.get(source.from.0.wrapping_sub(1));
                file = script.map(|name| super::names::absolute(name));
                let named = vec![Text(source.name.to_vec())];
                let function = self.builtin(b"function", named, out);
                parts.extend(function.ok().map(|function| ("funcref", function)));
            } else if event {
                parts.push(("event", Text(source.name.to_vec())));
            }
            parts.push(("filepath", Text(file.unwrap_or_default())));
            parts.push(("lnum", number(row)));
            dictionary(parts)
        };
        sources.iter().map(step).collect::<Vec<_>>().into()
    }
}
