//! Sessions and views: :mksession, :mkview, :loadview, :mkexrc, and :mkvimrc write a script that
//! brings windows, files, folds, and options back. Vim's reference manual, starting.txt
//! (views-sessions and save-settings). The script is our own, of commands that Vim has too.
use super::{
    builtin::path_of,
    file::{self, Way},
    locks::Changes,
    maps::WindowCommand,
    names,
    texts::name_escaped,
    value::Value,
    Editor, Input, Nest, Result, Shape,
};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{ErrorKind, Write},
    path::PathBuf,
};

const THERE: &str = "It exists";

/// What a command writes, or reads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Saved {
    Session,
    View,
    /// Read a view.
    Load,
    /// Mappings and options, for .vimrc or for .exrc.
    Settings {
        vimrc: bool,
    },
}

/// The words of sessionoptions or viewoptions.
struct Wants(Vec<Vec<u8>>);
impl Wants {
    fn has(&self, word: &str) -> bool {
        self.0.iter().any(|own| own == word.as_bytes())
    }
    /// The options and mappings of a window and of a text.
    fn local(&self) -> bool {
        self.has("options") || self.has("localoptions")
    }
}

/// How the names of files are written.
enum Base {
    Whole,
    /// Those below a folder start there.
    Below(Vec<u8>),
}
impl Base {
    fn name(&self, whole: &[u8]) -> Vec<u8> {
        if let Self::Below(folder) = self {
            let short = names::under(whole, folder, b"");
            if short != whole {
                return name_escaped(&short);
            }
        }
        whole_name(whole)
    }
}
/// A whole name, with ~ for the home folder.
fn whole_name(whole: &[u8]) -> Vec<u8> {
    match names::from_home(whole.to_vec()) {
        name if name.starts_with(b"~/") => [b"~", &name_escaped(&name[1..])[..]].concat(),
        name if name == b"~" => name,
        _ => name_escaped(whole),
    }
}

/// A value as a script has it.
pub(crate) fn as_code(value: &Value) -> Option<Vec<u8>> {
    let text = match value {
        Value::Number(n) => return Some(n.to_string().into_bytes()),
        Value::Float(_) => return value.written().ok(),
        Value::Text(text) => text,
        _ => return None,
    };
    if !text.iter().any(|b| b.is_ascii_control()) {
        return Some([b"'", &text.replace_all(b"'", b"''")[..], b"'"].concat());
    }
    let mut out = b"\"".to_vec();
    for &b in text {
        match b {
            b'\n' => out.extend(b"\\n"),
            b'"' | b'\\' => out.extend([b'\\', b]),
            _ if b.is_ascii_control() => out.extend(format!("\\x{b:02x}").bytes()),
            _ => out.push(b),
        }
    }
    out.push(b'"');
    Some(out)
}

trait Replace {
    fn replace_all(&self, from: &[u8], to: &[u8]) -> Vec<u8>;
}
impl Replace for Vec<u8> {
    fn replace_all(&self, from: &[u8], to: &[u8]) -> Vec<u8> {
        let (mut out, mut at) = (Vec::with_capacity(self.len()), 0);
        while at < self.len() {
            if self[at..].starts_with(from) {
                out.extend(to);
                at += from.len();
            } else {
                out.push(self[at]);
                at += 1;
            }
        }
        out
    }
}

/// Add a line of some parts. One with a newline in it, which the name of a file can have, would
/// be another command, and is left out.
fn line(script: &mut Vec<u8>, parts: &[&[u8]]) {
    if parts.iter().any(|part| part.contains(&b'\n')) {
        return;
    }
    parts.iter().for_each(|part| script.extend(*part));
    script.push(b'\n');
}
fn add(script: &mut Vec<u8>, text: &str) {
    line(script, &[text.as_bytes()]);
}

