//! The functions of the script language that have to do with the text, the files, the windows,
//! and the user: Vim's reference manual, builtin.txt. Those that only look at what they are
//! given are in texts.rs.
use super::{
    buffer::{RegisterShape, Text as Line},
    columns::Columns,
    expression::{is_name, own_script},
    files::expanded,
    functions::{FEW, MANY, UNKNOWN},
    locks::Changes,
    maps::{shown as shown_keys, WindowCommand},
    more,
    pattern::Found,
    script::{PATCH, THROWN, VERSION},
    texts::{self, number_at, text_at, Order, EITHER},
    value::{counted, fits, Held, List, Special, Value},
    Editor, Input, Result,
};
use bu_bytes::ByteSlice;
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs, io,
    io::{Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, FileTypeExt, MetadataExt},
    },
    path::Path,
    process::Stdio,
    rc::Rc,
};
use Value::{Float, Number, Text};

pub(crate) const NO_FOLDER: &str = "E739: Cannot create directory:";
const BAD_ARGUMENT: &str = "E475: Invalid argument:";
const NO_READING: &str = "E484: Can't open file";
const NO_WRITING: &str = "E482: Can't create file";
const INVALID: &str = "E474: Invalid argument";
const NO_ORDER: &str = "E702: Sort compare function failed";

/// A function: its name, how many arguments it takes at least and at most, and what it changes.
type Known = (&'static str, usize, usize, Changes);
const FUNCTIONS: &[Known] = &{
    use Changes::*;
    [
        ("abs", 1, 1, Nothing),
        ("acos", 1, 1, Nothing),
        ("add", 2, 2, Script),
        ("and", 2, 2, Nothing),
        ("append", 2, 2, Text),
        ("argc", 0, 1, Nothing),
        ("argidx", 0, 0, Nothing),
        ("argv", 0, 2, Nothing),
        ("asin", 1, 1, Nothing),
        ("atan", 1, 1, Nothing),
        ("atan2", 2, 2, Nothing),
        ("bufexists", 1, 1, Nothing),
        ("buflisted", 1, 1, Nothing),
        ("bufloaded", 1, 1, Nothing),
        ("bufname", 0, 1, Nothing),
        ("bufnr", 0, 2, Parts),
        ("bufwinid", 1, 1, Nothing),
        ("bufwinnr", 1, 1, Nothing),
        ("byteidx", 2, 3, Nothing),
        ("byteidxcomp", 2, 3, Nothing),
        ("call", 2, 3, Parts),
        ("ceil", 1, 1, Nothing),
        ("char2nr", 1, 2, Nothing),
        ("charidx", 2, 4, Nothing),
        ("clearmatches", 0, 1, Script),
        ("col", 1, 2, Nothing),
        ("confirm", 1, 4, Keyboard),
        ("copy", 1, 1, Nothing),
        ("cos", 1, 1, Nothing),
        ("cosh", 1, 1, Nothing),
        ("count", 2, 4, Nothing),
        ("cursor", 1, 3, Cursor),
        ("deepcopy", 1, 2, Nothing),
        ("delete", 1, 2, Files),
        ("deletebufline", 2, 3, Text),
        ("did_filetype", 0, 0, Nothing),
        ("empty", 1, 1, Nothing),
        ("environ", 0, 0, Nothing),
        ("escape", 2, 2, Nothing),
        ("eval", 1, 1, Parts),
        ("executable", 1, 1, Nothing),
        ("execute", 1, 2, Parts),
        ("exepath", 1, 1, Nothing),
        ("exists", 1, 1, Nothing),
        ("exp", 1, 1, Nothing),
        ("expand", 1, 3, Nothing),
        ("extend", 2, 3, Script),
        ("extendnew", 2, 3, Nothing),
        ("feedkeys", 1, 2, Keyboard),
        ("filereadable", 1, 1, Nothing),
        ("filewritable", 1, 1, Nothing),
        ("filter", 2, 2, Parts),
        ("finddir", 1, 3, Nothing),
        ("findfile", 1, 3, Nothing),
        ("flatten", 1, 2, Script),
        ("flattennew", 1, 2, Nothing),
        ("float2nr", 1, 1, Nothing),
        ("floor", 1, 1, Nothing),
        ("fmod", 2, 2, Nothing),
        ("fnameescape", 1, 1, Nothing),
        ("fnamemodify", 2, 2, Nothing),
        ("foldclosed", 1, 1, Nothing),
        ("foldclosedend", 1, 1, Nothing),
        ("foldlevel", 1, 1, Nothing),
        ("foldtext", 0, 0, Nothing),
        ("foldtextresult", 1, 1, Nothing),
        ("foreach", 2, 2, Parts),
        ("funcref", 1, 3, Nothing),
        ("function", 1, 3, Nothing),
        ("get", 2, 3, Nothing),
        ("getbufinfo", 0, 1, Nothing),
        ("getbufline", 2, 3, Nothing),
        ("getbufvar", 2, 3, Nothing),
        ("getchar", 0, 2, Keyboard),
        ("getcharstr", 0, 2, Keyboard),
        ("getcmdline", 0, 0, Nothing),
        ("getcmdpos", 0, 0, Nothing),
        ("getcmdtype", 0, 0, Nothing),
        ("getcurpos", 0, 1, Nothing),
        ("getcwd", 0, 2, Nothing),
        ("getenv", 1, 1, Nothing),
        ("getfperm", 1, 1, Nothing),
        ("getfsize", 1, 1, Nothing),
        ("getftime", 1, 1, Nothing),
        ("getftype", 1, 1, Nothing),
        ("getline", 1, 2, Nothing),
        ("getmatches", 0, 1, Nothing),
        ("getpid", 0, 0, Nothing),
        ("getpos", 1, 1, Nothing),
        ("getreg", 0, 3, Nothing),
        ("getregtype", 0, 1, Nothing),
        ("gettabvar", 2, 3, Nothing),
        ("getwinvar", 2, 3, Nothing),
        ("glob", 1, 4, Nothing),
        ("globpath", 2, 5, Nothing),
        ("has", 1, 2, Nothing),
        ("has_key", 2, 2, Nothing),
        ("hasmapto", 1, 3, Nothing),
        ("hlexists", 1, 1, Nothing),
        ("hostname", 0, 0, Nothing),
        ("indent", 1, 1, Nothing),
        ("index", 2, 4, Nothing),
        ("indexof", 2, 3, Parts),
        ("input", 1, 3, Keyboard),
        ("inputrestore", 0, 0, Nothing),
        ("inputsave", 0, 0, Nothing),
        ("insert", 2, 3, Script),
        ("invert", 1, 1, Nothing),
        ("isabsolutepath", 1, 1, Nothing),
        ("isdirectory", 1, 1, Nothing),
        ("isinf", 1, 1, Nothing),
        ("isnan", 1, 1, Nothing),
        ("items", 1, 1, Nothing),
        ("join", 1, 2, Nothing),
        ("json_decode", 1, 1, Nothing),
        ("json_encode", 1, 1, Nothing),
        ("keys", 1, 1, Nothing),
        ("len", 1, 1, Nothing),
        ("line", 1, 2, Nothing),
        ("line2byte", 1, 1, Nothing),
        ("list2str", 1, 2, Nothing),
        ("localtime", 0, 0, Nothing),
        ("log", 1, 1, Nothing),
        ("log10", 1, 1, Nothing),
        ("map", 2, 2, Parts),
        ("maparg", 1, 4, Nothing),
        ("mapcheck", 1, 3, Nothing),
        ("mapnew", 2, 2, Parts),
        ("match", 2, 4, Nothing),
        ("matchadd", 2, 5, Script),
        ("matchdelete", 1, 2, Script),
        ("matchend", 2, 4, Nothing),
        ("matchlist", 2, 4, Nothing),
        ("matchstr", 2, 4, Nothing),
        ("matchstrpos", 2, 4, Nothing),
        ("max", 1, 1, Nothing),
        ("min", 1, 1, Nothing),
        ("mkdir", 1, 3, Files),
        ("mode", 0, 1, Nothing),
        ("nextnonblank", 1, 1, Nothing),
        ("nr2char", 1, 2, Nothing),
        ("or", 2, 2, Nothing),
        ("pathshorten", 1, 2, Nothing),
        ("pow", 2, 2, Nothing),
        ("prevnonblank", 1, 1, Nothing),
        ("printf", 1, 19, Nothing),
        ("pumvisible", 0, 0, Nothing),
        ("range", 1, 3, Nothing),
        ("readdir", 1, 3, Nothing),
        ("readfile", 1, 3, Nothing),
        ("reduce", 2, 3, Parts),
        ("reg_executing", 0, 0, Nothing),
        ("reg_recording", 0, 0, Nothing),
        ("reltime", 0, 2, Nothing),
        ("reltimefloat", 1, 1, Nothing),
        ("reltimestr", 1, 1, Nothing),
        ("remove", 2, 3, Script),
        ("rename", 2, 2, Files),
        ("repeat", 2, 2, Nothing),
        ("resolve", 1, 1, Nothing),
        ("reverse", 1, 1, Script),
        ("round", 1, 1, Nothing),
        ("search", 1, 5, Cursor),
        ("searchpair", 3, 7, Cursor),
        ("searchpairpos", 3, 7, Cursor),
        ("searchpos", 1, 5, Cursor),
        ("setbufvar", 3, 3, Parts),
        ("setenv", 2, 2, Script),
        ("setline", 2, 2, Text),
        ("setpos", 2, 2, Cursor),
        ("setreg", 2, 3, Script),
        ("settabvar", 3, 3, Parts),
        ("setwinvar", 3, 3, Parts),
        ("shellescape", 1, 2, Nothing),
        ("shiftwidth", 0, 1, Nothing),
        ("simplify", 1, 1, Nothing),
        ("sin", 1, 1, Nothing),
        ("sinh", 1, 1, Nothing),
        ("slice", 2, 3, Nothing),
        ("sort", 1, 3, Parts),
        ("split", 1, 3, Nothing),
        ("sqrt", 1, 1, Nothing),
        ("str2float", 1, 2, Nothing),
        ("str2list", 1, 2, Nothing),
        ("str2nr", 1, 3, Nothing),
        ("strcharlen", 1, 1, Nothing),
        ("strcharpart", 2, 4, Nothing),
        ("strchars", 1, 2, Nothing),
        ("strdisplaywidth", 1, 2, Nothing),
        ("strftime", 1, 2, Nothing),
        ("strgetchar", 2, 2, Nothing),
        ("stridx", 2, 3, Nothing),
        ("string", 1, 1, Nothing),
        ("strlen", 1, 1, Nothing),
        ("strpart", 2, 4, Nothing),
        ("strridx", 2, 3, Nothing),
        ("strwidth", 1, 1, Nothing),
        ("submatch", 1, 2, Nothing),
        ("substitute", 4, 4, Parts),
        ("system", 1, 2, Programs),
        ("systemlist", 1, 2, Programs),
        ("tabpagebuflist", 0, 1, Nothing),
        ("tabpagenr", 0, 1, Nothing),
        ("tabpagewinnr", 1, 2, Nothing),
        ("tan", 1, 1, Nothing),
        ("tanh", 1, 1, Nothing),
        ("tolower", 1, 1, Nothing),
        ("toupper", 1, 1, Nothing),
        ("tr", 3, 3, Nothing),
        ("trim", 1, 3, Nothing),
        ("trunc", 1, 1, Nothing),
        ("type", 1, 1, Nothing),
        ("uniq", 1, 3, Parts),
        ("values", 1, 1, Nothing),
        ("virtcol", 1, 3, Nothing),
        ("visualmode", 0, 1, Nothing),
        ("wildmenumode", 0, 0, Nothing),
        ("win_getid", 0, 2, Nothing),
        ("win_gotoid", 1, 1, Parts),
        ("win_id2win", 1, 1, Nothing),
        ("winbufnr", 1, 1, Nothing),
        ("wincol", 0, 0, Nothing),
        ("winheight", 1, 1, Nothing),
        ("winline", 0, 0, Nothing),
        ("winnr", 0, 1, Nothing),
        ("winrestcmd", 0, 0, Nothing),
        ("winrestview", 1, 1, Cursor),
        ("winsaveview", 0, 0, Nothing),
        ("winwidth", 1, 1, Nothing),
        ("writefile", 2, 3, Files),
        ("xor", 2, 2, Nothing),
    ]
};

fn known(name: &[u8]) -> Option<&'static Known> {
    let at = FUNCTIONS.binary_search_by(|(known, ..)| known.as_bytes().cmp(name));
    at.ok().map(|at| &FUNCTIONS[at])
}
/// Whether the editor has a function of its own with a name.
pub(crate) fn is_known(name: &[u8]) -> bool {
    known(name).is_some()
}

