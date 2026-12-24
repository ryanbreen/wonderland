//! What gawk can tell about a program: its messages to translate, its
//! variables, its functions, and the process.
use super::*;
use std::{fs, io::Write};

/// Write to a file, or to standard output for "-".
pub(super) fn write(path: &OsStr, text: &[u8]) -> Result<(), String> {
    if path == "-" || path == "/dev/stdout" {
        return bu_io::stdout(|out| out.write_all(text))
            .map_err(|e| bu_diag::file_error(&e).to_string());
    }
    fs::write(path, text).map_err(|e| {
        format!(
            "{}: {}",
            path.as_bytes().diagnostic(),
            bu_diag::file_error(&e)
        )
    })
}

/// Quote a string with only printable ASCII inside.
pub(super) fn quoted(s: &[u8]) -> String {
    let mut out = String::from("\"");
    for &b in s {
        match b {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            7 => out.push_str("\\a"),
            8 => out.push_str("\\b"),
            12 => out.push_str("\\f"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            11 => out.push_str("\\v"),
            b' '..=b'~' => out.push(b.into()),
            _ => out.push_str(&format!("\\{b:03o}")),
        }
    }
    out.push('"');
    out
}

/// The strings marked for translation, as a template for translators.
pub(super) fn messages(cfg: &cli::Config, program: &Program) -> Vec<u8> {
    let mut out = String::new();
    parser::visit(program, &mut |e, line| {
        let Expr::Call(name, args) = e else { return };
        let (id, plural) = match (name.as_str(), &args[..]) {
            (parser::MARK | "dcgettext", [Expr::Str(id), ..]) => (id, None),
            ("dcngettext", [Expr::Str(id), Expr::Str(plural), ..]) => (id, Some(plural)),
            _ => return,
        };
        let place = cfg.place(line);
        if !place.starts_with("cmd. line:") {
            out.push_str(&format!("#: {place}\n"));
        }
        out.push_str(&format!("msgid {}\n", quoted(id)));
        out.push_str(&match plural {
            Some(s) => {
                let s = quoted(s);
                format!("msgid_plural {s}\nmsgstr[0] \"\"\nmsgstr[1] \"\"\n\n")
            }
            None => "msgstr \"\"\n\n".to_owned(),
        });
    });
    out.into_bytes()
}

impl Vm {
    /// Is this the name of a table that shows the program itself?
    pub(super) fn table(&self, name: &str) -> bool {
        matches!(name, "SYMTAB" | "FUNCTAB")
            && !self.cfg.traditional
            && !self.globals.contains_key(name)
    }
    pub(super) fn symbols(&self, name: &str) -> bool {
        name == "SYMTAB" && self.table(name)
    }
    /// The names of all functions, or all variables with their values.
    pub(super) fn names(&self, table: &str) -> Value {
        let mut all = BTreeMap::new();
        if table == "FUNCTAB" {
            let modules = &self.cfg.modules;
            let builtins = modules::BUILTINS.iter();
            let old = |s: &&&str| !self.cfg.traditional || !parser::NEW.contains(*s);
            let builtins = builtins.filter(old).map(|s| (*s).to_owned());
            let own = self.program.functions.keys().cloned();
            for name in builtins.chain(own).chain(modules::functions(modules)) {
                all.insert(name.clone().into_bytes(), Str(name.into_bytes()));
            }
        } else {
            for name in self.variables() {
                all.insert(name.as_bytes().to_vec(), self.global(name));
            }
        }
        Arr(Rc::new(RefCell::new(all)))
    }
    fn variables(&self) -> std::collections::BTreeSet<&str> {
        let mut names = parser::globals(&self.program);
        names.extend(self.globals.keys().map(String::as_str));
        for hidden in ["$0", "SYMTAB", "FUNCTAB"] {
            names.remove(hidden);
        }
        names
    }
    /// What PROCINFO says from the start.
    pub(super) fn process(&self) -> BTreeMap<Vec<u8>, Value> {
        let mut info = BTreeMap::new();
        let mut add = |name: &str, value| {
            info.insert(name.as_bytes().to_vec(), value);
        };
        let (uid, euid) = bu_sys::user_ids();
        for (name, id) in [
            ("pid", std::process::id()),
            ("ppid", std::os::unix::process::parent_id()),
            ("pgrpid", bu_sys::shell::own_group() as u32),
            ("uid", uid),
            ("euid", euid),
            ("gid", bu_sys::real_gid()),
            ("egid", bu_sys::effective_gid()),
        ] {
            add(name, Num(id.into()));
        }
        for (name, value) in [
            ("FS", "FS"),
            ("version", self.cfg.version),
            ("platform", "posix"),
            ("strftime", "%a %b %e %H:%M:%S %Z %Y"),
        ] {
            add(name, Str(value.into()));
        }
        let words = std::env::args_os().enumerate();
        let words = words.map(|(i, s)| (i.to_string().into_bytes(), Input(s.into_vec())));
        add("argv", Arr(Rc::new(RefCell::new(words.collect()))));
        info
    }
    /// What each name is before the program runs, for PROCINFO.
    pub(super) fn identifiers(&self) -> Value {
        let mut all = BTreeMap::new();
        for name in ["SYMTAB", "FUNCTAB"] {
            all.insert(name.into(), Str("array".into()));
        }
        for name in self.variables() {
            let kind = match self.global(name) {
                Arr(_) => "array",
                Unset => "untyped",
                _ => "scalar",
            };
            all.insert(name.as_bytes().to_vec(), Str(kind.into()));
        }
        for name in modules::BUILTINS {
            all.insert(name.into(), Str("builtin".into()));
        }
        for name in modules::functions(&self.cfg.modules) {
            all.insert(name.into_bytes(), Str("extension".into()));
        }
        for name in self.program.functions.keys() {
            all.insert(name.clone().into_bytes(), Str("user".into()));
        }
        Arr(Rc::new(RefCell::new(all)))
    }
    /// The global variables and their values, for -d.
    pub(super) fn dump(&self) -> Vec<u8> {
        let size = |name| match self.names(name) {
            Arr(a) => a.borrow().len(),
            _ => 0,
        };
        let mut lines: Vec<_> = ["FUNCTAB", "SYMTAB"]
            .iter()
            .map(|name| (*name, format!("array, {} elements", size(name))))
            .collect();
        for name in self.variables() {
            let text = match self.global(name) {
                Str(s) | Input(s) => quoted(&s),
                Arr(a) => format!("array, {} elements", a.borrow().len()),
                Unset => "untyped variable".into(),
                Big(n) => n,
                n @ Num(_) => {
                    let whole = n.num().fract() == 0. && n.num().abs() < 1e16;
                    let text = if whole {
                        n.text()
                    } else {
                        let same = |v: &Value| Ok(v.text());
                        self.format_with(b"%.17g", &[n], same).unwrap_or_default()
                    };
                    syntax(&text)
                }
            };
            lines.push((name, text));
        }
        lines.sort_unstable();
        let lines = lines.iter().map(|(name, text)| format!("{name}: {text}\n"));
        lines.collect::<String>().into_bytes()
    }
}