/// The windows of a page that are saved, each with its place in the list of them all.
fn kept(nest: &Nest, saved: &dyn Fn(usize) -> bool) -> Option<Nest> {
    let all = |parts: &[Nest], make: fn(Vec<Nest>) -> Nest| {
        let mut parts: Vec<_> = parts.iter().filter_map(|part| kept(part, saved)).collect();
        match parts.len() {
            0 => None,
            1 => parts.pop(),
            _ => Some(make(parts)),
        }
    };
    match nest {
        Nest::Window(id) => saved(*id).then_some(Nest::Window(*id)),
        Nest::Row(parts) => all(parts, Nest::Row),
        Nest::Column(parts) => all(parts, Nest::Column),
    }
}
fn windows_of(nest: &Nest, all: &mut Vec<usize>) {
    match nest {
        Nest::Window(id) => all.push(*id),
        Nest::Row(parts) | Nest::Column(parts) => {
            parts.iter().for_each(|part| windows_of(part, all))
        }
    }
}
/// The commands that split a window as a page was split.
fn splits(nest: &Nest, depth: usize, script: &mut Vec<u8>) {
    let (parts, split) = match nest {
        Nest::Window(_) => return,
        Nest::Row(parts) => (parts, "vsplit"),
        Nest::Column(parts) => (parts, "split"),
    };
    add(script, &format!("let s:part{depth} = [win_getid()]"));
    for _ in 1..parts.len() {
        add(script, split);
        add(script, &format!("call add(s:part{depth}, win_getid())"));
    }
    for (n, part) in parts.iter().enumerate() {
        if !matches!(part, Nest::Window(_)) {
            add(script, &format!("call win_gotoid(s:part{depth}[{n}])"));
            splits(part, depth + 1, script);
        }
    }
}

/// The options that windows are made with, which come back at the end.
const MADE_WITH: [(&str, &str); 8] = [
    ("splitbelow", "1"),
    ("splitright", "1"),
    ("equalalways", "1"),
    ("winminheight", "0"),
    ("winheight", "1"),
    ("winminwidth", "0"),
    ("winwidth", "1"),
    ("shortmess", "'aoO'"),
];
/// The options that say how lines are folded.
const OF_FOLDS: [&str; 8] = [
    "foldexpr",
    "foldmarker",
    "foldignore",
    "foldlevel",
    "foldminlines",
    "foldnestmax",
    "foldenable",
    "foldmethod",
];

impl Editor {
    pub(crate) fn save_session(
        &mut self,
        what: Saved,
        force: bool,
        args: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let args = args.trim_ascii();
        // Vim's reference manual, :mkview and :loadview: a digit is one of the views of a file.
        let numbered = args.is_empty() || matches!(args, [b'0'..=b'9']);
        if what == Saved::Load || what == Saved::View && numbered {
            if what == Saved::Load && !numbered {
                return Err(self.blame(args, "Trailing characters"));
            }
            let name = self.view_name(args)?;
            if what == Saved::Load {
                // It is below ~/.vim, and nobody named it.
                return self.source(&name, true, input, out);
            }
            let folder = path_of(&name).parent().map(PathBuf::from);
            let folder = folder.filter(|folder| !folder.is_dir());
            if let Some(folder) = folder {
                self.may(Changes::Files)?;
                if std::fs::create_dir(&folder).is_err() {
                    let folder = std::os::unix::ffi::OsStrExt::as_bytes(folder.as_os_str());
                    return Err(self.blame(folder, super::disk::NO_FOLDER));
                }
            }
            let script = self.view(false, out)?;
            return self.write_script(&name, true, &script);
        }
        let name = match (args, what) {
            (b"", Saved::Session) => b"Session.vim".to_vec(),
            (b"", Saved::Settings { vimrc: true }) => b".vimrc".to_vec(),
            (b"", _) => b".exrc".to_vec(),
            _ => self.filename(args)?,
        };
        if path_of(&name).is_dir() {
            return Err(self.blame(&name, super::files::IS_FOLDER));
        }
        if !force && std::fs::symlink_metadata(path_of(&name)).is_ok() {
            return Err(self.blame(&name, THERE));
        }
        let script = match what {
            Saved::Session => self.session_script(&name, out)?,
            Saved::Settings { vimrc } => {
                let mut script = Vec::new();
                if vimrc {
                    add(&mut script, "version 6.0");
                }
                self.settings_script(&mut script, false);
                script
            }
            _ => self.view(true, out)?,
        };
        self.write_script(&name, force, &script)?;
        if what == Saved::Session {
            let whole = Value::Text(names::absolute(&name));
            self.set_variable(b"v:this_session", whole)?;
            let here = self.name.clone();
            self.fire("SessionWritePost", &here, out)?;
        }
        Ok(())
    }

    pub(crate) fn write_script(&mut self, name: &[u8], force: bool, script: &[u8]) -> Result<()> {
        self.may(Changes::Files)?;
        if !force {
            // Whoever makes one meanwhile keeps it: open(2), O_EXCL.
            let new = File::options()
                .write(true)
                .create_new(true)
                .open(path_of(name));
            let written =
                new.and_then(|mut file| file.write_all(script).and_then(|()| file.sync_all()));
            return written.map_err(|error| match error.kind() {
                ErrorKind::AlreadyExists => self.blame(name, THERE),
                _ => self.blame(name, "Cannot open for writing"),
            });
        }
        let way = Way {
            forced: force,
            ..Way::default()
        };
        file::replace(path_of(name), &way, |file| file.write_all(script))
            .map_err(|_| self.blame(name, "Cannot open for writing"))
    }

