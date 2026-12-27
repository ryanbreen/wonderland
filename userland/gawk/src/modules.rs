//! The functions that -l and @load add. GNU Awk User's Guide, section 17.7.
use super::{
    cli,
    code::{Dest, ERRNO},
    exact::Exact,
    hierarchy, stored,
    streams::Kind,
    table::Table,
    value::{Array, Value},
    vm::{subscripted, Vm},
    wildcard::{self, Wildcard},
    ByteSlice, OsStr, OsStrExt, Res,
};
use bu_sys::shell::Fork;
use std::{
    cell::RefCell,
    fs, io,
    os::unix::fs::MetadataExt,
    path::Path,
    rc::Rc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use Value::*;

/// The functions of the language, as FUNCTAB lists them.
pub const BUILTINS: [&str; 42] = [
    "and",
    "asort",
    "asorti",
    "atan2",
    "bindtextdomain",
    "close",
    "compl",
    "cos",
    "dcgettext",
    "dcngettext",
    "exp",
    "fflush",
    "gensub",
    "gsub",
    "index",
    "int",
    "isarray",
    "length",
    "log",
    "lshift",
    "match",
    "mkbool",
    "mktime",
    "or",
    "patsplit",
    "rand",
    "rshift",
    "sin",
    "split",
    "sprintf",
    "sqrt",
    "srand",
    "strftime",
    "strtonum",
    "sub",
    "substr",
    "system",
    "systime",
    "tolower",
    "toupper",
    "typeof",
    "xor",
];

/// Each module's functions, with the fewest and the most arguments of each.
type Functions = &'static [(&'static str, usize, usize)];
const MODULES: [(&str, Functions); 12] = [
    ("ordchr", &[("ord", 1, 1), ("chr", 1, 1)]),
    ("readfile", &[("readfile", 1, 1)]),
    ("time", &[("gettimeofday", 0, 0), ("sleep", 1, 1)]),
    ("intdiv", &[("intdiv", 3, 3)]),
    (
        "filefuncs",
        &[
            ("chdir", 1, 1),
            ("stat", 2, 3),
            ("statvfs", 2, 2),
            ("fts", 3, 3),
        ],
    ),
    ("readdir", &[]),
    (
        "inplace",
        &[("inplace::begin", 2, 2), ("inplace::end", 2, 2)],
    ),
    ("fnmatch", &[("fnmatch", 3, 3)]),
    ("fork", &[("fork", 0, 0), ("waitpid", 1, 1), ("wait", 0, 0)]),
    ("revoutput", &[]),
    ("revtwoway", &[]),
    (
        "rwarray",
        &[
            ("writea", 2, 2),
            ("reada", 2, 2),
            ("writeall", 1, 1),
            ("readall", 1, 1),
        ],
    ),
];

/// The variables that the loaded modules make.
pub fn variables(loaded: &[String]) -> impl Iterator<Item = &'static str> + '_ {
    let of = |module: &String| match module.as_str() {
        "filefuncs" => hierarchy::FLAGS.iter().map(|flag| flag.0).collect(),
        "fnmatch" => vec!["FNM", "FNM_NOMATCH"],
        "revoutput" => vec!["REVOUT"],
        _ => Vec::new(),
    };
    loaded.iter().flat_map(of)
}

pub fn known(module: &str) -> bool {
    MODULES.iter().any(|m| m.0 == module)
}

/// Find a function of the loaded modules, and the fewest and the most arguments it takes.
pub fn function(loaded: &[String], id: &str) -> Option<(usize, usize)> {
    let modules = MODULES.iter().filter(|m| loaded.iter().any(|l| l == m.0));
    let mut functions = modules.flat_map(|m| m.1);
    functions.find(|f| f.0 == id).map(|f| (f.1, f.2))
}

/// The names of the loaded modules' functions.
pub fn functions(loaded: &[String]) -> impl Iterator<Item = String> + '_ {
    let modules = MODULES.iter().filter(|m| loaded.iter().any(|l| l == m.0));
    modules.flat_map(|m| m.1).map(|f| f.0.to_owned())
}

/// Every function there can be besides the program's own.
fn all() -> impl Iterator<Item = &'static str> {
    let own = BUILTINS.iter().copied();
    own.chain(MODULES.iter().flat_map(|m| m.1).map(|f| f.0))
}

/// The number of a function that an indirect call can reach.
pub fn callable(loaded: &[String], id: &str) -> Option<usize> {
    let i = all().position(|name| name == id)?;
    (i < BUILTINS.len() || function(loaded, id).is_some()).then_some(i)
}

