//! What gawk can tell about a program: its messages to translate, its
//! variables, its functions, and the process.
use super::{
    cli,
    code::{NF, PROCINFO},
    exact, modules,
    parser::{self, Expr, Program},
    syntax,
    table::Table,
    value::{float, Value},
    vm::Vm,
    ByteSlice, OsStr, OsStrExt, OsStringExt, Res,
};
use bu_num::Context;
use std::{cell::RefCell, fs, io::Write, rc::Rc};
use Value::*;

/// The version of the language that this program reads.
const LANGUAGE: &str = "5.2.1";

/// Write to a file, or to standard output for "-".
pub(super) fn write(path: &OsStr, text: &[u8]) -> Result<(), String> {
    if path == "-" || path == "/dev/stdout" {
        let _ = bu_sys::end_by_sigpipe();
        return bu_diag::stdout(|out| out.write_all(text))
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

/// What a variable holds, for -d and for the debugger.
/// EXACT is the setting of -M.
pub(super) fn shown(v: &Value, exact: Option<Context>) -> String {
    // The command line can give a number.
    let read = v.is_input().then(|| v.numeric()).flatten();
    if let (Some(context), true) = (exact, read.is_some() || matches!(v, Num(_) | Big(_))) {
        return syntax(&v.exact(context).listed(context.round));
    }
    let number = read.map(Num);
    let v = number.as_ref().unwrap_or(v);
    match (v.array(), v.bytes(), v) {
        (Some(a), ..) => format!("array, {} elements", a.borrow().len()),
        (_, Some(s), Pattern(_)) => format!("@/{}/", syntax(s)),
        (_, _, Bool(b)) => u8::from(*b).to_string(),
        (_, Some(s), _) => quoted(s),
        (_, _, Num(n)) => {
            let mut text = Vec::new();
            if n.fract() == 0. && n.abs() < 1e16 && (*n != 0. || n.is_sign_positive()) {
                text.extend_from_slice(&v.plain());
            } else {
                float(&mut text, *n, b'g', 17);
            }
            syntax(&text)
        }
        (_, _, Big(n)) => syntax(&n.plain()),
        (_, _, Blank | Absent) => "uninitialized scalar".into(),
        _ => "untyped variable".into(),
    }
}

fn array(table: Table) -> Value {
    Arr(Rc::new(RefCell::new(table)))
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
    /// The names of all functions, or with SYMBOLS all variables with their
    /// values.
    pub(super) fn table(&mut self, symbols: bool) -> Res<Value> {
        let mut all = Table::default();
        if symbols {
            self.count_fields()?;
            for (name, v) in self.variables() {
                all.set(name.as_bytes(), v.clone());
            }
        } else {
            for name in self.functions() {
                all.set(name.as_bytes(), Value::text(name.as_bytes()));
            }
        }
        Ok(array(all))
    }
    /// Make the value of NF the one that its variable has.
    pub(super) fn count_fields(&mut self) -> Res<()> {
        let nf = self.record.count(&self.splitter)?;
        self.globals[NF as usize] = Num(nf as f64);
        Ok(())
    }
    pub(super) fn functions(&self) -> Vec<String> {
        let old = |s: &&&str| !self.cfg.traditional || !parser::NEW.contains(*s);
        let builtins = modules::BUILTINS.iter().filter(old);
        let own = self.code.functions.iter().map(|f| f.name.clone());
        builtins
            .map(|s| (*s).to_owned())
            .chain(own)
            .chain(modules::functions(&self.cfg.modules))
            .collect()
    }
    fn variables(&self) -> impl Iterator<Item = (&str, &Value)> {
        let all = self.names.iter().zip(&self.globals).enumerate();
        // Traditional awk has no PROCINFO.
        let shown = |&(i, (_, v)): &(usize, (&String, &Value))| {
            i != PROCINFO as usize || !self.cfg.traditional || !v.is_unset()
        };
        all.filter(shown).map(|(_, (name, v))| (name.as_str(), v))
    }
    /// What PROCINFO says from the start.
    pub(super) fn process(&self) -> Table {
        let mut info = Table::default();
        let mut add = |name: &str, value| info.set(name.as_bytes(), value);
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
        for (i, id) in bu_sys::privilege::groups().iter().flatten().enumerate() {
            add(&format!("group{}", i + 1), Num((*id).into()));
        }
        // They say that there is -M, whose arithmetic is a part of this program.
        let own = format!("Wonderland {}", self.cfg.version);
        add("gmp_version", Value::text(own.as_bytes()));
        add("mpfr_version", Value::text(own.as_bytes()));
        add("prec_min", Num(1.));
        add("prec_max", Num(exact::MOST));
        for (name, value) in [
            ("FS", "FS"),
            // Programs ask it for what the language has, so it is the version that this one follows.
            ("version", LANGUAGE),
            ("platform", "posix"),
            ("strftime", "%a %b %e %H:%M:%S %Z %Y"),
        ] {
            add(name, Value::text(value.as_bytes()));
        }
        let mut words = Table::default();
        for (i, s) in std::env::args_os().enumerate() {
            words.set(i.to_string().as_bytes(), Value::input(&s.into_vec()));
        }
        add("argv", array(words));
        if self.cfg.csv {
            add("CSV", Num(1.));
        }
        info
    }
    /// What each name is before the program runs, for PROCINFO.
    pub(super) fn identifiers(&self) -> Value {
        let mut all = Table::default();
        let mut add = |name: &str, kind: &str| {
            all.set(name.as_bytes(), Value::text(kind.as_bytes()));
        };
        add("SYMTAB", "array");
        add("FUNCTAB", "array");
        for (name, v) in self.variables() {
            let kind = match v {
                Arr(_) => "array",
                Unset => "untyped",
                _ => "scalar",
            };
            add(name, kind);
        }
        for name in modules::BUILTINS {
            add(name, "builtin");
        }
        for name in modules::functions(&self.cfg.modules) {
            add(&name, "extension");
        }
        for f in &self.code.functions {
            add(&f.name, "user");
        }
        array(all)
    }
    /// The global variables and their values, for -d.
    pub(super) fn dump(&self) -> Vec<u8> {
        let sizes = [
            ("FUNCTAB", self.functions().len()),
            ("SYMTAB", self.variables().count()),
        ];
        let mut lines: Vec<_> = sizes
            .map(|(name, size)| (name, format!("array, {size} elements")))
            .into();
        for (name, v) in self.variables() {
            lines.push((name, shown(v, self.exact)));
        }
        lines.sort_unstable();
        let lines = lines.iter().map(|(name, text)| format!("{name}: {text}\n"));
        lines.collect::<String>().into_bytes()
    }
}