    /// Where a view of the file is kept. Measured: its whole name, where = is ==, / is =+, and
    /// the home folder is ~, with = after it, and with a number that and .vim.
    fn view_name(&mut self, number: &[u8]) -> Result<Vec<u8>> {
        if self.name.is_empty() {
            return Err("No current filename");
        }
        let mut made = super::files::expanded(self.value("viewdir"));
        if !made.ends_with(b"/") {
            made.push(b'/');
        }
        for b in names::from_home(names::absolute(&self.name)) {
            match b {
                b'/' => made.extend(b"=+"),
                b'=' => made.extend(b"=="),
                b => made.push(b),
            }
        }
        made.push(b'=');
        if !number.is_empty() {
            made.extend(number);
            made.extend(b".vim");
        }
        Ok(made)
    }

    /// Mappings, abbreviations, and the options with another value than the one from the start.
    fn settings_script(&self, script: &mut Vec<u8>, without_paths: bool) {
        add(script, "let s:cpoptions = &cpoptions");
        add(script, "set cpoptions&vim");
        script.extend(self.map_commands(None));
        add(script, "let &cpoptions = s:cpoptions");
        for (name, value) in self.changed_options() {
            if without_paths && matches!(name, "runtimepath" | "packpath") {
                continue;
            }
            if let Some(value) = as_code(&value) {
                line(script, &[b"let &g:", name.as_bytes(), b" = ", &value]);
            }
        }
    }

    /// The script of the window for a view. With `opens` it opens the file too.
    fn view(&mut self, opens: bool, out: &mut dyn Write) -> Result<Vec<u8>> {
        let wants = Wants(super::settings::items(self.value("viewoptions")));
        let shapes = self.windows_now(out)?;
        let shape = shapes.into_iter().find(|shape| shape.current);
        let shape = shape.unwrap_or_default();
        let mut script = Vec::new();
        add(&mut script, "let s:scrolloff = &g:scrolloff");
        add(&mut script, "set scrolloff=0");
        if opens {
            self.argument_script(self.argument_list(), &Base::Whole, &mut script);
            self.file_script(&shape, &Base::Whole, true, &mut script);
        }
        let place = wants.has("cursor");
        self.window_script(&shape, &wants, place, &mut script);
        if let Some(folder) = shape.folder.own().filter(|_| wants.has("curdir")) {
            let folder = std::os::unix::ffi::OsStrExt::as_bytes(folder.as_os_str());
            line(&mut script, &[b"lcd ", &whole_name(folder)]);
        }
        add(&mut script, "let &g:scrolloff = s:scrolloff");
        Ok(script)
    }