/// Whether the editor has a feature: Vim's reference manual, feature-list. Only what is here
/// counts.
fn has(feature: &[u8]) -> bool {
    let feature = feature.to_ascii_lowercase();
    if let Some(patch) = feature.strip_prefix(b"patch") {
        let parts = |text: &[u8]| -> Vec<i64> {
            let parts = text.split(|b| matches!(b, b'.' | b'-'));
            parts.map(super::value::number_of).collect()
        };
        return match parts(patch.strip_prefix(b"-").unwrap_or(patch))[..] {
            [major, minor, patch] => (major * 100 + minor, patch) <= (VERSION, PATCH),
            _ => false,
        };
    }
    const KNOWN: &str = "autocmd autochdir cindent cmdline_compl cmdline_hist cmdline_info \
        comments digraphs eval ex_extra extra_search file_in_path float folding insert_expand jumplist \
        lambda linebreak listcmds localmap modify_fname multi_byte multi_byte_encoding num64 \
        path_extra persistent_undo reltime smartindent statusline syntax system termguicolors \
        textobjects title unix user_commands vertsplit virtualedit visual visualextra vreplace \
        wildignore wildmenu windows writebackup";
    if feature == b"linux" {
        return cfg!(target_os = "linux");
    }
    if matches!(&feature[..], b"mac" | b"macunix" | b"osx" | b"osxdarwin") {
        return cfg!(target_os = "macos");
    }
    let mut known = KNOWN.split_ascii_whitespace();
    known.any(|name| name.as_bytes() == feature)
}

/// A list of texts.
fn texts_of(items: impl IntoIterator<Item = Vec<u8>>) -> Value {
    items.into_iter().map(Text).collect::<Vec<_>>().into()
}
fn number(n: usize) -> Value {
    n.into()
}
fn numbers(items: &[usize]) -> Value {
    items.iter().map(|&n| number(n)).collect::<Vec<_>>().into()
}
fn path_of(name: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(name))
}
/// The lines that a value makes in the buffer.
fn lines_laid(value: &Value) -> Result<Vec<Vec<u8>>> {
    match value {
        Value::List(list) => list.items.borrow().iter().map(Value::laid).collect(),
        value => Ok(vec![value.laid()?]),
    }
}
/// The lines of something that is a text or a list of texts.
fn lines_in(value: &Value) -> Result<Vec<Vec<u8>>> {
    match value {
        Value::List(list) => list.items.borrow().iter().map(Value::text).collect(),
        value => Ok(vec![value.text()?]),
    }
}
/// The value that a line has for a script. Vim's reference manual, NL-used-for-Nul: a zero byte
/// in it is a newline there.
fn of_line(line: &[u8]) -> Vec<u8> {
    let byte = |&b: &u8| if b == 0 { b'\n' } else { b };
    line.iter().map(byte).collect()
}
/// A text of a script goes into one line, wherever that is, in the buffer or in a register.
/// Vim shows its newlines as those of a file's byte 0.
pub(crate) fn one_line(text: Vec<u8>) -> Line {
    let text = match text.contains(&b'\n') {
        true => text
            .iter()
            .map(|&b| if b == b'\n' { 0 } else { b })
            .collect(),
        false => text,
    };
    Line::from(text)
}