/// The name of the function with this number.
pub fn name(i: usize) -> &'static str {
    all().nth(i).unwrap_or_default()
}

/// Which arguments of a module's function are arrays.
pub fn arrays(name: &str) -> &'static [usize] {
    match name {
        "intdiv" => &[2],
        "stat" | "statvfs" | "writea" | "reada" => &[1],
        "fts" => &[0, 2],
        _ => &[],
    }
}

pub(super) fn reason(e: &io::Error) -> String {
    bu_diag::file_error(e).to_string()
}

impl Vm {
    /// Call a function of a module with the last N values.
    pub(super) fn module_call(&mut self, name: &str, n: usize) -> Res<Value> {
        let (least, most) = function(&self.cfg.modules, name).unwrap_or_default();
        if n < least {
            return Err(
                format!("{name}: called with {n} arguments, expecting at least {least}").into(),
            );
        }
        let mut values = self.stack.split_off(self.stack.len() - n);
        if n > most && self.lint {
            self.remark(&format!(
                "{name}: called with {n} arguments, expecting no more than {most}"
            ))?;
        }
        let mut found = Vec::new();
        for i in arrays(name) {
            let Some(array) = subscripted(&mut values[*i]) else {
                self.warn(&match (name, i) {
                    ("statvfs", _) => "stat: bad parameters".to_owned(),
                    ("intdiv", _) => "intdiv: third argument must be an array".to_owned(),
                    (_, i) => {
                        let which = ["first", "second", "third"][*i];
                        format!("{name}: {which} argument is not an array")
                    }
                });
                if matches!(name, "fts" | "writea" | "reada") {
                    self.failed("Invalid argument");
                }
                let failed = if matches!(name, "writea" | "reada") {
                    0.
                } else {
                    -1.
                };
                return Ok(Num(failed));
            };
            found.push(array.clone());
        }
        // What a function fills is its last array.
        let array = found.last().cloned().unwrap_or_default();
        match name {
            "ord" => {
                let text = self.text(&values[0])?;
                Ok(Num(text.first().copied().unwrap_or_default().into()))
            }
            "chr" => {
                let n = values[0].num();
                Ok(Value::text(&[if n < 0. { 0 } else { n as u64 as u8 }]))
            }
            "readfile" => {
                let path = self.text(&values[0])?;
                let read = fs::read(OsStr::from_bytes(&path));
                self.answer(read.map(|s| Value::text(&s)), Value::text(b""))
            }
            "gettimeofday" => {
                let now = SystemTime::now().duration_since(UNIX_EPOCH);
                Ok(Num(now.map_or(-1., |d| d.as_secs_f64())))
            }
            "sleep" => {
                let time = values[0].num();
                if time < 0. {
                    self.globals[ERRNO as usize] = Value::text(b"sleep: argument is negative");
                    return Ok(Num(-1.));
                }
                std::thread::sleep(Duration::try_from_secs_f64(time).unwrap_or(Duration::MAX));
                Ok(Num(0.))
            }
            "chdir" => {
                let path = self.text(&values[0])?;
                self.streams.anchor();
                let moved = std::env::set_current_dir(OsStr::from_bytes(&path));
                self.answer(moved.map(|()| Num(0.)), Num(-1.))
            }
            "stat" | "statvfs" => {
                let path = self.text(&values[0])?;
                array.borrow_mut().clear();
                let found = match name {
                    "stat" => hierarchy::status(&path, values.len() > 2),
                    _ => hierarchy::volume(&path),
                };
                let found = found.map(|items| {
                    *array.borrow_mut() = items;
                    Num(0.)
                });
                self.answer(found, Num(-1.))
            }
            "fts" => {
                let (mut paths, mut nested) = (Vec::new(), false);
                for (_, v) in found[0].borrow().iter() {
                    match v.array() {
                        Some(_) => nested = true,
                        None => paths.push(self.text(v)?.to_vec()),
                    }
                }
                let items = match hierarchy::walk(&paths, values[1].num() as i32) {
                    Ok(items) if !nested => items,
                    walked => {
                        let why = walked.err().unwrap_or("Invalid argument");
                        self.failed(why);
                        return Ok(Num(-1.));
                    }
                };
                // As in the original, what was in the array before stays.
                for (name, item) in items {
                    array.borrow_mut().set(name, item);
                }
                Ok(Num(0.))
            }
            "fnmatch" => {
                let (pattern, text) = (self.text(&values[0])?, self.text(&values[1])?);
                let flags = values[2].num() as i32;
                let last = &mut self.wildcard.take();
                let fits = Wildcard::matches(last, &pattern, &text, flags, self.cfg.bytes);
                self.wildcard = last.take();
                Ok((!fits).into())
            }
            "fork" => {
                if self.edits.editing() {
                    // What both processes write would be in the file twice.
                    self.streams.settle();
                }
                let forked = bu_sys::shell::fork().map(|fork| match fork {
                    Fork::Child => 0,
                    Fork::Parent(pid) => pid,
                });
                if let Ok(0) = forked {
                    let edited = self.edits.leave();
                    self.streams.share(edited);
                }
                if let (Ok(0), Some(info)) = (&forked, self.settings()) {
                    let ids = [
                        ("pid", std::process::id()),
                        ("ppid", std::os::unix::process::parent_id()),
                    ];
                    for (name, id) in ids {
                        info.borrow_mut().set(name.as_bytes(), Num(id.into()));
                    }
                }
                self.answer(forked.map(|pid| Num(pid.into())), Num(-1.))
            }
            "wait" | "waitpid" => {
                // As in the original, waitpid() does not wait for a child that still runs.
                let (pid, hangs) = match values.first() {
                    Some(v) if name == "waitpid" => (v.num() as i32, false),
                    _ => (-1, true),
                };
                let ended = loop {
                    match bu_sys::shell::wait(pid, hangs, false) {
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        ended => break ended,
                    }
                };
                let pid = ended.map(|ended| Num(ended.map_or(0, |(pid, _)| pid).into()));
                self.answer(pid, Num(-1.))
            }
            "writea" | "writeall" => {
                let path = self.text(&values[0])?;
                let array = match name {
                    "writea" => array,
                    _ => self.table(true)?.array().unwrap_or_default(),
                };
                let written = stored::write(&array.borrow())
                    .ok_or_else(|| io::ErrorKind::InvalidInput.into())
                    .and_then(|data| {
                        stored::save(OsStr::from_bytes(&path).as_ref(), &data, &mut self.edits)
                    });
                self.answer(written.map(|()| Num(1.)), Num(0.))
            }
            "reada" | "readall" => {
                let path = self.text(&values[0])?;
                let read = fs::read(OsStr::from_bytes(&path));
                let items = read.and_then(|data| {
                    // Nothing else says that a file is not one of these.
                    let refused = || io::Error::from_raw_os_error(9);
                    stored::read(&data, self.exact).ok_or_else(refused)
                });
                let items = match items {
                    Ok(items) => items,
                    Err(e) => return self.answer(Err(e), Num(0.)),
                };
                if name == "reada" {
                    *array.borrow_mut() = items;
                } else {
                    self.restore_variables(items)?;
                }
                Ok(Num(1.))
            }
            "inplace::begin" | "inplace::end" => {
                if n > least {
                    return Err(
                        format!("{name}: expects {least} arguments but called with {n}").into(),
                    );
                }
                let file = self.text(&values[0])?;
                if name == "inplace::begin" {
                    return self.begin_edit(&file, self.folder()?);
                }
                self.end_edit(&file, &self.text(&values[1])?)
            }
            "intdiv" => self.divide(&values[0], &values[1], &array),
            _ => Err(format!("function `{name}' not defined").into()),
        }
    }
}