    /// Take the list of arguments with a number, 0 for the one that windows share, and fill it.
    fn argument_script(&self, list: usize, base: &Base, script: &mut Vec<u8>) {
        add(script, if list == 0 { "argglobal" } else { "arglocal" });
        add(script, "if argc() > 0 | %argdelete | endif");
        for name in self.names_of_list(list) {
            let name = base.name(&names::absolute(name));
            line(script, &[b"$argadd ", &name]);
        }
    }
    /// Open the file of the window.
    fn file_script(&self, shape: &Shape, base: &Base, terminals: bool, script: &mut Vec<u8>) {
        let name = self.name_of(shape.file).unwrap_or_default();
        if self.phase_of(shape.file).is_some() {
            let again = self.terminal_again(shape.file).filter(|_| terminals);
            line(script, &[&again.unwrap_or_else(|| b"enew".to_vec())]);
        } else if self.shows_list(shape.file).is_some() {
            add(script, "enew");
            add(script, "setlocal buftype=quickfix filetype=qf");
        } else if self.is_help(shape.file) {
            // It has its window already.
        } else if name.is_empty() {
            add(script, "enew");
        } else {
            let of_list = self.argument_names().get(self.index);
            match of_list.is_some_and(|own| own == name) {
                true => add(script, &format!("{}argument", self.index + 1)),
                false => line(script, &[b"edit ", &base.name(&names::absolute(name))]),
            }
        }
        let other = self.alternate_name();
        if !other.is_empty() && other != name {
            line(script, &[b"balt ", &base.name(&names::absolute(other))]);
        }
    }
    /// Options, mappings, folds, and the place of the window.
    fn window_script(&self, shape: &Shape, wants: &Wants, place: bool, script: &mut Vec<u8>) {
        if wants.local() {
            add(script, "let s:cpoptions = &cpoptions");
            add(script, "set cpoptions&vim");
            script.extend(self.map_commands(Some(self.number)));
            add(script, "let &cpoptions = s:cpoptions");
            for (name, value) in self.options_here() {
                let code = value.as_ref().and_then(as_code);
                match (value, code, name) {
                    // Another value of it would run the commands for the type again.
                    (_, Some(code), "filetype" | "syntax") => {
                        let name = name.as_bytes();
                        let parts: [&[u8]; 7] = [
                            b"if &l:",
                            name,
                            b" !=# ",
                            &code,
                            b" | let &l:",
                            name,
                            b" = ",
                        ];
                        line(script, &[&parts.concat(), &code, b" | endif"]);
                    }
                    (_, Some(code), _) => {
                        line(script, &[b"let &l:", name.as_bytes(), b" = ", &code]);
                    }
                    // It has the value for all.
                    (_, None, _) => add(script, &format!("setlocal {name}<")),
                }
            }
            if self.listed().binary_search(&self.number).is_err() {
                add(script, "setlocal nobuflisted");
            }
        } else if wants.has("folds") {
            for name in OF_FOLDS {
                let value = self.option_in(b"l:", name.as_bytes());
                if let Some(code) = value.as_ref().and_then(as_code) {
                    line(script, &[b"let &l:", name.as_bytes(), b" = ", &code]);
                }
            }
        }
        if wants.has("folds") {
            script.extend(self.fold_commands());
        }
        if place {
            let (row, col) = shape.place;
            let (above, height) = (row.saturating_sub(shape.top), shape.height.max(1));
            // As far down its window as it was, if that has another size now.
            let top = format!(
                "let s:top = {row} - ({above} * winheight(0) + {}) / {height}",
                height / 2
            );
            add(script, &top);
            let view = format!(
                "call winrestview({{'lnum': {row}, 'col': {col}, 'curswant': {col}, \
                 'leftcol': {}, 'topline': max([1, s:top])}})",
                shape.left
            );
            add(script, &view);
        }
    }

