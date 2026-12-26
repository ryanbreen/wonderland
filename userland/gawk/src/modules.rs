//! The functions that -l and @load add. GNU Awk User's Guide, section 17.7.
use super::{
    code::ERRNO,
    exact::Exact,
    table::Table,
    value::{Array, Value},
    vm::{subscripted, Vm},
    OsStr, OsStrExt, OsStringExt, Res,
};
use std::{
    fs, io,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::Path,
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

/// Each module's functions, and the arguments each cannot do without.
const MODULES: [(&str, &[(&str, usize)]); 7] = [
    ("ordchr", &[("ord", 1), ("chr", 1)]),
    ("readfile", &[("readfile", 1)]),
    ("time", &[("gettimeofday", 0), ("sleep", 1)]),
    ("intdiv", &[("intdiv", 3)]),
    ("filefuncs", &[("chdir", 1), ("stat", 2)]),
    ("readdir", &[]),
    ("inplace", &[("inplace::begin", 2), ("inplace::end", 2)]),
];

pub fn known(module: &str) -> bool {
    MODULES.iter().any(|m| m.0 == module)
}

/// Find a function of the loaded modules, and the arguments it needs.
pub fn function(loaded: &[String], id: &str) -> Option<usize> {
    let modules = MODULES.iter().filter(|m| loaded.iter().any(|l| l == m.0));
    let mut functions = modules.flat_map(|m| m.1);
    functions.find(|f| f.0 == id).map(|f| f.1)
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

/// Which argument of a module's function is an array.
pub fn array(name: &str) -> Option<usize> {
    match name {
        "intdiv" => Some(2),
        "stat" => Some(1),
        _ => None,
    }
}

pub(super) fn reason(e: &io::Error) -> String {
    bu_diag::file_error(e).to_string()
}

impl Vm {
    /// Call a function of a module with the last N values.
    pub(super) fn module_call(&mut self, name: &str, n: usize) -> Res<Value> {
        let least = function(&self.cfg.modules, name).unwrap_or_default();
        if n < least {
            return Err(
                format!("{name}: called with {n} arguments, expecting at least {least}").into(),
            );
        }
        let mut values = self.stack.split_off(self.stack.len() - n);
        // The array comes last, and is emptied before it is filled.
        let array = match array(name) {
            None => Array::default(),
            Some(i) => match subscripted(&mut values[i]) {
                Some(array) => array.clone(),
                None => {
                    self.warn(match name {
                        "stat" => "stat: second argument is not an array",
                        _ => "intdiv: third argument must be an array",
                    });
                    return Ok(Num(-1.));
                }
            },
        };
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
                let moved = std::env::set_current_dir(OsStr::from_bytes(&path));
                self.answer(moved.map(|()| Num(0.)), Num(-1.))
            }
            "stat" => {
                let path = self.text(&values[0])?;
                let follow = values.get(2).is_some_and(|v| v.truth(self.exact));
                array.borrow_mut().clear();
                let found = status(&path, follow).map(|items| {
                    *array.borrow_mut() = items;
                    Num(0.)
                });
                self.answer(found, Num(-1.))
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

/// What stat() puts into its array.
fn status(path: &[u8], follow: bool) -> io::Result<Table> {
    let file = Path::new(OsStr::from_bytes(path));
    let data = if follow {
        fs::metadata(file)?
    } else {
        fs::symlink_metadata(file)?
    };
    let kind = data.file_type();
    let mut items = Table::default();
    let mut add = |name: &str, value| items.set(name.as_bytes(), value);
    for (name, value) in [
        ("dev", data.dev() as f64),
        ("ino", data.ino() as f64),
        ("mode", f64::from(data.mode())),
        ("nlink", data.nlink() as f64),
        ("uid", f64::from(data.uid())),
        ("gid", f64::from(data.gid())),
        ("size", data.size() as f64),
        ("blocks", data.blocks() as f64),
        ("atime", data.atime() as f64),
        ("mtime", data.mtime() as f64),
        ("ctime", data.ctime() as f64),
        ("blksize", data.blksize() as f64),
        ("devbsize", 512.),
    ] {
        add(name, Num(value));
    }
    add("name", Value::text(path));
    add(
        "pmode",
        Value::text(bu_sys::mode_string(data.mode()).to_string().as_bytes()),
    );
    let word = match letter(kind) {
        'f' => "file",
        'd' => "directory",
        'l' => "symlink",
        'p' => "fifo",
        's' => "socket",
        'c' => "chardev",
        'b' => "blockdev",
        _ => "unknown",
    };
    add("type", Value::text(word.as_bytes()));
    if kind.is_symlink() {
        add(
            "linkval",
            Value::text(&fs::read_link(file)?.into_os_string().into_vec()),
        );
    }
    if kind.is_char_device() || kind.is_block_device() {
        add("rdev", Num(data.rdev() as f64));
    }
    Ok(items)
}

fn letter(kind: fs::FileType) -> char {
    match kind {
        k if k.is_file() => 'f',
        k if k.is_dir() => 'd',
        k if k.is_symlink() => 'l',
        k if k.is_fifo() => 'p',
        k if k.is_socket() => 's',
        k if k.is_char_device() => 'c',
        k if k.is_block_device() => 'b',
        _ => 'u',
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
        add(data.ino(), &entry.file_name(), letter(data.file_type()));
    }
    Ok(out)
}

impl Vm {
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