impl Editor {
    /// Call a function that Vim has. What it prints goes to `out`.
    pub(crate) fn builtin(
        &mut self,
        name: &[u8],
        given: Vec<Value>,
        out: &mut dyn Write,
    ) -> Result<Value> {
        let Some(&(_, least, most, changes)) = known(name) else {
            return Err(self.blame(name, UNKNOWN));
        };
        if given.len() < least {
            return Err(self.blame(name, FEW));
        }
        if given.len() > most {
            return Err(self.blame(name, MANY));
        }
        self.may(changes)?;
        let by_pattern = name == b"split" && texts::splits_by_pattern(&given)?;
        if !by_pattern {
            if let Some(value) = texts::call(name, &given) {
                return value.map_err(|error| self.blame_call(name, &given, error));
            }
        }
        for run in [
            Self::on_values,
            Self::on_patterns,
            Self::on_text,
            Self::on_files,
            Self::on_windows,
            Self::on_user,
        ] {
            if let Some(value) = run(self, name, &given, out)? {
                return Ok(value);
            }
        }
        Err(self.blame(name, UNKNOWN))
    }
    /// Say what an error of a function is about, where Vim does.
    fn blame_call(&mut self, name: &[u8], given: &[Value], error: &'static str) -> &'static str {
        if let super::value::FIXED | super::value::CONSTANT = error {
            return self.blame(&[name, b"() argument"].concat(), error);
        }
        if name == b"count" && error == super::expression::OUTSIDE {
            let start = number_at(given, 3, 0).unwrap_or(0).to_string();
            return self.blame(start.as_bytes(), error);
        }
        let which = match error {
            super::expression::OUTSIDE if name == b"insert" => given.get(2),
            super::expression::OUTSIDE | super::expression::NO_KEY => given.get(1),
            texts::LIST | texts::DICT | EITHER => None,
            _ => return error,
        };
        let about = which.and_then(|value| value.text().ok());
        match (about, error) {
            (Some(about), super::expression::NO_KEY) => {
                self.blame(&[b"\"", &about[..], b"\""].concat(), error)
            }
            (Some(about), _) => self.blame(&about, error),
            (None, _) => error,
        }
    }

    /// Those that run expressions or other functions.
    fn on_values(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        Ok(Some(match name {
            b"call" => {
                let Value::List(list) = &given[1] else {
                    return Err(texts::LIST);
                };
                let args = list.items.borrow().clone();
                match (&given[0], given.get(2)) {
                    (value, None) => self.call_value(value, args, out)?,
                    (value, Some(Value::Dict(own))) => {
                        let Value::Function(callee) = self.callee(&[value.clone()], false, out)?
                        else {
                            return Ok(None);
                        };
                        self.call(&callee, args, Some(own.clone()), out)?
                    }
                    _ => return Err("E1206: Dictionary required for argument 3"),
                }
            }
            b"function" | b"funcref" => self.callee(given, name == b"funcref", out)?,
            b"eval" => {
                let text = given[0].text()?;
                let value = self.whole_value(&text, out);
                value.map_err(|error| match error {
                    super::script::BAD_EXPRESSION => super::script::BAD_INNER,
                    error => error,
                })?
            }
            b"execute" => Text(self.said_by(given, out)?),
            b"map" | b"mapnew" | b"filter" | b"foreach" => self.each_item(name, given, out)?,
            b"indexof" => {
                let Value::List(list) = &given[0] else {
                    return Err(texts::LIST);
                };
                let mut start = 0;
                if let Some(Value::Dict(how)) = given.get(2) {
                    if let Some(from) = how.items.borrow().get(&b"startidx"[..]) {
                        start = from.number()?;
                    }
                }
                let mut at = counted(start, list.items.borrow().len()).max(0) as usize;
                loop {
                    let item = list.items.borrow().get(at).cloned();
                    let Some(item) = item else {
                        break Value::Number(-1);
                    };
                    self.checkpoint()?;
                    let found = self.on_item(&given[1], number(at), item, false, out)?;
                    if found.is_true()? {
                        break number(at);
                    }
                    at += 1;
                }
            }
            b"reduce" => {
                let Value::List(list) = &given[0] else {
                    return Err(texts::LIST);
                };
                // Measured: while the function runs, nothing of the list can change.
                let _held = Held::new(&**list, true);
                let mut items = list.items.borrow().clone().into_iter();
                let mut value = match given.get(2) {
                    Some(value) => value.clone(),
                    None => items
                        .next()
                        .ok_or("E998: Reduce of an empty List with no initial value")?,
                };
                for item in items {
                    self.checkpoint()?;
                    value = self.call_value(&given[1], vec![value, item], out)?;
                }
                value
            }
            b"sort" | b"uniq" => {
                let Value::List(list) = &given[0] else {
                    return Err(match name {
                        b"sort" => "E686: Argument of sort() must be a List",
                        _ => "E686: Argument of uniq() must be a List",
                    });
                };
                self.order(name == b"sort", list, given, out)?;
                given[0].clone()
            }
            _ => return Ok(None),
        }))
    }
    /// What some commands say: Vim's reference manual, execute().
    fn said_by(&mut self, given: &[Value], out: &mut dyn Write) -> Result<Vec<u8>> {
        let how = if given.len() > 1 {
            given[1].text()?
        } else {
            b"silent".to_vec()
        };
        let list = matches!(given[0], Value::List(_));
        let text = lines_in(&given[0])?.join(&b'\n');
        self.say_pending(out)?;
        let mut said = Vec::new();
        let mut nobody = io::empty();
        let note = self.take_note();
        let muted = self.muted;
        if how == b"silent!" {
            self.muted = Some(self.trying);
        }
        let captures = std::mem::replace(&mut self.capturing, true);
        let redirect = self.redirect.take();
        let input = &mut Input::typed(&mut nobody);
        let result = match list {
            // Measured: a list is a script, whose next lines run after one that is wrong.
            true => self.run_items(&text, input, &mut said),
            false => self.execute_text(&text, input, &mut said),
        };
        let _ = self.say_pending(&mut said);
        let mut told = self.take_note().into_bytes();
        if !told.is_empty() {
            told.push(b'\n');
            said.extend(told);
        }
        (self.muted, self.note, self.capturing) = (muted, note, captures);
        self.redirect = redirect;
        if how != b"silent!" || result == Err(THROWN) {
            result?;
        }
        if said.is_empty() {
            return Ok(said);
        }
        // Each message starts a line there.
        said.insert(0, b'\n');
        said.pop();
        if how.is_empty() {
            out.write_all(&said[1..]).map_err(|_| super::WRITE)?;
        }
        Ok(said)
    }
    /// Call a function with an item and its key, or work an expression with v:key and v:val out.
    fn on_item(
        &mut self,
        how: &Value,
        key: Value,
        value: Value,
        commands: bool,
        out: &mut dyn Write,
    ) -> Result<Value> {
        let text = match how {
            Value::Function(_) => return self.call_value(how, vec![key, value], out),
            Text(text) => text,
            how => &how.text()?,
        };
        let mut put = |name: &[u8], value| self.own_variables.insert(name.to_vec(), value);
        let before = (put(b"key", key), put(b"val", value));
        let result = match commands {
            true => {
                let (mut nobody, text) = (io::empty(), text.to_vec());
                let input = &mut Input::typed(&mut nobody);
                self.execute_text(&text, input, out).map(|()| Number(0))
            }
            false => self.whole_value(text, out),
        };
        for (name, value) in [(&b"key"[..], before.0), (b"val", before.1)] {
            match value {
                Some(value) => self.own_variables.insert(name.to_vec(), value),
                None => self.own_variables.remove(name),
            };
        }
        result
    }
    /// map(), mapnew(), filter(), and foreach().
    fn each_item(&mut self, name: &[u8], given: &[Value], out: &mut dyn Write) -> Result<Value> {
        let whole = match name {
            b"mapnew" => given[0].copy(false)?,
            _ => given[0].clone(),
        };
        let keeps = name == b"filter";
        // Measured: also what mapnew() makes a copy of has to stay.
        let _held = match &given[0] {
            Value::List(list) if name == b"mapnew" => Some(Held::new(&**list, false)),
            Value::Dict(dict) if name == b"mapnew" => Some(Held::new(&**dict, false)),
            _ => None,
        };
        let how = match &given[1] {
            how @ Value::Function(_) => how.clone(),
            text => Text(text.text()?),
        };
        let mut run = |editor: &mut Self, key: Value, value: Value| -> Result<Value> {
            // Vim's reference manual, foreach(): a text is a command there.
            editor.on_item(&how, key, value, name == b"foreach", out)
        };
        match &whole {
            Value::List(list) => {
                let allowed = match name {
                    // It changes nothing.
                    b"foreach" => Ok(()),
                    b"filter" => list.open(),
                    _ => list.changes(),
                };
                if let Err(error) = allowed {
                    return Err(self.blame(&[name, b"() argument"].concat(), error));
                }
                // Measured: no item can come or go while the function runs. :unlockvar in it
                // changes that, so that the item is looked for again each time.
                let _held = Held::new(&**list, false);
                let mut at = 0;
                let mut key = 0;
                loop {
                    let item = list.items.borrow().get(at).cloned();
                    let Some(item) = item else { break };
                    self.checkpoint()?;
                    let made = run(self, number(key), item)?;
                    key += 1;
                    match name {
                        b"foreach" => at += 1,
                        _ if !keeps => {
                            let old = list
                                .items
                                .borrow_mut()
                                .get_mut(at)
                                .map(|item| std::mem::replace(item, made));
                            drop(old);
                            at += 1;
                        }
                        _ if made.is_true()? => at += 1,
                        _ if at < list.items.borrow().len() => {
                            list.moved(at, 1, 0);
                            let gone = list.items.borrow_mut().remove(at);
                            drop(gone);
                        }
                        _ => {}
                    }
                }
            }
            Value::Dict(dict) => {
                let allowed = match name {
                    b"foreach" => Ok(()),
                    b"filter" => dict.open(),
                    _ => dict.changes(),
                };
                if let Err(error) = allowed {
                    return Err(self.blame(&[name, b"() argument"].concat(), error));
                }
                let _held = Held::new(&**dict, false);
                let items = dict.items.borrow().clone();
                for (key, item) in items {
                    self.checkpoint()?;
                    let made = run(self, Text(key.clone()), item)?;
                    let old = match name {
                        b"foreach" => None,
                        _ if !keeps => dict.items.borrow_mut().insert(key, made),
                        _ if made.is_true()? => None,
                        _ => dict.items.borrow_mut().remove(&key),
                    };
                    drop(old);
                }
            }
            Text(text) if !keeps && name != b"foreach" || matches!(&whole, Text(_)) => {
                let mut all = Vec::new();
                let parts: Vec<_> = text
                    .unit_indices()
                    .map(|(at, unit)| text[at..at + unit.width()].to_vec())
                    .collect();
                for (key, part) in parts.into_iter().enumerate() {
                    self.checkpoint()?;
                    let made = run(self, number(key), Text(part.clone()))?;
                    if name == b"foreach" {
                        continue;
                    }
                    match keeps {
                        true if made.is_true()? => all.extend(part),
                        true => {}
                        false => match made {
                            Text(made) => all.extend(made),
                            _ => return Err("E928: String required"),
                        },
                    }
                }
                if name != b"foreach" {
                    return Ok(Text(all));
                }
            }
            _ => return Err("E1250: Argument must be a List, String, Dictionary or Blob"),
        }
        Ok(whole)
    }
    /// sort() and uniq(). Each item keeps its place among equal ones.
    fn order(
        &mut self,
        sorts: bool,
        list: &Rc<List>,
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<()> {
        if let Err(error) = list.open() {
            let name: &[u8] = if sorts {
                b"sort() argument"
            } else {
                b"uniq() argument"
            };
            return Err(self.blame(name, error));
        }
        let how = match given.get(1) {
            None => Some(Order::Text { any_case: false }),
            Some(Value::Function(_)) => None,
            Some(how) => Order::named(&how.text()?),
        };
        let own = match given.get(2) {
            Some(Value::Dict(own)) => Some(own.clone()),
            _ => None,
        };
        let callee = match (&how, given.get(1)) {
            (None, Some(value)) => match self.callee(&[value.clone()], false, out)? {
                Value::Function(callee) => Some(callee),
                _ => None,
            },
            _ => None,
        };
        let mut compare = |editor: &mut Self, a: &Value, b: &Value| -> Result<i64> {
            editor.checkpoint()?;
            match (&how, &callee) {
                (Some(order), _) => order.of(a, b).map(|order| order as i64),
                (_, Some(callee)) => {
                    let given = vec![a.clone(), b.clone()];
                    editor.call(callee, given, own.clone(), out)?.number()
                }
                _ => Err(NO_ORDER),
            }
        };
        let mut items = list.items.borrow().clone();
        if !sorts {
            let mut kept: Vec<Value> = Vec::new();
            for item in items {
                match kept.last() {
                    Some(last) if compare(self, last, &item)? == 0 => {}
                    _ => kept.push(item),
                }
            }
            let old = std::mem::replace(&mut *list.items.borrow_mut(), kept);
            drop(old);
            return Ok(());
        }
        // Merge longer and longer runs, because a function that somebody wrote can say anything.
        let mut width = 1;
        while width < items.len() {
            let mut merged = Vec::with_capacity(items.len());
            for pair in items.chunks(2 * width) {
                let (mut a, mut b) = pair.split_at(width.min(pair.len()));
                while let (Some((x, more)), Some((y, others))) = (a.split_first(), b.split_first())
                {
                    if compare(self, x, y)? <= 0 {
                        merged.push(x.clone());
                        a = more;
                    } else {
                        merged.push(y.clone());
                        b = others;
                    }
                }
                merged.extend_from_slice(a);
                merged.extend_from_slice(b);
            }
            items = merged;
            width *= 2;
        }
        let old = std::mem::replace(&mut *list.items.borrow_mut(), items);
        drop(old);
        Ok(())
    }

    /// Those with a pattern and a text.
    fn on_patterns(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        let any_case = self.flag("ignorecase");
        Ok(Some(match name {
            b"substitute" => {
                let (text, pattern) = (given[0].text()?, given[1].text()?);
                let all = given[3].text()?.contains(&b'g');
                Text(self.replaced(&text, &pattern, &given[2], all, out)?)
            }
            b"split" => {
                let text = given[0].text()?;
                let pattern = match text_at(given, 1)? {
                    pattern if pattern.is_empty() => b"\\s\\+".to_vec(),
                    pattern => pattern,
                };
                let keeps = number_at(given, 2, 0)? != 0;
                let pattern = self.script_pattern(&pattern, any_case)?;
                let (mut items, mut start, mut from) = (Vec::new(), 0, 0);
                while from <= text.len() {
                    let Some(found) = pattern.find_text(&text, from)? else {
                        break;
                    };
                    let (first, last) = (found.from().col, found.to().col);
                    if first == last && (first == start || first >= text.len()) {
                        // One of no width parts the characters.
                        let Some(unit) = text[from..].units().next() else {
                            break;
                        };
                        from += unit.width();
                        if first >= text.len() {
                            break;
                        }
                        continue;
                    }
                    if keeps || first > start || !items.is_empty() && last > first {
                        items.push(Text(text[start..first].to_vec()));
                    }
                    (start, from) = (last, last.max(from));
                }
                if keeps || start < text.len() {
                    items.push(Text(text[start..].to_vec()));
                }
                items.into()
            }
            b"match" | b"matchend" | b"matchlist" | b"matchstr" | b"matchstrpos" => {
                let pattern = given[1].text()?;
                let pattern = self.script_pattern(&pattern, any_case)?;
                let start = number_at(given, 2, 0)?;
                let mut count = number_at(given, 3, 1)?.max(1);
                let (mut at, mut text, mut found) = (-1, Vec::new(), None);
                if let Value::List(list) = &given[0] {
                    let items = list.items.borrow();
                    let start = counted(start, items.len()).max(0) as usize;
                    for (i, item) in items.iter().enumerate().skip(start) {
                        self.checkpoint()?;
                        let item = match item {
                            Text(text) => text.clone(),
                            item => item.echoed()?,
                        };
                        if let Some(there) = pattern.find_text(&item, 0)? {
                            count -= 1;
                            if count == 0 {
                                (at, text, found) = (i as i64, item, Some(there));
                                break;
                            }
                        }
                    }
                } else {
                    text = given[0].text()?;
                    let mut from = start.max(0) as usize;
                    // Without a count the text starts there, for ^ too.
                    let cut = if given.len() < 4 {
                        from.min(text.len())
                    } else {
                        0
                    };
                    let past = from > text.len();
                    if cut > 0 {
                        text.drain(..cut);
                        from = 0;
                    }
                    while !past && from <= text.len() {
                        self.checkpoint()?;
                        let Some(there) = pattern.find_text(&text, from)? else {
                            break;
                        };
                        count -= 1;
                        if count == 0 {
                            found = Some(there);
                            break;
                        }
                        let began = there.from().col;
                        from = began + text[began..].units().next().map_or(1, |unit| unit.width());
                    }
                    at = cut as i64;
                }
                let of_list = matches!(given[0], Value::List(_));
                let part = |found: &Found, group: usize| {
                    let span = found.groups[group];
                    span.map_or(Vec::new(), |(from, to)| text[from.col..to.col].to_vec())
                };
                match (name, &found) {
                    (b"match" | b"matchend", None) => Number(-1),
                    (b"match" | b"matchend", Some(_)) if of_list => Number(at),
                    (b"match", Some(found)) => Number(at + found.from().col as i64),
                    (b"matchend", Some(found)) => Number(at + found.to().col as i64),
                    (b"matchstr", _) => Text(found.map_or(Vec::new(), |found| part(&found, 0))),
                    (b"matchlist", None) => Vec::new().into(),
                    (b"matchlist", Some(found)) => {
                        texts_of((0..10).map(|group| part(found, group)))
                    }
                    (_, found) => {
                        let add = if of_list { 0 } else { at };
                        let (text, from, to) = match found {
                            Some(found) => (
                                part(found, 0),
                                add + found.from().col as i64,
                                add + found.to().col as i64,
                            ),
                            None => (Vec::new(), -1, -1),
                        };
                        let mut items = vec![Text(text), Number(from), Number(to)];
                        if of_list {
                            items.insert(1, Number(at));
                        }
                        items.into()
                    }
                }
            }
            b"submatch" => {
                let group = usize::try_from(given[0].number()?).unwrap_or(10);
                let text = self.groups.get(group).cloned().unwrap_or_default();
                match number_at(given, 1, 0)? {
                    0 => Text(text),
                    _ => texts_of(text.split(|&b| b == b'\n').map(<[u8]>::to_vec)),
                }
            }
            b"clearmatches" => {
                self.matches.clear();
                Number(0)
            }
            b"getmatches" => {
                let one = |own: &super::colors::Match| {
                    let mut items = BTreeMap::new();
                    items.insert(b"group".to_vec(), Text(own.group.clone()));
                    items.insert(b"id".to_vec(), Number(own.id));
                    items.insert(b"pattern".to_vec(), Text(own.pattern.clone()));
                    items.insert(b"priority".to_vec(), Number(own.priority));
                    Value::from(items)
                };
                self.matches.iter().map(one).collect::<Vec<_>>().into()
            }
            b"matchdelete" => {
                let (id, before) = (given[0].number()?, self.matches.len());
                self.matches.retain(|own| own.id != id);
                if self.matches.len() == before {
                    return Err(self.blame(id.to_string().as_bytes(), super::colors::NO_ID));
                }
                Number(0)
            }
            b"matchadd" => {
                let priority = number_at(given, 2, 10)?;
                let id = Some(number_at(given, 3, -1)?).filter(|&id| id != -1);
                Number(self.add_match(&given[0].text()?, &given[1].text()?, priority, id)?)
            }
            _ => return Ok(None),
        }))
    }
    /// substitute(), whose replacement can be an expression after \=, or a function.
    pub(crate) fn replaced(
        &mut self,
        text: &[u8],
        pattern: &[u8],
        with: &Value,
        all: bool,
        out: &mut dyn Write,
    ) -> Result<Vec<u8>> {
        let any_case = self.flag("ignorecase");
        let pattern = self.script_pattern(pattern, any_case)?;
        let plain = match with {
            Value::Function(_) => None,
            value => Some(value.text()?).filter(|text| !text.starts_with(b"\\=")),
        };
        if let Some(plain) = plain {
            return super::replace::Made::for_text(&plain).replace_in(&pattern, text, all);
        }
        let (mut made, mut copied, mut from) = (Vec::new(), 0, 0);
        while let Some(found) = pattern.find_text(text, from)? {
            self.checkpoint()?;
            let (first, last) = (found.from().col, found.to().col);
            made.extend_from_slice(&text[copied..first]);
            let part = |span: &Option<_>| match span {
                Some((from, to)) => {
                    let (from, to): (super::pattern::Place, super::pattern::Place) = (*from, *to);
                    text[from.col..to.col].to_vec()
                }
                None => Vec::new(),
            };
            let groups = found.groups.iter().map(part).collect();
            made.extend(self.made_by(with, groups, out)?);
            copied = last;
            from = last;
            if first == last {
                let Some(unit) = text[last..].units().next() else {
                    break;
                };
                from += unit.width();
                made.extend_from_slice(&text[last..from]);
                copied = from;
            }
            if !all || from >= text.len() && !text.is_empty() {
                break;
            }
        }
        made.extend_from_slice(&text[copied..]);
        Ok(made)
    }
    /// What an expression after \= or a function makes of a match.
    pub(crate) fn made_by(
        &mut self,
        with: &Value,
        groups: Vec<Vec<u8>>,
        out: &mut dyn Write,
    ) -> Result<Vec<u8>> {
        let before = std::mem::replace(&mut self.groups, groups);
        let value = match with {
            Value::Function(_) => {
                let groups = texts_of(self.groups.clone());
                self.call_value(with, vec![groups], out)
            }
            text => {
                let text = text.text()?;
                let expression = text.strip_prefix(b"\\=").unwrap_or(&text);
                self.whole_value(expression, out)
            }
        };
        self.groups = before;
        match with {
            Value::Function(_) => value?.text(),
            _ => value?.lines_laid(),
        }
    }

    /// The place that line(), col(), and getpos() name, or None if there is no such place.
    fn place_named(&self, value: &Value) -> Result<Option<(usize, usize)>> {
        let rows = self.buffer.len().max(1);
        let here = (self.buffer.dot.max(1), self.cursor);
        if let Value::List(list) = value {
            let items = list.items.borrow();
            let row = items.first().map_or(Ok(0), Value::number)?;
            let row = usize::try_from(row)
                .ok()
                .filter(|row| (1..=rows).contains(row));
            let Some(row) = row else {
                return Ok(None);
            };
            let length = self.buffer.line(row).unwrap_or_default().len();
            let col = match items.get(1) {
                Some(Text(text)) if text == b"$" => length as i64 + 1,
                Some(col) => col.number()?,
                None => 0,
            };
            let col = usize::try_from(col.saturating_sub(1))
                .ok()
                .filter(|&col| col <= length);
            return Ok(col.map(|col| (row, col)));
        }
        let text = value.text()?;
        Ok(match &text[..] {
            b"." => Some(here),
            b"v" => Some(self.selected_from.unwrap_or(here)),
            b"$" => {
                let line = self.buffer.line(here.0).unwrap_or_default();
                Some((rows, line.len()))
            }
            b"w0" => self.layout().map(|layout| (layout.top, 0)),
            b"w$" => self.layout().map(|layout| (layout.bottom, 0)),
            [b'\'', mark] => self.buffer.marked(*mark).ok(),
            text => {
                let row = usize::try_from(super::value::number_of(text)).ok();
                row.filter(|row| (1..=rows).contains(row))
                    .map(|row| (row, 0))
            }
        })
    }
    /// The number of a line that an argument names, or 0.
    fn row_named(&self, value: &Value) -> Result<usize> {
        match value {
            Text(_) => Ok(self.place_named(value)?.map_or(0, |(row, _)| row)),
            value => Ok(usize::try_from(value.number()?).unwrap_or(0)),
        }
    }
    /// The same in a file that need not be the current one, where only $ stands for a line.
    fn row_there(&self, value: &Value) -> Result<usize> {
        let row = match value {
            Text(text) if text == b"$" => return Ok(self.buffer.rows()),
            value => value.number()?,
        };
        Ok(usize::try_from(row).unwrap_or(0))
    }
    /// Go to a place, and keep a command from another one.
    pub(crate) fn stand_at(&mut self, row: usize, col: usize) {
        self.buffer.focus(row);
        let line = self.buffer.line(self.buffer.dot).unwrap_or_default();
        let last = match matches!(self.mode, "i" | "R") {
            true => line.len(),
            false => line.len() - line.units().next_back().map_or(0, |unit| unit.width()),
        };
        (self.cursor, self.typed) = (col.min(last), true);
        self.went = None;
    }
    /// Change the text, and leave the cursor in its line.
    fn change(&mut self, at: usize, remove: usize, lines: Vec<Vec<u8>>) -> Result<()> {
        self.modifiable()?;
        let lines = lines.into_iter().map(one_line).collect();
        let (dot, col) = (self.buffer.dot.max(1), self.cursor);
        let id = self.buffer.line_id(dot);
        self.buffer.replace_each(at, remove, lines);
        let there = id.and_then(|id| self.buffer.position(id));
        self.stand_at(there.unwrap_or(dot), col);
        Ok(())
    }
    fn is_blank(&self, row: usize) -> bool {
        let line = self.buffer.line(row).unwrap_or_default();
        line.trim_ascii().is_empty()
    }
    /// Those with the lines of the text and places in it.
    fn on_text(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        let columns = Columns {
            tabstop: self.num("tabstop"),
            list: false,
        };
        Ok(Some(match name {
            b"getline" => {
                let row = self.row_named(&given[0])?;
                let line = |row| of_line(self.buffer.line(row).unwrap_or_default());
                if matches!((&given[0], given.get(1)), (Number(..0), Some(_))) {
                    // Measured: 0 is the first line, and one below that has none.
                    return Ok(Some(Vec::new().into()));
                }
                match given.get(1) {
                    None => Text(line(row)),
                    Some(last) => {
                        let last = self.row_named(last)?.min(self.buffer.len().max(1));
                        texts_of((row.max(1)..=last).map(line))
                    }
                }
            }
            b"getbufline" => {
                let Some(file) = self.buffer_named(&given[0])? else {
                    return Ok(Some(Vec::new().into()));
                };
                let lines = |editor: &mut Self| -> Result<Vec<Value>> {
                    let first = editor.row_there(&given[1])?;
                    let last = given
                        .get(2)
                        .map_or(Ok(first), |last| editor.row_there(last))?;
                    let rows = first.max(1)..=last.min(editor.buffer.len());
                    Ok(rows
                        .map(|row| Text(of_line(editor.buffer.line(row).unwrap_or_default())))
                        .collect())
                };
                match file == self.number {
                    true => lines(self)?.into(),
                    false => self.within(file, lines).unwrap_or(Ok(Vec::new()))?.into(),
                }
            }
            b"setline" => {
                let row = self.row_named(&given[0])?;
                let lines = lines_laid(&given[1])?;
                // Measured: an empty text has an empty line for both of these.
                self.buffer.lend();
                let last = self.buffer.rows();
                if row == 0 || row > last + 1 || lines.is_empty() {
                    return Ok(Some(number(usize::from(!lines.is_empty()))));
                }
                let remove = lines.len().min(last + 1 - row);
                self.change(row - 1, remove, lines)?;
                Number(0)
            }
            b"append" => {
                let row = self.row_named(&given[0])?;
                let lines = lines_laid(&given[1])?;
                self.buffer.lend();
                if row > self.buffer.rows() {
                    return Ok(Some(Number(1)));
                }
                if !lines.is_empty() {
                    self.change(row, 0, lines)?;
                }
                Number(0)
            }
            b"deletebufline" => {
                let Some(file) = self.buffer_named(&given[0])? else {
                    return Ok(Some(Number(1)));
                };
                let delete = |editor: &mut Self| -> Result<Value> {
                    let first = editor.row_there(&given[1])?;
                    let last = given
                        .get(2)
                        .map_or(Ok(first), |last| editor.row_there(last))?;
                    let last = last.min(editor.buffer.len());
                    if first == 0 || first > last {
                        return Ok(Number(1));
                    }
                    editor.change(first - 1, last + 1 - first, Vec::new())?;
                    Ok(Number(0))
                };
                match file == self.number {
                    true => delete(self)?,
                    false => self.within(file, delete).unwrap_or(Ok(Number(1)))?,
                }
            }
            b"line" => {
                if given.len() > 1 {
                    let id = given[1].number()?;
                    let there = self
                        .windows_now(out)?
                        .into_iter()
                        .find(|window| window.id as i64 == id);
                    let Some(window) = there else {
                        return Ok(Some(Number(0)));
                    };
                    let row = match &given[0].text()?[..] {
                        b"." => window.place.0,
                        b"w0" => window.top,
                        b"w$" => window.bottom,
                        b"$" => window.lines,
                        _ => 0,
                    };
                    return Ok(Some(number(row)));
                }
                if let b"w0" | b"w$" = &given[0].text().unwrap_or_default()[..] {
                    self.windows_now(out)?;
                }
                number(self.place_named(&given[0])?.map_or(0, |(row, _)| row))
            }
            b"col" => match self.place_named(&given[0])? {
                Some((row, col)) if matches!(&given[0], Text(text) if text.starts_with(b"'")) => {
                    let line = self.buffer.line(row).unwrap_or_default();
                    number(col.min(line.len()) + 1)
                }
                place => number(place.map_or(0, |(_, col)| col + 1)),
            },
            b"virtcol" => match self.place_named(&given[0])? {
                Some((row, col)) => {
                    let line = self.buffer.line(row).unwrap_or_default();
                    number(columns.column(line, col.min(line.len())) + 1)
                }
                None => Number(0),
            },
            b"getpos" | b"getcurpos" => {
                let place = match given.first().filter(|_| name == b"getpos") {
                    Some(what) => self.place_named(what)?,
                    None => Some((self.buffer.dot.max(1), self.cursor)),
                };
                let (row, col) = place.map_or((0, 0), |(row, col)| (row, col + 1));
                let mut all = vec![0, row, col, 0];
                if name == b"getcurpos" {
                    let line = self.buffer.line(row).unwrap_or_default();
                    all.push(columns.column(line, (col.max(1) - 1).min(line.len())) + 1);
                }
                numbers(&all)
            }
            b"setpos" | b"cursor" => {
                let list = match (name, given) {
                    (b"cursor", [Value::List(list)]) | (b"setpos", [_, Value::List(list)]) => {
                        list.items.borrow().clone()
                    }
                    (b"cursor", [_, _, ..]) => given.to_vec(),
                    _ => return Err(texts::LIST),
                };
                let at = usize::from(name == b"setpos");
                if at == 0 {
                    let whole = |value: &Value| matches!(value, Number(_) | Text(_));
                    if list.len() < 2 || !list[..2].iter().all(whole) {
                        return Err(INVALID);
                    }
                }
                let row = match list.get(at) {
                    // Only where it is an argument of its own.
                    Some(Text(text)) if text == b"$" && given.len() > 1 && at == 0 => {
                        self.buffer.rows() as i64
                    }
                    row => row.map_or(Ok(0), Value::number)?,
                };
                let col = list.get(at + 1).map_or(Ok(0), Value::number)?;
                if row < 0 || col < 0 {
                    if at == 0 {
                        let about = row.min(col).to_string();
                        return Err(self.blame(about.as_bytes(), "E475: Invalid argument:"));
                    }
                    return Ok(Some(Number(-1)));
                }
                let (row, col) = (row as usize, col as usize);
                let what = if at == 1 {
                    given[0].text()?
                } else {
                    b".".to_vec()
                };
                match &what[..] {
                    b"." => {
                        let row = if row == 0 {
                            self.buffer.dot.max(1)
                        } else {
                            row
                        };
                        let col = if col == 0 && at == 0 {
                            self.cursor
                        } else {
                            col.max(1) - 1
                        };
                        self.stand_at(row, col);
                        Number(0)
                    }
                    [b'\'', mark] => {
                        self.may(Changes::Marks)?;
                        let done = self.buffer.mark(*mark, row, col.max(1) - 1);
                        Number(if done.is_ok() { 0 } else { -1 })
                    }
                    _ => return Err(INVALID),
                }
            }
            b"indent" => {
                let row = self.row_named(&given[0])?;
                match self.buffer.line(row) {
                    None if row > 1 || row == 0 => Number(-1),
                    line => {
                        let line = line.unwrap_or_default();
                        let blank = |b: &&u8| matches!(b, b' ' | b'\t');
                        number(columns.width(&line[..line.iter().take_while(blank).count()]))
                    }
                }
            }
            b"foldclosed" | b"foldclosedend" | b"foldlevel" | b"foldtext" | b"foldtextresult" => {
                let row = match given.first() {
                    Some(row) => Some(self.row_named(row)?),
                    None => None,
                };
                self.fold_function(name, row)?
            }
            b"shiftwidth" => number(self.shift_width()),
            b"nextnonblank" => {
                let row = self.row_named(&given[0])?.max(1);
                let mut rows = row..=self.buffer.len();
                number(rows.find(|&row| !self.is_blank(row)).unwrap_or(0))
            }
            b"prevnonblank" => {
                let row = self.row_named(&given[0])?;
                let row = if row > self.buffer.len() { 0 } else { row };
                number(
                    (1..=row)
                        .rev()
                        .find(|&row| !self.is_blank(row))
                        .unwrap_or(0),
                )
            }
            b"line2byte" => {
                let row = self.row_named(&given[0])?;
                if row == 0 || row > self.buffer.len() + 1 {
                    return Ok(Some(Number(-1)));
                }
                let length =
                    |row| self.buffer.line(row).unwrap_or_default().len() + self.buffer.end();
                number((1..row).map(length).sum::<usize>() + 1)
            }
            b"strwidth" => number(columns.width(&given[0].text()?)),
            b"strdisplaywidth" => {
                let start = number_at(given, 1, 0)?.max(0) as usize;
                let end = columns.width_from(&given[0].text()?, start);
                number(end.saturating_sub(start))
            }
            b"getreg" | b"getregtype" => {
                let register = match given.first() {
                    Some(name) => name.text()?.first().copied().unwrap_or(b'"'),
                    None => b'"',
                };
                if name == b"getreg" {
                    let text = self.register_text(register);
                    return Ok(Some(match number_at(given, 2, 0)? {
                        0 => Text(of_line(&text)),
                        _ if text.is_empty() => Vec::new().into(),
                        _ => {
                            let text = text.strip_suffix(b"\n").unwrap_or(&text);
                            texts_of(text.split(|&b| b == b'\n').map(of_line))
                        }
                    }));
                }
                let register = if register == b'@' { b'"' } else { register };
                Text(match self.buffer.register(register) {
                    None => Vec::new(),
                    Some((_, RegisterShape::Lines)) => b"V".to_vec(),
                    Some((_, RegisterShape::Chars)) => b"v".to_vec(),
                    Some((_, RegisterShape::Block(width))) => format!("\x16{width}").into_bytes(),
                })
            }
            b"setreg" => {
                let mut register = given[0].text()?.first().copied().unwrap_or(b'"');
                let how = text_at(given, 2)?;
                let shape = how.iter().rev().find(|b| b"vclVb\x16".contains(b));
                let whole = matches!(given[1], Value::List(_));
                let mut lines = lines_in(&given[1])?;
                let more = how.iter().any(|b| matches!(b, b'a' | b'A'));
                if !whole {
                    let mut text = lines.pop().unwrap_or_default();
                    if more || register.is_ascii_uppercase() {
                        register.make_ascii_lowercase();
                        // One text goes right after the other.
                        text.splice(..0, self.register_text(register));
                    }
                    let ends = text.ends_with(b"\n") && !matches!(shape, Some(b'v' | b'c'));
                    let text = if ends { &text[..text.len() - 1] } else { &text };
                    lines = text.split(|&b| b == b'\n').map(<[u8]>::to_vec).collect();
                    if ends && shape.is_none() {
                        return self
                            .put_register(register, lines, RegisterShape::Lines, false)
                            .map(Some);
                    }
                }
                let shape = match shape {
                    Some(b'l' | b'V') => RegisterShape::Lines,
                    Some(b'b' | 0x16) => {
                        let widths = lines.iter().map(|line| columns.width(line));
                        RegisterShape::Block(widths.max().unwrap_or(0))
                    }
                    Some(_) => RegisterShape::Chars,
                    None if whole => RegisterShape::Lines,
                    None => RegisterShape::Chars,
                };
                self.put_register(register, lines, shape, more && whole)?
            }
            b"search" | b"searchpos" => {
                let pattern = given[0].text()?;
                let flags = text_at(given, 1)?;
                let stop = number_at(given, 2, 0)?.max(0) as usize;
                let pattern = self.script_search(&pattern)?;
                let found = self.search_text(&pattern, &flags, stop, given.get(4), out)?;
                match (name, found) {
                    (b"search", found) => number(found.map_or(0, |(row, ..)| row)),
                    (_, found) => {
                        let (row, col, group) =
                            found.map_or((0, 0, 0), |(row, col, group)| (row, col + 1, group));
                        match flags.contains(&b'p') {
                            true => numbers(&[row, col, group]),
                            false => numbers(&[row, col]),
                        }
                    }
                }
            }
            b"searchpair" | b"searchpairpos" => {
                let found = self.search_pair(given, out)?;
                match name {
                    b"searchpair" => number(found.map_or(0, |(row, _)| row)),
                    _ => numbers(&found.map_or([0, 0], |(row, col)| [row, col + 1])),
                }
            }
            _ => return Ok(None),
        }))
    }
    fn put_register(
        &mut self,
        name: u8,
        lines: Vec<Vec<u8>>,
        shape: RegisterShape,
        more: bool,
    ) -> Result<Value> {
        if name == b'/' {
            self.last_pattern = lines.concat();
            self.pattern_given = Some(self.last_pattern.clone());
            return Ok(Number(0));
        }
        let name = match name {
            b'@' => b'"',
            name if more => name.to_ascii_uppercase(),
            name => name,
        };
        if !name.is_ascii_alphanumeric() && !b"\"-*+_".contains(&name) {
            return Ok(Number(1));
        }
        let lines = lines.into_iter().map(one_line).collect();
        self.buffer.set_register(name, lines, shape);
        Ok(Number(0))
    }
    /// The text of a register, for an expression.
    pub(crate) fn register_text(&self, name: u8) -> Vec<u8> {
        match name {
            b'/' => return self.last_pattern.clone(),
            b':' => return self.last_command.clone(),
            b'%' => return self.name.clone(),
            b'#' => return self.alternate_name().to_vec(),
            b'.' => return self.last_insertion.clone(),
            _ => {}
        }
        let name = if name == b'@' { b'"' } else { name };
        let Some((lines, shape)) = self.buffer.register(name) else {
            return Vec::new();
        };
        let mut text = lines.join(&b'\n');
        if shape == RegisterShape::Lines {
            text.push(b'\n');
        }
        text
    }
    pub(crate) fn fill_register(&mut self, name: u8, text: &[u8]) -> Result<()> {
        if name == b'/' {
            self.last_pattern = text.to_vec();
            self.pattern_given = Some(self.last_pattern.clone());
            return Ok(());
        }
        if !name.is_ascii_alphanumeric() && !b"\"@-_".contains(&name) {
            return Err(self.blame(&[name], "Invalid register"));
        }
        let (text, shape) = match text.strip_suffix(b"\n") {
            Some(text) => (text, RegisterShape::Lines),
            None => (text, RegisterShape::Chars),
        };
        let lines = text.split(|&b| b == b'\n').map(<[u8]>::to_vec).collect();
        self.put_register(name, lines, shape, false).map(drop)
    }

    /// The pattern of search(), for which the options count.
    fn script_search(&mut self, pattern: &[u8]) -> Result<Rc<super::Pattern>> {
        match pattern.is_empty() {
            true => {
                let last = self.last_pattern.clone();
                self.pattern(&last, None)
            }
            false => Ok(Rc::new(self.compile_with(pattern, None, true)?)),
        }
    }
    /// search(): where the next match is, or the one before, and the group that matched. The
    /// cursor goes there without the flag n.
    fn search_text(
        &mut self,
        pattern: &super::Pattern,
        flags: &[u8],
        stop: usize,
        skip: Option<&Value>,
        out: &mut dyn Write,
    ) -> Result<Option<(usize, usize, usize)>> {
        let has = |flag| flags.contains(&flag);
        let back = has(b'b');
        let start = (self.buffer.dot.max(1), self.cursor);
        let end = self.buffer.len().max(1);
        let around = has(b'w') || !has(b'W') && self.flag("wrapscan");
        let mut rows: Vec<(usize, usize)> = Vec::new();
        match back {
            false => {
                rows.push((start.0, end));
                rows.extend(around.then_some((1, start.0)));
            }
            true => {
                rows.push((start.0, 1));
                rows.extend(around.then_some((end, start.0)));
            }
        }
        // Those on the other side of the cursor come only after the end of the text.
        let fits = |place: (usize, usize), turn: usize| match (back, turn) {
            (false, 0) => place > start || has(b'c') && place == start,
            (true, 0) => place < start || has(b'c') && place == start,
            (false, _) => place <= start,
            (true, _) => place >= start,
        };
        let home = self.number;
        for (turn, (first, last)) in rows.into_iter().enumerate() {
            let mut row = first;
            loop {
                self.checkpoint()?;
                if stop > 0 && (!back && row > stop || back && row < stop) {
                    return Ok(None);
                }
                let mut hits = Vec::new();
                // Measured: none starts inside another, counted from the start of the line.
                let mut from = 0;
                while let Some(found) = pattern.find_from(&self.buffer, row, from)? {
                    self.checkpoint()?;
                    let place = if has(b'e') { found.to() } else { found.from() };
                    let mut place = (place.row, place.col);
                    if has(b'e') && place.1 > 0 {
                        let line = self.buffer.line(place.0).unwrap_or_default();
                        let before = line[..place.1.min(line.len())].units().next_back();
                        place.1 -= before.map_or(0, |unit| unit.width());
                    } else if has(b'e') && place.0 > found.from().row {
                        // The match ends with the end of the line before.
                        let line = self.buffer.line(place.0 - 1).unwrap_or_default();
                        let last = line.units().next_back().map_or(0, |unit| unit.width());
                        place = (place.0 - 1, line.len() - last);
                    }
                    let group = (1..10)
                        .find(|&n| found.groups[n].is_some())
                        .map_or(1, |n| n + 1);
                    if fits(place, turn) {
                        let hit = (place.0, place.1, group);
                        if back {
                            hits.push(hit);
                        } else if !self.is_skipped(skip, hit, out)? {
                            hits.push(hit);
                            break;
                        }
                    } else if back && turn == 0 && !has(b'e') && place.0 == row {
                        // Those behind it are even farther.
                        break;
                    }
                    if self.number != home || row > self.buffer.rows() {
                        // The expression took the line away, or went to another file.
                        return Ok(None);
                    }
                    let line = self.buffer.line(row).unwrap_or_default();
                    let (first, end) = (found.from(), found.to());
                    if first.row != row || end.row != row {
                        break;
                    }
                    let rest = line.get(end.col..).unwrap_or_default();
                    match rest.units().next() {
                        Some(_) if end.col > first.col => from = end.col,
                        Some(unit) => from = end.col + unit.width(),
                        None => break,
                    }
                }
                for hit in hits.into_iter().rev() {
                    if back && self.is_skipped(skip, hit, out)? {
                        if self.number != home || hit.0 > self.buffer.rows() {
                            return Ok(None);
                        }
                        continue;
                    }
                    if self.number != home || hit.0 > self.buffer.rows() {
                        return Ok(None);
                    }
                    if has(b's') && !has(b'n') {
                        let _ = self.buffer.mark(b'\'', start.0, start.1);
                    }
                    if !has(b'n') {
                        self.stand_at(hit.0, hit.1);
                    }
                    return Ok(Some(hit));
                }
                if row == last {
                    break;
                }
                row = if back { row - 1 } else { row + 1 };
                if row > self.buffer.rows() {
                    return Ok(None);
                }
            }
        }
        Ok(None)
    }
    /// Whether an expression at a match says that it does not count.
    fn is_skipped(
        &mut self,
        skip: Option<&Value>,
        hit: (usize, usize, usize),
        out: &mut dyn Write,
    ) -> Result<bool> {
        let Some(skip) = skip else {
            return Ok(false);
        };
        if let Text(text) = skip {
            if text.is_empty() {
                return Ok(false);
            }
        }
        let before = (self.buffer.dot, self.cursor);
        self.stand_at(hit.0, hit.1);
        let value = match skip {
            Value::Function(_) => self.call_value(skip, Vec::new(), out),
            text => {
                let text = text.text()?;
                self.whole_value(&text, out)
            }
        };
        self.stand_at(before.0, before.1);
        value?.is_true()
    }
    /// searchpair(): the other end of a pair, with those between them left out.
    fn search_pair(
        &mut self,
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<(usize, usize)>> {
        let (start, middle, end) = (given[0].text()?, given[1].text()?, given[2].text()?);
        let flags = text_at(given, 3)?;
        let stop = number_at(given, 5, 0)?.max(0) as usize;
        let has = |flag| flags.contains(&flag);
        let back = has(b'b');
        let mut parts = vec![
            [b"\\m\\(", &start[..], b"\\m\\)"].concat(),
            [b"\\m\\(", &end[..], b"\\m\\)"].concat(),
        ];
        if !middle.is_empty() {
            parts.push([b"\\m\\(", &middle[..], b"\\m\\)"].concat());
        }
        let any = self.script_search(&parts.join(&b"\\|"[..]))?;
        let opens = self.script_search(&start)?;
        let closes = self.script_search(&end)?;
        let home = (self.buffer.dot.max(1), self.cursor);
        let is = |editor: &Self, pattern: &super::Pattern, at: (usize, usize)| -> Result<bool> {
            let found = pattern.find_from(&editor.buffer, at.0, at.1)?;
            Ok(found.is_some_and(|found| (found.from().row, found.from().col) == at))
        };
        let mut way = if back { b"bW".to_vec() } else { b"W".to_vec() };
        way.extend(has(b'c').then_some(b'c'));
        let (mut depth, mut result) = (1, None);
        while let Some((row, col, _)) = self.search_text(&any, &way, stop, given.get(4), out)? {
            way.retain(|&b| b != b'c');
            let place = (row, col);
            let (first, last) = (is(self, &opens, place)?, is(self, &closes, place)?);
            let (deeper, ends) = if back { (last, first) } else { (first, last) };
            // Vim's reference manual, searchpair(): the end of a pair can start like its start.
            if ends && !(deeper && !back) {
                depth -= 1;
            } else if deeper {
                depth += 1;
            } else if depth != 1 {
                continue;
            } else {
                depth = 0;
            }
            if depth == 0 {
                result = Some(place);
                if !has(b'r') {
                    break;
                }
                depth = 1;
            }
        }
        let (row, col) = result.filter(|_| !has(b'n')).unwrap_or(home);
        self.stand_at(row, col);
        if has(b's') && result.is_some() && !has(b'n') {
            let _ = self.buffer.mark(b'\'', home.0, home.1);
        }
        Ok(result)
    }

    /// Those with files, folders, programs, and the time.
    fn on_files(
        &mut self,
        name: &[u8],
        given: &[Value],
        _: &mut dyn Write,
    ) -> Result<Option<Value>> {
        let first = given
            .first()
            .and_then(|value| value.text().ok())
            .unwrap_or_default();
        let file = path_of(&first);
        Ok(Some(match name {
            b"filereadable" => {
                // A pipe would wait for somebody to write to it.
                (file.is_file() && fs::File::open(file).is_ok()).into()
            }
            b"filewritable" => {
                let entry = bu_sys::Entry {
                    parent: None,
                    name: file,
                };
                let writes = entry.is_writable();
                match (writes, file.is_dir()) {
                    (false, _) => Number(0),
                    (true, dir) => Number(1 + i64::from(dir)),
                }
            }
            b"isdirectory" => file.is_dir().into(),
            b"executable" => self.program(&first).is_some().into(),
            b"exepath" => Text(self.program(&first).unwrap_or_default()),
            b"getfsize" => match fs::metadata(file) {
                Err(_) => Number(-1),
                Ok(meta) if meta.is_dir() => Number(0),
                Ok(meta) => Number(meta.len() as i64),
            },
            b"getftime" => Number(fs::metadata(file).map_or(-1, |meta| meta.mtime())),
            b"getfperm" => match fs::metadata(file) {
                Err(_) => Text(Vec::new()),
                Ok(meta) => {
                    let bits = (0..9).rev().zip("rwxrwxrwx".bytes());
                    let bit = |(at, letter): (u32, u8)| match meta.mode() >> at & 1 {
                        1 => letter,
                        _ => b'-',
                    };
                    Text(bits.map(bit).collect())
                }
            },
            b"getftype" => {
                let kind = fs::symlink_metadata(file).map(|meta| meta.file_type());
                Text(
                    match kind {
                        Err(_) => "",
                        Ok(kind) if kind.is_file() => "file",
                        Ok(kind) if kind.is_dir() => "dir",
                        Ok(kind) if kind.is_symlink() => "link",
                        Ok(kind) if kind.is_block_device() => "bdev",
                        Ok(kind) if kind.is_char_device() => "cdev",
                        Ok(kind) if kind.is_socket() => "socket",
                        Ok(kind) if kind.is_fifo() => "fifo",
                        Ok(_) => "other",
                    }
                    .into(),
                )
            }
            b"readdir" => {
                let entries = fs::read_dir(file).map_err(|_| self.blame(&first, NO_READING))?;
                let names = entries
                    .flatten()
                    .map(|entry| entry.file_name().as_bytes().to_vec());
                let mut names: Vec<_> = names.collect();
                names.sort_unstable();
                texts_of(names)
            }
            b"readfile" => {
                let mut open = fs::File::open(file).map_err(|_| self.blame(&first, NO_READING))?;
                let mut data = Vec::new();
                // One such as /dev/zero has no end.
                loop {
                    self.checkpoint()?;
                    let part = io::Read::take(&mut open, 1 << 20).read_to_end(&mut data);
                    if part.map_err(|_| self.blame(&first, NO_READING))? == 0 {
                        break;
                    }
                    fits(data.len())?;
                }
                let binary = text_at(given, 1)?.contains(&b'b');
                let mut lines: Vec<_> = data.split(|&b| b == b'\n').map(<[u8]>::to_vec).collect();
                if !binary && lines.last().is_some_and(Vec::is_empty) {
                    lines.pop();
                }
                for line in &mut lines {
                    if !binary {
                        line.pop_if(|b| *b == b'\r');
                    }
                    for b in line.iter_mut().filter(|b| **b == 0) {
                        *b = b'\n';
                    }
                }
                let most = number_at(given, 2, lines.len() as i64)?;
                match most {
                    0.. => lines.truncate(most as usize),
                    _ => drop(
                        lines.drain(..lines.len().saturating_sub(most.unsigned_abs() as usize)),
                    ),
                }
                texts_of(lines)
            }
            b"writefile" => {
                self.unrestricted()?;
                let Value::List(list) = &given[0] else {
                    return Err(texts::LIST);
                };
                let lines: Result<Vec<_>> = list.items.borrow().iter().map(Value::text).collect();
                // Vim's reference manual, writefile(): a line end in an item stands for a zero
                // byte.
                let mut lines = lines?;
                for b in lines.iter_mut().flatten() {
                    if *b == b'\n' {
                        *b = 0;
                    }
                }
                let mut data = lines.join(&b'\n');
                let (name, how) = (given[1].text()?, text_at(given, 2)?);
                if !how.contains(&b'b') && !list.items.borrow().is_empty() {
                    data.push(b'\n');
                }
                let mut options = fs::OpenOptions::new();
                let options = match how.contains(&b'a') {
                    true => options.append(true),
                    false => options.write(true).truncate(true),
                };
                let done = options.create(true).open(path_of(&name));
                let done = done.and_then(|mut file| file.write_all(&data));
                done.map_err(|_| self.blame(&name, NO_WRITING))?;
                Number(0)
            }
            b"delete" => {
                self.unrestricted()?;
                let done = match &text_at(given, 1)?[..] {
                    b"" => fs::remove_file(file),
                    b"d" => fs::remove_dir(file),
                    b"rf" => match fs::symlink_metadata(file) {
                        Ok(meta) if meta.is_dir() => fs::remove_dir_all(file),
                        _ => fs::remove_file(file),
                    },
                    _ => return Err("E474: Invalid argument"),
                };
                Number(if done.is_ok() { 0 } else { -1 })
            }
            b"rename" => {
                self.unrestricted()?;
                let to = given[1].text()?;
                Number(if fs::rename(file, path_of(&to)).is_ok() {
                    0
                } else {
                    1
                })
            }
            b"mkdir" => {
                self.unrestricted()?;
                let how = text_at(given, 1)?;
                let mut builder = fs::DirBuilder::new();
                builder.recursive(how.contains(&b'p'));
                builder.mode(number_at(given, 2, 0o755)? as u32 & 0o7777);
                match builder.create(file) {
                    Ok(()) => Number(1),
                    Err(_) => return Err(self.blame(&first, NO_FOLDER)),
                }
            }
            b"resolve" => {
                let there = fs::canonicalize(file).ok();
                let link = fs::symlink_metadata(file).is_ok_and(|meta| meta.is_symlink());
                Text(match there.filter(|_| link) {
                    Some(path) => path.as_os_str().as_bytes().to_vec(),
                    None => first,
                })
            }
            b"fnamemodify" => {
                let changes = given[1].text()?;
                Text(self.changed(first, &mut &changes[..])?.0)
            }
            b"expand" => self.made_name(&first, given)?,
            b"glob" => {
                let pattern = self.pattern_of(&first)?;
                let rules = match number_at(given, 1, 0)? {
                    0 => self.file_rules(),
                    _ => Default::default(),
                };
                let files = pattern.files(&rules);
                match number_at(given, 2, 0)? {
                    0 => Text(files.join(&b'\n')),
                    _ => texts_of(files),
                }
            }
            b"globpath" => {
                let pattern = given[1].text()?;
                let rules = match number_at(given, 2, 0)? {
                    0 => self.file_rules(),
                    _ => Default::default(),
                };
                let mut files = Vec::new();
                for folder in first
                    .split(|&b| b == b',')
                    .filter(|folder| !folder.is_empty())
                {
                    let whole = [&expanded(folder)[..], b"/", &pattern].concat();
                    files.extend(self.pattern_of(&whole)?.files(&rules));
                }
                match number_at(given, 3, 0)? {
                    0 => Text(files.join(&b'\n')),
                    _ => texts_of(files),
                }
            }
            b"getcwd" => {
                let here = std::env::current_dir().unwrap_or_default();
                Text(here.as_os_str().as_bytes().to_vec())
            }
            b"environ" => {
                let all = std::env::vars_os();
                let all = all.map(|(name, value)| {
                    (name.as_bytes().to_vec(), Text(value.as_bytes().to_vec()))
                });
                all.collect::<BTreeMap<_, _>>().into()
            }
            b"getenv" => match std::env::var_os(OsStr::from_bytes(&first)) {
                Some(value) => Text(value.as_bytes().to_vec()),
                None => Value::Special(Special::Null),
            },
            b"setenv" => {
                if first.is_empty() || first.contains(&b'=') || first.contains(&0) {
                    return Err(self.blame(&first, BAD_ARGUMENT));
                }
                let value = match &given[1] {
                    Value::Special(Special::Null) => None,
                    value => Some(value.text()?).filter(|value| !value.contains(&0)),
                };
                let name = OsStr::from_bytes(&first);
                match value {
                    Some(value) => std::env::set_var(name, OsStr::from_bytes(&value)),
                    None => std::env::remove_var(name),
                }
                Number(0)
            }
            b"getpid" => Number(std::process::id().into()),
            b"hostname" => {
                let fields = bu_sys::system_fields().map_err(|_| BAD_ARGUMENT)?;
                Text(fields[1].as_bytes().to_vec())
            }
            b"localtime" => number(super::buffer::history::now() as usize),
            b"strftime" => {
                let time = given.get(1).map(Value::number).transpose()?;
                Text(super::messages::clock(&first, time))
            }
            b"reltime" => {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
                let now = now.unwrap_or_default().as_micros() as i64;
                let from = given.first().map_or(Ok(0), span)?;
                let to = given.get(1).map_or(Ok(now), span)?;
                let left = to.saturating_sub(from);
                vec![
                    Number(left.div_euclid(1_000_000)),
                    Number(left.rem_euclid(1_000_000)),
                ]
                .into()
            }
            b"reltimefloat" => Float(span(&given[0])? as f64 / 1e6),
            b"reltimestr" => {
                let time = span(&given[0])?;
                let text = format!(
                    "{}.{:06}",
                    time.div_euclid(1_000_000),
                    time.rem_euclid(1_000_000)
                );
                Text(format!("{text:>10}").into_bytes())
            }
            b"system" | b"systemlist" => {
                let input = match given.get(1) {
                    None => Vec::new(),
                    Some(Value::List(list)) => {
                        let lines: Result<Vec<_>> =
                            list.items.borrow().iter().map(Value::text).collect();
                        lines?
                            .iter()
                            .flat_map(|line| [line, &b"\n"[..]].concat())
                            .collect()
                    }
                    Some(text) => text.text()?,
                };
                let data = self.output_of(&first, &input)?;
                match name {
                    // Vim has no byte 0 in a text.
                    b"system" => Text(data.iter().map(|&b| if b == 0 { 1 } else { b }).collect()),
                    _ => {
                        let mut lines: Vec<_> =
                            data.split(|&b| b == b'\n').map(<[u8]>::to_vec).collect();
                        lines.pop_if(|last| last.is_empty());
                        texts_of(lines)
                    }
                }
            }
            _ => return Ok(None),
        }))
    }
    /// What a command of the shell prints.
    fn output_of(&mut self, command: &[u8], input: &[u8]) -> Result<Vec<u8>> {
        self.unrestricted()?;
        self.expect_changes();
        self.tell_pending();
        let (mut reader, writer) = io::pipe().map_err(|_| "Cannot open filter pipe")?;
        let errors = writer
            .try_clone()
            .map_err(|_| "Cannot duplicate filter pipe")?;
        let stdin = match input.is_empty() {
            true => Stdio::null(),
            false => Self::staged(input)?.into(),
        };
        let child = std::process::Command::new(OsStr::from_bytes(self.value("shell")))
            .arg("-c")
            .arg(OsStr::from_bytes(command))
            .stdin(stdin)
            .stdout(writer)
            .stderr(errors)
            .spawn();
        let mut child = child.map_err(|_| "Cannot execute shell")?;
        let mut data = Vec::new();
        let read = reader.read_to_end(&mut data);
        let status = child.wait().map_err(|_| "Cannot wait for filter")?;
        read.map_err(|_| "Cannot read filter output")?;
        let status = Number(status.code().unwrap_or(-1).into());
        self.own_variables.insert(b"shell_error".to_vec(), status);
        Ok(data)
    }
    /// Where a program is that runs by its name.
    fn program(&self, name: &[u8]) -> Option<Vec<u8>> {
        let runs = |path: &Path| {
            let meta = fs::metadata(path);
            meta.is_ok_and(|meta| meta.is_file() && meta.mode() & 0o111 != 0)
        };
        if name.is_empty() {
            return None;
        }
        if name.contains(&b'/') {
            let name = expanded(name);
            return runs(path_of(&name)).then(|| super::names::absolute(&name));
        }
        let folders = std::env::var_os("PATH")?;
        let mut all = std::env::split_paths(&folders).map(|folder| folder.join(path_of(name)));
        all.find(|path| runs(path))
            .map(|path| path.into_os_string().as_bytes().to_vec())
    }
    /// expand(): a name that stands for nothing now is an empty text, without a message.
    fn made_name(&mut self, text: &[u8], given: &[Value]) -> Result<Value> {
        let listed = number_at(given, 2, 0)? != 0;
        let give = |names: Vec<Vec<u8>>| match listed {
            true => texts_of(names),
            false => Text(names.join(&b'\n')),
        };
        if own_script(text) {
            return Ok(give(vec![self.function_name(text)]));
        }
        let (sign, mut rest) = match text {
            [sign @ (b'%' | b'#'), rest @ ..] => (*sign, rest),
            [b'<', rest @ ..] if Self::is_special(rest) => (b'<', rest),
            _ => {
                if !text.iter().any(|b| b"*?[".contains(b)) {
                    return Ok(give(vec![expanded(text)]));
                }
                let files = self.pattern_of(text)?.files(&self.file_rules());
                return Ok(give(if files.is_empty() {
                    vec![expanded(text)]
                } else {
                    files
                }));
            }
        };
        Ok(give(match self.changed_name(sign, &mut rest) {
            Ok((name, _)) if name.is_empty() => Vec::new(),
            Ok((name, _)) if sign == b'<' => vec![name],
            Ok((name, _)) => vec![[name, rest.to_vec()].concat()],
            Err(_) => Vec::new(),
        }))
    }

    /// The number of the file that an argument names: a number, a name, or a sign.
    fn buffer_named(&self, value: &Value) -> Result<Option<usize>> {
        let there = |number: usize| self.name_of(number).map(|_| number);
        if let Number(n) = value {
            return Ok(match n {
                0 => self.alternate(),
                n => usize::try_from(*n).ok().and_then(there),
            });
        }
        let text = value.text()?;
        Ok(match &text[..] {
            b"" | b"%" => Some(self.number),
            b"#" => self.alternate(),
            b"$" => Some(self.last_number),
            text if text.iter().all(u8::is_ascii_digit) => {
                there(super::value::number_of(text).max(0) as usize)
            }
            text => {
                let name = expanded(text);
                let exact = self.number_of(&name);
                exact.or_else(|| {
                    // Else the only one whose name has the text in it.
                    let all = (1..=self.last_number).filter(|&number| {
                        let known = self.name_of(number).unwrap_or_default();
                        known.windows(name.len().max(1)).any(|part| part == name)
                    });
                    let all: Vec<_> = all.collect();
                    let [one] = all[..] else {
                        return None;
                    };
                    Some(one)
                })
            }
        })
    }
    /// Ask the screen where the windows are.
    fn windows_now(&mut self, out: &mut dyn Write) -> Result<Vec<Shape>> {
        self.shapes.clear();
        let went = self.went;
        if self.ask && self.aside.is_none() && self.typist.is_some() {
            self.window_command(WindowCommand::Describe, out)?;
        }
        self.went = went;
        if self.shapes.is_empty() {
            let rows = self.buffer.len().max(1);
            self.shapes.push(Shape {
                id: self.window_id,
                number: 1,
                page: 1,
                current: true,
                file: self.number,
                height: self.rows.unwrap_or(24).saturating_sub(1),
                width: self.cols.unwrap_or(80),
                top: 1,
                bottom: rows,
                lines: rows,
                place: (self.buffer.dot.max(1), self.cursor),
                ..Default::default()
            });
        }
        Ok(self.shapes.clone())
    }
    /// The window with the cursor, as it was described last.
    fn layout(&self) -> Option<&Shape> {
        self.shapes.iter().find(|shape| shape.current)
    }
    /// Those with files that are open, windows, tab pages, and variables of these.
    fn on_windows(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        let page = self.tab.max(1);
        Ok(Some(match name {
            b"bufnr" => {
                let usual = Text(b"%".to_vec());
                let what = given.first().unwrap_or(&usual);
                match self.buffer_named(what)? {
                    Some(number) => Value::from(number),
                    None if number_at(given, 1, 0)? != 0 => {
                        self.may(Changes::Outside)?;
                        self.add_buffer(&what.text()?)?;
                        number(self.last_number)
                    }
                    None => Number(-1),
                }
            }
            b"bufname" => {
                let usual = Text(b"%".to_vec());
                let file = self.buffer_named(given.first().unwrap_or(&usual))?;
                Text(
                    file.and_then(|file| self.name_of(file))
                        .unwrap_or_default()
                        .to_vec(),
                )
            }
            b"bufexists" => self.buffer_named(&given[0])?.is_some().into(),
            b"buflisted" | b"bufloaded" => {
                let file = self.buffer_named(&given[0])?;
                let known = match name {
                    b"buflisted" => self.listed(),
                    _ => self.loaded(),
                };
                file.is_some_and(|file| known.contains(&file)).into()
            }
            b"bufwinnr" | b"bufwinid" => {
                let file = self.buffer_named(&given[0])?;
                let all = self.windows_now(out)?;
                let there = |shape: &&Shape| shape.page == page && Some(shape.file) == file;
                let found = all.iter().find(there);
                Number(found.map_or(-1, |shape| match name {
                    b"bufwinnr" => shape.number as i64,
                    _ => shape.id as i64,
                }))
            }
            b"winbufnr" | b"winheight" | b"winwidth" => {
                let shape = self.window_named(&given[0], out)?;
                let part = |shape: Shape| match name {
                    b"winbufnr" => shape.file as i64,
                    b"winheight" => shape.height as i64,
                    _ => shape.width as i64,
                };
                Number(shape.map_or(-1, part))
            }
            // Measured: all of it twice, because one window can be in another one's way.
            b"winrestcmd" => {
                let mut all = Vec::new();
                for shape in self
                    .windows_now(out)?
                    .iter()
                    .filter(|shape| shape.page == page)
                {
                    let (n, height, width) = (shape.number, shape.height, shape.width);
                    all.extend(format!(":{n}resize {height}|vert :{n}resize {width}|").bytes());
                }
                Text(all.repeat(2))
            }
            b"winnr" => {
                let what = text_at(given, 0)?;
                let all = self.windows_now(out)?;
                let here = all.iter().filter(|shape| shape.page == page);
                match &what[..] {
                    b"$" => number(here.count()),
                    b"#" => number(
                        here.clone()
                            .find(|shape| shape.last)
                            .map_or(0, |shape| shape.number),
                    ),
                    b"" => number(
                        here.clone()
                            .find(|shape| shape.current)
                            .map_or(1, |shape| shape.number),
                    ),
                    _ => return Err(self.blame(&what, "E15: Invalid expression:")),
                }
            }
            b"tabpagenr" => match &text_at(given, 0)?[..] {
                b"$" => number(self.tabs.max(1)),
                b"#" => number(self.last_tab),
                _ => number(page),
            },
            b"tabpagewinnr" | b"tabpagebuflist" => {
                let page = number_at(given, 0, page as i64)?;
                let all = self.windows_now(out)?;
                let here: Vec<_> = all
                    .iter()
                    .filter(|shape| shape.page as i64 == page)
                    .collect();
                match name {
                    b"tabpagebuflist" if here.is_empty() => Number(0),
                    b"tabpagebuflist" => {
                        numbers(&here.iter().map(|shape| shape.file).collect::<Vec<_>>())
                    }
                    _ if text_at(given, 1)? == b"$" => number(here.len()),
                    _ => number(
                        here.iter()
                            .find(|shape| shape.current || shape.waits)
                            .map_or(0, |shape| shape.number),
                    ),
                }
            }
            b"win_getid" => {
                let all = self.windows_now(out)?;
                let current = |shape: &&Shape| shape.current;
                let found = match given.first() {
                    None => all.iter().find(current),
                    Some(at) => {
                        let (at, page) = (at.number()?, number_at(given, 1, page as i64)?);
                        all.iter()
                            .find(|shape| shape.number as i64 == at && shape.page as i64 == page)
                    }
                };
                number(found.map_or(0, |shape| shape.id))
            }
            b"win_id2win" => {
                let id = given[0].number()?;
                let all = self.windows_now(out)?;
                let found = all
                    .iter()
                    .find(|shape| shape.id as i64 == id && shape.page == page);
                number(found.map_or(0, |shape| shape.number))
            }
            b"win_gotoid" => {
                let id = given[0].number()?;
                let all = self.windows_now(out)?;
                let Some(shape) = all.iter().find(|shape| shape.id as i64 == id) else {
                    return Ok(Some(Number(0)));
                };
                if shape.current {
                    return Ok(Some(Number(1)));
                }
                if shape.page != page {
                    let page = super::maps::TabCommand::Go(shape.page);
                    self.window_command(WindowCommand::Tab(page), out)?;
                }
                self.window_command(WindowCommand::Go(shape.number), out)?;
                self.typed = true;
                Number(1)
            }
            b"winline" | b"wincol" => {
                self.windows_now(out)?;
                let cell = self.layout().map_or((0, 0), |shape| shape.cell);
                number(1 + if name == b"winline" { cell.0 } else { cell.1 })
            }
            b"winsaveview" => {
                self.windows_now(out)?;
                let shape = self.layout().cloned().unwrap_or_default();
                let (row, col) = (self.buffer.dot.max(1), self.cursor);
                let line = self.buffer.line(row).unwrap_or_default();
                let columns = Columns {
                    tabstop: self.num("tabstop"),
                    list: false,
                };
                let items: [(&str, usize); 8] = [
                    ("lnum", row),
                    ("col", col),
                    ("coladd", 0),
                    ("curswant", columns.column(line, col.min(line.len()))),
                    ("topline", shape.top),
                    ("topfill", 0),
                    ("leftcol", shape.left),
                    ("skipcol", 0),
                ];
                let items = items
                    .into_iter()
                    .map(|(name, n)| (name.as_bytes().to_vec(), number(n)));
                items.collect::<BTreeMap<_, _>>().into()
            }
            b"winrestview" => {
                let Value::Dict(dict) = &given[0] else {
                    return Err(texts::DICT);
                };
                let part = |name: &str| -> Result<Option<usize>> {
                    let value = dict.items.borrow().get(name.as_bytes()).map(Value::number);
                    Ok(value.transpose()?.map(|n| n.max(0) as usize))
                };
                let (row, col) = (part("lnum")?, part("col")?);
                self.stand_at(row.unwrap_or(self.buffer.dot), col.unwrap_or(self.cursor));
                if let Some(top) = part("topline")? {
                    self.view = Some((top.max(1), part("leftcol")?.unwrap_or(0)));
                }
                Number(0)
            }
            b"getbufvar" | b"getwinvar" | b"gettabvar" => {
                let usual = given.get(2).cloned().unwrap_or(Text(Vec::new()));
                let wanted = given[1].text()?;
                let (letter, number) = match name {
                    b"getbufvar" => (b'b', self.buffer_named(&given[0])?),
                    b"getwinvar" => (
                        b'w',
                        self.window_named(&given[0], out)?.map(|shape| shape.id),
                    ),
                    _ => (b't', usize::try_from(given[0].number()?).ok()),
                };
                let Some(number) = number else {
                    return Ok(Some(usual));
                };
                if let Some(option) = wanted.strip_prefix(b"&") {
                    let scope = usize::from(option.starts_with(b"l:")) * 2;
                    let option = &option[scope..];
                    let value = match letter {
                        b'b' if number == self.number => self.option_in(b"", option),
                        b'b' => self
                            .within(number, |editor| editor.option_in(b"", option))
                            .flatten(),
                        _ if number == self.window_id => self.option_in(b"", option),
                        _ => None,
                    };
                    return Ok(Some(value.unwrap_or(usual)));
                }
                let scope = self.scope_of(letter, number);
                if wanted.is_empty() {
                    return Ok(Some(Value::Dict(scope)));
                }
                let found = scope.items.borrow().get(&wanted).cloned();
                found.unwrap_or(usual)
            }
            b"setbufvar" | b"setwinvar" | b"settabvar" => {
                let wanted = given[1].text()?;
                let (letter, number) = match name {
                    b"setbufvar" => (b'b', self.buffer_named(&given[0])?),
                    b"setwinvar" => (
                        b'w',
                        self.window_named(&given[0], out)?.map(|shape| shape.id),
                    ),
                    _ => (b't', usize::try_from(given[0].number()?).ok()),
                };
                let Some(number) = number else {
                    // Measured: that there is no such file or window is no error.
                    return Ok(Some(Number(0)));
                };
                if let Some(option) = wanted.strip_prefix(b"&") {
                    let name = [b"l:", option].concat();
                    match letter {
                        b'b' if number == self.number => self.set_value(&name, &given[2])?,
                        b'b' => {
                            let set = |editor: &mut Self| editor.set_value(&name, &given[2]);
                            self.within(number, set).unwrap_or(Ok(()))?;
                        }
                        _ if number == self.window_id => self.set_value(&name, &given[2])?,
                        _ => return Err("The options of another window cannot be set here"),
                    }
                    return Ok(Some(Number(0)));
                }
                let scope = self.scope_of(letter, number);
                let old = scope.items.borrow_mut().insert(wanted, given[2].clone());
                drop(old);
                Number(0)
            }
            b"argc" => number(self.arguments.len()),
            b"argidx" => number(self.index),
            b"argv" => match given.first() {
                None => texts_of(self.arguments.clone()),
                Some(at) => {
                    let at = usize::try_from(at.number()?).ok();
                    let name = at.and_then(|at| self.arguments.get(at)).cloned();
                    Text(name.unwrap_or_default())
                }
            },
            _ => return Ok(None),
        }))
    }
    /// The window that a number or an identity names: 0 is the current one.
    fn window_named(&mut self, value: &Value, out: &mut dyn Write) -> Result<Option<Shape>> {
        let wanted = value.number()?;
        let page = self.tab.max(1);
        let all = self.windows_now(out)?;
        Ok(all.into_iter().find(|shape| match wanted {
            0 => shape.current,
            1000.. => shape.id as i64 == wanted,
            wanted => shape.page == page && shape.number as i64 == wanted,
        }))
    }

    /// Those that say what is here, and those that ask the user.
    fn on_user(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        Ok(Some(match name {
            b"has" => {
                let feature = given[0].text()?;
                match &feature[..] {
                    b"vim_starting" => (self.starting || self.opening).into(),
                    b"syntax_items" => (!self.value("syntax").is_empty()).into(),
                    feature => has(feature).into(),
                }
            }
            b"exists" => {
                let what = given[0].text()?;
                number(self.exists(&what, out)?)
            }
            b"mode" => {
                let whole = number_at(given, 0, 0)? != 0;
                let mode = match (self.mode, whole) {
                    ("no", false) => "n",
                    ("", _) => "c",
                    (mode, _) => mode,
                };
                Text(mode.into())
            }
            b"visualmode" => Text(self.last_selection.into()),
            b"hlexists" => self.colors.knows(&given[0].text()?).into(),
            b"pumvisible" => self.menu.into(),
            b"wildmenumode" => self.wild.into(),
            // The keys that wait are not read for input().
            b"inputsave" | b"inputrestore" => Number(0),
            b"isabsolutepath" => given[0].text()?.starts_with(b"/").into(),
            b"did_filetype" => (!self.value("filetype").is_empty()).into(),
            b"reg_recording" => Text(self.macros[0].into_iter().collect()),
            b"reg_executing" => Text(self.macros[1].into_iter().collect()),
            b"findfile" | b"finddir" => {
                let path = match given.get(1) {
                    Some(path) => path.text()?,
                    None => self.value("path").to_vec(),
                };
                let nth = number_at(given, 2, 1)?;
                let folders = name == b"finddir";
                let mut found = self
                    .find_named(&given[0].text()?, &path, folders)
                    .into_iter();
                match usize::try_from(nth) {
                    Err(_) => texts_of(found),
                    Ok(nth) => Text(found.nth(nth.max(1) - 1).unwrap_or_default()),
                }
            }
            b"getbufinfo" => self.buffers_known(given.first(), out)?,
            b"getcmdline" => Text(
                self.typing
                    .as_ref()
                    .map_or(Vec::new(), |typing| typing.1.clone()),
            ),
            b"getcmdpos" => number(self.typing.as_ref().map_or(0, |typing| typing.2 + 1)),
            b"getcmdtype" => {
                let kind = self.typing.as_ref().map(|typing| typing.0);
                Text(kind.into_iter().collect())
            }
            b"maparg" | b"mapcheck" | b"hasmapto" => self.about_maps(name, given)?,
            b"feedkeys" => {
                let how = if given.len() > 1 {
                    given[1].text()?
                } else {
                    b"m".to_vec()
                };
                if how.contains(&b'x') {
                    // Those would run at once.
                    self.unlocked()?;
                }
                let keys = given[0].text()?;
                self.keys_to_type.push((keys, !how.contains(&b'n')));
                Number(0)
            }
            b"input" | b"getchar" | b"getcharstr" | b"confirm" => {
                self.say_pending(out)?;
                let Some(asker) = self.asker.clone().filter(|_| self.ask) else {
                    return Ok(Some(match name {
                        b"input" | b"getcharstr" => Text(Vec::new()),
                        _ => Number(0),
                    }));
                };
                let answer = match name {
                    b"input" => {
                        let question = given[0].text()?;
                        let text = asker.read(&question, &text_at(given, 1)?);
                        self.answered = text.as_ref().map(|text| [&question, &text[..]].concat());
                        Text(text.unwrap_or_default())
                    }
                    b"confirm" => Number(self.confirmed(&*asker, given)?),
                    _ if number_at(given, 0, -1)? == 1 => Number(0),
                    _ => {
                        let key = asker.key(number_at(given, 0, -1)? == -1);
                        let plain = std::str::from_utf8(&key).ok().and_then(|key| {
                            let mut all = key.chars();
                            all.next().filter(|_| all.next().is_none())
                        });
                        match plain.filter(|_| name == b"getchar") {
                            Some(c) => Number(u32::from(c).into()),
                            None if key.is_empty() && name == b"getchar" => Number(0),
                            None => Text(key),
                        }
                    }
                };
                if asker.stopped() {
                    // Ctrl-C ends all that runs, or else nobody can answer any more.
                    self.checkpoint()?;
                    self.aborted = true;
                    return Err(super::REFUSED);
                }
                answer
            }
            _ => return Ok(None),
        }))
    }
    /// getbufinfo(): what is known of the buffers, or of one.
    fn buffers_known(&mut self, which: Option<&Value>, out: &mut dyn Write) -> Result<Value> {
        let (listed, loaded) = (self.listed(), self.loaded());
        let mut all: Vec<usize> = listed.iter().chain(&loaded).copied().collect();
        all.sort_unstable();
        all.dedup();
        match which {
            Some(Value::Dict(wanted)) => {
                let wanted = wanted.items.borrow();
                let is = |name: &str| {
                    wanted
                        .get(name.as_bytes())
                        .is_some_and(|value| value.number() != Ok(0))
                };
                let (only_listed, only_loaded) = (is("buflisted"), is("bufloaded"));
                let changed = is("bufmodified");
                all.retain(|n| !only_listed || listed.contains(n));
                all.retain(|n| !only_loaded || loaded.contains(n));
                all.retain(|n| !changed || self.is_unsaved(*n));
            }
            Some(which) => all = self.buffer_named(which)?.into_iter().collect(),
            None => {}
        }
        let shapes = self.windows_now(out)?;
        let mut known: Vec<Value> = Vec::new();
        for file in all {
            let windows: Vec<_> = shapes.iter().filter(|shape| shape.file == file).collect();
            let name = self.name_of(file).unwrap_or_default().to_vec();
            let name = if name.is_empty() {
                name
            } else {
                super::absolute(&name)
            };
            let loads = loaded.contains(&file);
            let measure = |editor: &mut Self| (editor.buffer.len(), editor.buffer.current().max(1));
            let (count, row) = match file == self.number {
                true => measure(self),
                false => self
                    .within(file, measure)
                    .filter(|_| loads)
                    .unwrap_or((0, 0)),
            };
            let mut items = BTreeMap::new();
            let mut put =
                |name: &str, value: Value| drop(items.insert(name.as_bytes().to_vec(), value));
            put("bufnr", number(file));
            put("name", Text(name));
            put("listed", listed.contains(&file).into());
            put("loaded", loads.into());
            put("changed", self.is_unsaved(file).into());
            put("hidden", (loads && windows.is_empty()).into());
            put("linecount", number(count));
            put("lnum", number(row));
            put(
                "windows",
                numbers(&windows.iter().map(|shape| shape.id).collect::<Vec<_>>()),
            );
            put("variables", Value::Dict(self.scope_of(b'b', file)));
            known.push(items.into());
        }
        Ok(known.into())
    }
    /// confirm(): which of the choices the user takes, or 0.
    fn confirmed(&self, asker: &dyn super::Asks, given: &[Value]) -> Result<i64> {
        let question = given[0].text()?;
        let choices = match text_at(given, 1)? {
            choices if choices.is_empty() => b"&Ok".to_vec(),
            choices => choices,
        };
        let usual = number_at(given, 2, 1)?;
        let (mut keys, mut letters) = (Vec::new(), Vec::new());
        for (at, choice) in choices.split(|&b| b == b'\n').enumerate() {
            let sign = choice.iter().position(|&b| b == b'&');
            let sign = sign.filter(|sign| sign + 1 < choice.len()).unwrap_or(0);
            let plain: Vec<u8> = choice.iter().copied().filter(|&b| b != b'&').collect();
            let Some(&letter) = plain.get(sign) else {
                continue;
            };
            let (open, close) = if usual == at as i64 + 1 {
                (b'[', b']')
            } else {
                (b'(', b')')
            };
            keys.extend(if keys.is_empty() { &b""[..] } else { b", " });
            keys.extend_from_slice(&plain[..sign]);
            keys.extend([open, letter, close]);
            keys.extend_from_slice(&plain[sign + 1..]);
            letters.push(letter.to_ascii_lowercase());
        }
        keys.extend(b": ");
        // The first letter is for Enter.
        let mut order = letters.clone();
        if let Some(at) = usize::try_from(usual.saturating_sub(1))
            .ok()
            .filter(|&at| at < order.len())
        {
            order.swap(0, at);
        }
        let answer = asker.choose(&question, &String::from_utf8_lossy(&keys), &order);
        let at = answer.and_then(|answer| letters.iter().position(|&letter| letter == answer));
        Ok(at.map_or(0, |at| at as i64 + 1))
    }
    fn exists(&mut self, what: &[u8], out: &mut dyn Write) -> Result<usize> {
        Ok(usize::from(match what {
            [b'&' | b'+', name @ ..] => {
                let scope = usize::from(matches!(name, [b'g' | b'l', b':', ..])) * 2;
                self.option_in(&name[..scope], &name[scope..]).is_some()
            }
            [b'$', name @ ..] => std::env::var_os(OsStr::from_bytes(name)).is_some(),
            [b'*', name @ ..] => {
                if is_known(name) {
                    return Ok(1);
                }
                let own = name.first().is_some_and(u8::is_ascii_uppercase)
                    || name.contains(&b'#')
                    || name.contains(&b':')
                    || own_script(name);
                let whole = self.function_name(name);
                own && (self.functions.contains_key(&whole)
                    || name.contains(&b'#') && self.find_function(&whole, out)?.is_some())
            }
            [b':', name @ ..] => {
                // Vim's reference manual, exists(): 2 is for a whole name, and 3 for the start of
                // more than one of those that :command made.
                if name.first().is_some_and(u8::is_ascii_uppercase) {
                    let own = self.has_command(name);
                    if own > 0 || name != b"Next" {
                        return Ok(own);
                    }
                }
                let known = more::command(&mut &name[..]);
                let ours =
                    matches!(known, Some((what, _)) if !matches!(what, more::More::Refused(_)));
                let whole = more::is_whole(name);
                let first = super::commands::name_of(name).filter(|_| known.is_none());
                let whole = whole || first.is_some_and(|first| first.as_bytes() == name);
                let word = name.iter().all(|b| b.is_ascii_alphabetic());
                let here = ours || word && first.is_some();
                return Ok(usize::from(here) * (1 + usize::from(whole)));
            }
            [b'#', event @ ..] => self.has_event(event),
            name if name.iter().all(|b| is_name(b) || matches!(b, b':' | b'#')) => {
                self.has_variable(name)
            }
            expression => {
                let found = self.whole_value(expression, out).is_ok();
                self.detail.clear();
                found
            }
        }))
    }
    fn about_maps(&mut self, name: &[u8], given: &[Value]) -> Result<Value> {
        let modes = text_at(given, 1)?;
        let modes = if modes.is_empty() {
            b"nvo".to_vec()
        } else {
            modes
        };
        let modes = modes
            .iter()
            .map(|&mode| if mode == b'x' { b'v' } else { mode });
        let what = given[0].text()?;
        if name == b"hasmapto" {
            let mut modes = modes;
            return Ok(modes.any(|mode| self.maps_to(mode, &what)).into());
        }
        let keys = self.mapped_keys(&what);
        for mode in modes {
            let exact = name == b"maparg";
            let Some((from, mapping)) = self.map_of(mode, &keys, exact) else {
                continue;
            };
            if number_at(given, 3, 0)? == 0 {
                return Ok(Text(mapping.shown()));
            }
            let mut items = BTreeMap::new();
            let mut put =
                |name: &str, value: Value| drop(items.insert(name.as_bytes().to_vec(), value));
            put("lhs", Text(shown_keys(&from)));
            put("rhs", Text(mapping.shown()));
            put("noremap", (!mapping.again).into());
            put("silent", mapping.silent.into());
            put("nowait", mapping.now.into());
            put("buffer", self.is_own_map(mode, &from).into());
            put("expr", mapping.expression.into());
            put("mode", Text(vec![mode]));
            put("sid", number(mapping.script));
            return Ok(items.into());
        }
        Ok(match number_at(given, 3, 0)? {
            0 => Text(Vec::new()),
            _ => BTreeMap::new().into(),
        })
    }
}

/// The microseconds of what reltime() gave.
fn span(value: &Value) -> Result<i64> {
    let Value::List(list) = value else {
        return Err(texts::LIST);
    };
    match &list.items.borrow()[..] {
        [seconds, rest] => Ok(texts::whole(seconds)?
            .saturating_mul(1_000_000)
            .saturating_add(texts::whole(rest)?)),
        _ => Err("E474: Invalid argument"),
    }
}

/// A window as functions of scripts see it.
#[derive(Clone, Debug, Default)]
pub struct Shape {
    pub id: usize,
    pub number: usize,
    pub page: usize,
    /// Whether it has the cursor, had it before, or has it when its page is shown.
    pub current: bool,
    pub last: bool,
    pub waits: bool,
    pub file: usize,
    pub height: usize,
    pub width: usize,
    /// The first line and the last one that it shows, its first column, and how many lines
    /// its text has.
    pub top: usize,
    pub bottom: usize,
    pub left: usize,
    pub lines: usize,
    /// The cursor in the text and in the window.
    pub place: (usize, usize),
    pub cell: (usize, usize),
}

/// The functions, how many arguments each one takes, and what it changes.
#[cfg(test)]
pub(crate) fn table() -> &'static [Known] {
    FUNCTIONS
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_functions_are_in_order() {
        assert!(super::FUNCTIONS.is_sorted_by(|a, b| a.0 < b.0));
    }
}