    fn session_script(&mut self, to: &[u8], out: &mut dyn Write) -> Result<Vec<u8>> {
        let wants = Wants(super::settings::items(self.value("sessionoptions")));
        let shapes = self.windows_now(out)?;
        let nests = self.nests_now(out)?;
        let whole = |editor: &Self, file: usize| match editor.name_of(file).unwrap_or_default() {
            b"" => Vec::new(),
            name => names::absolute(name),
        };
        let files: BTreeMap<usize, Vec<u8>> = (self.known_files())
            .collect::<Vec<_>>()
            .into_iter()
            .map(|file| (file, whole(self, file)))
            .collect();
        let bytes =
            |path: PathBuf| std::os::unix::ffi::OsStringExt::into_vec(path.into_os_string());
        let common = self.shared_folder().map(bytes).unwrap_or_default();
        let base = match (wants.has("sesdir"), wants.has("curdir")) {
            (true, _) => {
                let folder = path_of(&names::absolute(to)).parent().map(PathBuf::from);
                Base::Below(folder.map(bytes).unwrap_or_default())
            }
            (_, true) => Base::Below(common.clone()),
            _ => Base::Whole,
        };
        let mut script =
            b"\" A session: read it with :source, or start with the option -S.\n".to_vec();
        add(&mut script, "let g:SessionLoad = 1");
        if wants.has("options") {
            self.settings_script(&mut script, wants.has("skiprtp"));
        }
        if wants.has("globals") {
            self.global_script(&mut script);
        }
        add(&mut script, "let v:this_session = expand('<sfile>:p')");
        add(&mut script, "silent hide tabonly");
        add(&mut script, "silent hide only");
        // The windows that are made show an empty text first, which goes at the end.
        add(
            &mut script,
            "if bufname('%') != '' || &modified || line('$') > 1 || getline(1) != ''",
        );
        add(&mut script, "  silent hide enew");
        add(&mut script, "endif");
        add(&mut script, "let s:empty = bufnr('%')");
        if wants.has("sesdir") {
            let go = "execute 'cd ' . fnameescape(fnamemodify(v:this_session, ':h'))";
            add(&mut script, go);
        } else if wants.has("curdir") {
            line(&mut script, &[b"cd ", &whole_name(&common)]);
        }
        for (name, value) in MADE_WITH {
            add(&mut script, &format!("let s:{name} = &g:{name}"));
            add(&mut script, &format!("let &g:{name} = {value}"));
        }
        // It would be at the edge of a window, and not where it was.
        add(&mut script, "let s:scrolloff = &g:scrolloff");
        add(&mut script, "let &g:scrolloff = 0");
        for file in self.listed() {
            let name = files.get(&file).filter(|name| !name.is_empty());
            let shown = shapes.iter().any(|shape| shape.file == file);
            let kept = (wants.has("buffers") || shown) && self.phase_of(file).is_none();
            let Some(name) = name.filter(|_| kept) else {
                continue;
            };
            let row = self.last_row(file).to_string();
            line(
                &mut script,
                &[b"badd +", row.as_bytes(), b" ", &base.name(name)],
            );
        }
        self.argument_script(0, &base, &mut script);
        let here = shapes.iter().find(|shape| shape.current);
        let page = here.map_or(1, |shape| shape.page);
        let pages: Vec<usize> = match wants.has("tabpages") {
            true => (1..=nests.len()).collect(),
            false => vec![page],
        };
        for _ in 1..pages.len() {
            add(&mut script, "tab split");
        }
        for (at, &page) in pages.iter().enumerate() {
            if pages.len() > 1 {
                add(&mut script, &format!("tabnext {}", at + 1));
            }
            if let Some(nest) = nests.get(page - 1) {
                self.page_script(nest, &shapes, &wants, &base, &mut script, out)?;
            }
        }
        if pages.len() > 1 {
            add(&mut script, &format!("tabnext {page}"));
        }
        let gone = "if bufexists(s:empty) && bufname(s:empty) == '' && win_findbuf(s:empty) == []";
        add(&mut script, gone);
        add(&mut script, "  silent execute 'bwipeout ' . s:empty");
        add(&mut script, "endif");
        // A window is never less than winminheight, so that winheight comes first.
        for (name, _) in MADE_WITH.iter().rev() {
            add(&mut script, &format!("let &g:{name} = s:{name}"));
        }
        add(&mut script, "let &g:scrolloff = s:scrolloff");
        add(
            &mut script,
            "let s:more = fnamemodify(v:this_session, ':r') . 'x.vim'",
        );
        add(&mut script, "if filereadable(s:more)");
        add(&mut script, "  execute 'source ' . fnameescape(s:more)");
        add(&mut script, "endif");
        add(&mut script, "doautoall SessionLoadPost");
        add(&mut script, "unlet! g:SessionLoad");
        Ok(script)
    }

    /// Measured: numbers and texts, for names with a capital at the start and a small letter.
    fn global_script(&self, script: &mut Vec<u8>) {
        for (name, value) in self.scope_of(b'g', 0).items.borrow().iter() {
            let named = name.first().is_some_and(u8::is_ascii_uppercase)
                && name.iter().any(u8::is_ascii_lowercase)
                && name.iter().all(|&b| b.is_ascii_alphanumeric() || b == b'_');
            if let Some(code) = as_code(value).filter(|_| named) {
                line(script, &[b"let g:", name, b" = ", &code]);
            }
        }
    }