/// A directory as readdir gives it: a line of INODE/NAME/TYPE for each entry.
pub(super) fn listing(path: &Path) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut add = |inode: u64, name: &OsStr, kind| {
        out.extend(format!("{inode}/").bytes());
        out.extend(name.as_bytes());
        out.extend(format!("/{kind}\n").bytes());
    };
    for name in [".", ".."] {
        let inode = fs::metadata(path.join(name))?.ino();
        add(inode, OsStr::new(name), 'd');
    }
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let data = fs::symlink_metadata(entry.path())?;
        add(
            data.ino(),
            &entry.file_name(),
            hierarchy::letter(data.file_type()),
        );
    }
    Ok(out)
}

impl Vm {
    /// Make the variables of the loaded modules.
    pub(super) fn set_up_modules(&mut self) -> Res<()> {
        let modules = std::mem::take(&mut self.cfg.modules);
        for module in &modules {
            match module.as_str() {
                "filefuncs" => {
                    for (name, flag) in hierarchy::FLAGS {
                        self.set(name, Num(flag.into()))?;
                    }
                }
                "fnmatch" => {
                    let mut flags = Table::default();
                    for (name, flag) in [
                        ("CASEFOLD", wildcard::CASEFOLD),
                        ("FILE_NAME", wildcard::PATHNAME),
                        ("LEADING_DIR", wildcard::LEADING_DIR),
                        ("NOESCAPE", wildcard::NOESCAPE),
                        ("PATHNAME", wildcard::PATHNAME),
                        ("PERIOD", wildcard::PERIOD),
                    ] {
                        flags.set(name.as_bytes(), Num(flag.into()));
                    }
                    if self.get("FNM").is_unset() {
                        self.fill("FNM", flags);
                        self.set("FNM_NOMATCH", Num(1.))?;
                    } else {
                        self.warn("fnmatch init: could not install FNM array");
                    }
                }
                "revoutput" => {
                    self.mirrors = true;
                    if self.get("REVOUT").is_unset() {
                        self.set("REVOUT", Num(0.))?;
                    }
                }
                "revtwoway" => {
                    self.mirrors = true;
                    self.streams.glass = true;
                }
                _ => {}
            }
        }
        self.cfg.modules = modules;
        Ok(())
    }
    /// Make the global variable NAME, which has no value, an array of ITEMS.
    fn fill(&mut self, name: &str, items: Table) {
        let i = self.names.iter().position(|n| n == name);
        let i = i.unwrap_or_else(|| {
            self.names.push(name.to_owned());
            self.globals.push(Unset);
            self.names.len() - 1
        });
        if let Some(array) = subscripted(&mut self.globals[i]) {
            *array.borrow_mut() = items;
        } else {
            // It was read, which gave it no value either.
            self.globals[i] = Arr(Rc::new(RefCell::new(items)));
        }
    }
    /// Give the variables without a value the one that ITEMS has for them.
    fn restore_variables(&mut self, items: Table) -> Res<()> {
        for (key, value) in items.iter() {
            let id = crate::syntax(&key.text());
            let id = id.strip_prefix("awk::").unwrap_or(&id);
            if id.is_empty() || !self.get(id).is_unset() {
                continue;
            }
            let taken = BUILTINS.contains(&id)
                || function(&self.cfg.modules, id).is_some()
                || self.code.functions.iter().any(|f| f.name == id);
            if taken || !cli::is_name(id) {
                self.warn(&format!(
                    "readall: unable to set {}",
                    id.as_bytes().diagnostic()
                ));
                continue;
            }
            match value {
                Arr(array) => self.fill(id, array.take()),
                value if value.is_unset() && self.names.iter().any(|n| n == id) => {}
                value => self.set(id, value.clone())?,
            }
        }
        Ok(())
    }
    /// Whether a module turns around what is printed to PATH.
    pub(super) fn is_mirrored(&mut self, dest: Dest, path: &Value) -> Res<bool> {
        let path = self.text(path)?;
        if dest == Dest::Coprocess {
            return Ok(self.streams.mirrors(Kind::Coprocess, &path));
        }
        if dest == Dest::Pipe {
            return Ok(false);
        }
        let loaded = self.cfg.modules.iter().any(|m| m == "revoutput");
        self.streams.turns = loaded && self.get("REVOUT").num() != 0.;
        Ok(self.streams.is_turned(&path))
    }
    /// Give the value, or set ERRNO and give the one for a failure.
    fn answer(&mut self, result: io::Result<Value>, failed: Value) -> Res<Value> {
        Ok(result.unwrap_or_else(|e| {
            self.globals[ERRNO as usize] = Value::text(reason(&e).as_bytes());
            failed
        }))
    }
    fn divide(&mut self, a: &Value, b: &Value, array: &Array) -> Res<Value> {
        let context = self.exact;
        let of = |v: &Value| match context {
            Some(context) => v.exact(context).int(),
            None => Exact::Float(v.num().into()).int(),
        };
        let (a, b) = (of(a), of(b));
        let finite = a.is_finite() && b.is_finite();
        array.borrow_mut().clear();
        let refused = match context {
            Some(_) if !a.is_finite() => "numerator is not finite",
            Some(_) if !b.is_finite() => "denominator is not finite",
            _ if b.is_zero() => "division by zero attempted",
            _ => "",
        };
        if !refused.is_empty() {
            self.warn(&format!("intdiv: {refused}"));
            return Ok(Num(-1.));
        }
        let mut items = Table::default();
        let both = if finite {
            [a.quotient(&b), a.remainder(&b)].map(|n| match context {
                Some(_) => n.into(),
                None => Num(n.to_f64()),
            })
        } else {
            let (a, b) = (a.to_f64(), b.to_f64());
            [Num((a / b).trunc()), Num(a % b)]
        };
        for (name, value) in ["quotient", "remainder"].into_iter().zip(both) {
            items.set(name.as_bytes(), value);
        }
        *array.borrow_mut() = items;
        Ok(Num(0.))
    }
}