    fn page_script(
        &mut self,
        nest: &Nest,
        shapes: &[Shape],
        wants: &Wants,
        base: &Base,
        script: &mut Vec<u8>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let find = |id: usize| shapes.iter().find(|shape| shape.id == id);
        let saved = |id: usize| {
            find(id).is_some_and(|shape| match self.is_help(shape.file) {
                true => wants.has("help"),
                false => {
                    let named = self
                        .name_of(shape.file)
                        .is_some_and(|name| !name.is_empty());
                    named || wants.has("blank")
                }
            })
        };
        let Some(kept) = kept(nest, &saved) else {
            return Ok(());
        };
        let (mut all, mut ids) = (Vec::new(), Vec::new());
        windows_of(nest, &mut all);
        windows_of(&kept, &mut ids);
        splits(&kept, 0, script);
        let windows: Vec<Shape> = ids.iter().filter_map(|&id| find(id)).cloned().collect();
        for (at, shape) in windows.iter().enumerate() {
            if self.is_help(shape.file) {
                let name = self.called(shape.file);
                let name = name.rsplit(|b| *b == b'/').next().unwrap_or(name);
                // It can come in a window of its own, and goes where it was from there.
                add(script, &format!("{}wincmd w", at + 1));
                add(script, "let s:window = win_getid()");
                add(script, "let s:count = winnr('$')");
                let is_plain = |b: &u8| b.is_ascii_alphanumeric() || b"._-".contains(b);
                line(
                    script,
                    &[
                        b"silent help ",
                        if name.iter().all(is_plain) { name } else { b"" },
                    ],
                );
                add(script, "let s:help = bufnr('%')");
                add(script, "if winnr('$') > s:count");
                add(script, "  hide");
                add(script, "endif");
                add(script, "call win_gotoid(s:window)");
                add(script, "execute 'buffer ' . s:help");
            }
        }
        if windows.len() > 1 {
            if wants.has("winsize") && ids.len() == all.len() {
                let (rows, columns) = self.screen_size();
                add(script, "for s:pass in [1, 2]");
                for (at, shape) in windows.iter().enumerate() {
                    let (at, height, width) = (at + 1, shape.height, shape.width);
                    let half = (rows / 2, columns / 2);
                    let high = format!("(&lines * {height} + {}) / {rows}", half.0);
                    add(script, &format!("  execute '{at}resize ' . ({high})"));
                    let wide = format!("(&columns * {width} + {}) / {columns}", half.1);
                    add(
                        script,
                        &format!("  execute 'vertical {at}resize ' . ({wide})"),
                    );
                }
                add(script, "endfor");
            } else {
                add(script, "wincmd =");
            }
        }
        for (at, shape) in windows.iter().enumerate() {
            if windows.len() > 1 {
                add(script, &format!("{}wincmd w", at + 1));
            }
            self.in_window_do(shape, out, |editor, _| {
                match editor.argument_list() {
                    0 => add(script, "argglobal"),
                    list => editor.argument_script(list, base, script),
                }
                editor.file_script(shape, base, wants.has("terminal"), script);
                editor.window_script(shape, wants, true, script);
                Ok(())
            })?;
        }
        let folder = |own: &super::folders::Folder| {
            let own = own.own()?;
            let own = std::os::unix::ffi::OsStrExt::as_bytes(own.as_os_str());
            Some(whole_name(own))
        };
        if wants.has("curdir") {
            let of_page = windows.first().and_then(|shape| folder(&shape.page_folder));
            if let Some(folder) = of_page {
                line(script, &[b"tcd ", &folder]);
            }
            for (at, shape) in windows.iter().enumerate() {
                if let Some(folder) = folder(&shape.folder) {
                    add(script, &format!("{}wincmd w", at + 1));
                    line(script, &[b"lcd ", &folder]);
                }
            }
        }
        let place = |is: fn(&Shape) -> bool| windows.iter().position(is);
        for at in [
            place(|shape| shape.last),
            place(|shape| shape.current || shape.waits),
        ] {
            if let Some(at) = at.filter(|_| windows.len() > 1) {
                add(script, &format!("{}wincmd w", at + 1));
            }
        }
        Ok(())
    }

    /// How the windows share the pages.
    fn nests_now(&mut self, out: &mut dyn Write) -> Result<Vec<Nest>> {
        self.nests.clear();
        if self.ask && self.typist.is_some() && self.aside.is_none() {
            self.window_command(WindowCommand::Nest, out)?;
        }
        if self.nests.is_empty() {
            let id = self.window_id.max(super::builtin::FIRST_WINDOW);
            self.nests.push(Nest::Window(id));
        }
        Ok(self.nests.clone())
    }
    /// The rows and the columns of the screen.
    fn screen_size(&self) -> (usize, usize) {
        let number = |name: &[u8]| match self.read_option(b"", name) {
            Some(Value::Number(n)) => usize::try_from(n).unwrap_or(1).max(1),
            _ => 1,
        };
        (number(b"lines"), number(b"columns"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_name_or_a_value_holds_is_no_command() {
        let code = |text: &[u8]| as_code(&Value::Text(text.to_vec())).unwrap();
        assert_eq!(code(b"it's | !x"), b"'it''s | !x'");
        assert_eq!(code(b"a\n!x\"\\"), b"\"a\\n!x\\\"\\\\\"");
        let mut script = Vec::new();
        line(&mut script, &[b"edit ", &Base::Whole.name(b"/x\n!x")]);
        line(&mut script, &[b"edit ", &Base::Whole.name(b"/x | !x")]);
        assert_eq!(script, b"edit /x\\ \\|\\ \\!x\n");
    }
}
