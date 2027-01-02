use super::*;
use bu_sys::accounts::{is_untold, Table};
use std::ffi::OsString;
use Expr::*;

fn number(s: &str) -> Result<Number> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    // Blanks and one more plus may stand between the comparison and the digits.
    let digits = digits.trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
    let n = digits.parse::<u64>().map_err(|_| String::new())?;
    Ok(Number(s.chars().next().unwrap(), i128::from(n)))
}
/// A count that is not plain decimal: with an exponent, a second sign, in hexadecimal, or inf.
fn real(value: &str) -> Result<f64> {
    let digits = value.strip_prefix(['+', '-']).unwrap_or(value);
    let digits = digits.trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
    let n = match bu_fmt::hex_prefix(digits) {
        Some((n, used)) if used == digits.len() => n,
        Some(_) => return Err(String::new()),
        None => digits.parse().map_err(|_| String::new())?,
    };
    if n.is_infinite() && digits.contains(|c: char| c.is_ascii_digit()) {
        return Err(String::new());
    }
    match n.is_nan() {
        true => Err(format!("invalid not-a-number argument: `{digits}'")),
        // More periods than any clock counts, and few enough to calculate with.
        false => Ok(n.clamp(-1e18, 1e18)),
    }
}
/// A count of periods of `unit` nanoseconds, and the nanoseconds of its decimal part.
fn period(value: &str, unit: i128) -> Result<(Number, i128)> {
    decimal_period(value, unit).or_else(|_| {
        let n = real(value)?;
        let part = ((n - n.floor()) * unit as f64) as i128;
        let sign = value.chars().next().unwrap_or('=');
        Ok((Number(sign, n.floor() as i128), part))
    })
}
fn decimal_period(value: &str, unit: i128) -> Result<(Number, i128)> {
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    if !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return Err(String::new());
    }
    // Digits on one side of the point are enough.
    let n = match whole {
        "" | "+" | "-" if !fraction.is_empty() => number(&format!("{whole}0"))?,
        _ => number(whole)?,
    };
    let digits = &fraction[..fraction.len().min(18)];
    let part = digits.parse::<i128>().unwrap_or(0) * unit / 10i128.pow(digits.len() as u32);
    Ok((n, part))
}
struct Parser<'a> {
    args: &'a [OsString],
    plan: Plan,
    syntax: &'a str,
    delete: bool,
    prune: bool,
    explicit_depth: bool,
    prompt: bool,
    /// Whether to warn, as -warn asks and a terminal input does.
    warn: bool,
    /// The last word read, the one before it, and the first that is not an option.
    last: &'a str,
    before: &'a str,
    first: &'a str,
}
impl<'a> Parser<'a> {
    fn peek(&self) -> &'a str {
        self.args.first().and_then(|a| a.to_str()).unwrap_or("")
    }
    fn take(&mut self, op: &str) -> Result<&'a str> {
        self.operand(op)?
            .to_str()
            .ok_or_else(|| format!("invalid text for {op}"))
    }
    fn operand(&mut self, op: &str) -> Result<&'a OsStr> {
        let (word, rest) = self
            .args
            .split_first()
            .ok_or_else(|| format!("missing argument to `{op}'"))?;
        self.args = rest;
        Ok(word)
    }
    fn number(&mut self, op: &str) -> Result<Number> {
        let v = self.take(op)?;
        number(v).map_err(|_| format!("non-numeric argument to {op}: {}", locale(v)))
    }
    fn warning(&self, text: &str) {
        if self.warn {
            diag().error(format!("warning: {text}"), 1);
        }
    }
    /// The message for an expression that ends where a term should be.
    fn unfinished(&self, end: &str) -> String {
        match self.last {
            "(" if end.is_empty() => "invalid expression; expected to find a ')' but didn't see one. Perhaps you need an extra predicate after '('".into(),
            "(" => "invalid expression; empty parentheses are not allowed.".into(),
            last if end.is_empty() => format!("expected an expression after '{last}'"),
            last => format!("expected an expression between '{last}' and ')'"),
        }
    }
    fn expression(&mut self, prec: u8, nesting: usize) -> Result<Expr> {
        if nesting > 256 {
            return Err("expression too deeply nested".into());
        }
        if prec == 3 {
            if self.args.is_empty() {
                return Err(self.unfinished(""));
            }
            let op = self.take("expression")?;
            if op == ")" {
                return Err(self.unfinished(op));
            }
            self.before = std::mem::replace(&mut self.last, op);
            if self.first.is_empty() && !is_option(op) {
                self.first = op;
            }
            return match op {
                "!" | "-not" => Ok(Not(Box::new(self.expression(3, nesting + 1)?))),
                "(" => {
                    let x = self.expression(0, nesting + 1)?;
                    if self.args.is_empty() {
                        return Err("invalid expression; I was expecting to find a ')' somewhere but did not see one.".into());
                    }
                    self.args = &self.args[1..];
                    Ok(x)
                }
                "," | "-a" | "-and" | "-o" | "-or" => Err(format!(
                    "invalid expression; you have used a binary operator '{op}' with nothing before it."
                )),
                _ => self.primary(op),
            };
        }
        let mut terms = vec![self.expression(prec + 1, nesting)?];
        while !self.args.is_empty() && self.peek() != ")" {
            let rank = match self.peek() {
                "," => 0,
                "-o" | "-or" => 1,
                _ => 2,
            };
            if rank != prec {
                break;
            }
            if rank < 2 || matches!(self.peek(), "-a" | "-and") {
                self.last = self.peek();
                self.args = &self.args[1..]
            }
            terms.push(self.expression(prec + 1, nesting)?);
        }
        if terms.len() == 1 {
            return Ok(terms.pop().unwrap());
        }
        // Reorder only contiguous runs of pure predicates. Output, errors and
        // traversal controls are barriers even at the highest optimization level.
        if prec != 0 {
            let level = self.plan.level;
            for run in terms.split_mut(|x| cost(x, level).is_none()) {
                run.sort_by_key(|x| {
                    let likelihood = if level == 3 { likelihood(x) } else { 0 };
                    (
                        cost(x, level),
                        if prec == 1 {
                            100 - likelihood
                        } else {
                            likelihood
                        },
                    )
                });
                if self.plan.trace("opt") {
                    for term in run {
                        bu_sys::eprintln!(
                            "opt: {} likelihood {}%",
                            describe(term),
                            likelihood(term)
                        );
                    }
                }
            }
        }
        Ok(match prec {
            0 => Comma(terms),
            1 => Or(terms),
            _ => And(terms),
        })
    }
    fn primary(&mut self, op: &str) -> Result<Expr> {
        if !self.first.is_empty() && is_global(op) {
            self.warning(&format!("you have specified the global option {op} after the argument {}, but global options are not positional, i.e., {op} affects tests specified before it as well as those specified after it.  Please specify global options before other arguments.", self.first));
        }
        match op {
            "-false" => return Ok(Const(false)),
            "-true" | "-noleaf" => (),
            "-warn" | "-nowarn" => self.warn = op == "-warn",
            "-context" => {
                self.operand(op)?;
                return Err("invalid predicate -context: SELinux is not enabled.".into());
            }
            "-maxdepth" | "-mindepth" => {
                let text = self.take(op)?;
                if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(format!(
                        "Expected a positive decimal integer argument to {op}, but got {}",
                        locale(text)
                    ));
                }
                let v = text
                    .parse()
                    .map_err(|_| format!("{text}: Numerical result out of range"))?;
                if op == "-maxdepth" {
                    self.plan.max = v
                } else {
                    self.plan.min = v
                }
            }
            "-depth" | "-d" => {
                if op == "-d" {
                    self.warning("the -d option is deprecated; please use -depth instead, because the latter is a POSIX-compliant feature.");
                }
                self.plan.depth = true;
                self.explicit_depth = true
            }
            "-daystart" => self.plan.daystart = true,
            "-mount" | "-xdev" => self.plan.walk.one_file_system = true,
            "-ignore_readdir_race" | "-noignore_readdir_race" => {
                self.plan.ignore_race = op == "-ignore_readdir_race"
            }
            "-follow" => self.plan.walk.follow = Follow::Logical,
            "-files0-from" => {
                if let Some(root) = self.plan.roots.first() {
                    return Err(format!(
                        "extra operand {}\nfind: file operands cannot be combined with -files0-from",
                        locale(root)
                    ));
                }
                let file = self.operand(op)?;
                self.plan.files = Some(file.to_owned());
            }
            "-regextype" => {
                self.syntax = self.take(op)?;
                bu_regex::known_syntax(self.syntax)?;
            }
            "-regex" | "-iregex" => {
                let typed = self.operand(op)?.as_bytes();
                let places = bu_nls::own_places;
                let re = bu_regex::in_syntax(self.syntax, typed, op == "-iregex", places);
                let re = re.map_err(|e| {
                    format!(
                        "failed to compile regular expression '{}': {}",
                        typed.diagnostic(),
                        e.regcomp(typed)
                    )
                })?;
                return Ok(Expr::Regex(Box::new(re)));
            }
            "-name" | "-iname" | "-path" | "-ipath" | "-wholename" | "-iwholename" | "-lname"
            | "-ilname" => {
                let fold = op.starts_with("-i");
                let p = self.operand(op)?;
                let bytes = p.as_bytes();
                if op.ends_with("name") && !op.ends_with("lname") && !op.ends_with("wholename") {
                    if bytes.len() > 1 && bytes.contains(&b'/') {
                        let whole = op.replace("name", "wholename");
                        self.warning(&format!("‘{op}’ matches against basenames only, but the given pattern contains a directory separator (‘/’), thus the expression will evaluate to false all the time.  Did you mean ‘{whole}’?"));
                    }
                } else if !op.ends_with("lname")
                    && bytes.ends_with(b"/")
                    && !self
                        .plan
                        .roots
                        .iter()
                        .any(|r| r.as_os_str().as_bytes().ends_with(b"/"))
                {
                    bu_sys::eprintln!(
                        "find: warning: {op} {} will not match anything because it ends with /.",
                        bytes.diagnostic()
                    );
                }
                if bytes.contains(&b'[') && bytes.contains(&b'-') {
                    // LOCPATH can be relative to this directory, which the search
                    // leaves.
                    bu_nls::own_places();
                }
                return Ok(Glob(
                    op.trim_start_matches('-').trim_start_matches('i').into(),
                    p.into(),
                    fold,
                ));
            }
            "-type" | "-xtype" => {
                let types = self.take(op)?;
                if types.is_empty() {
                    return Err(format!(
                        "Arguments to {op} should contain at least one letter"
                    ));
                }
                let mut rest = types.chars();
                let mut seen = String::new();
                while let Some(c) = rest.next() {
                    if c == 'D' {
                        return Err(format!("{op} D is not supported because Solaris doors are not supported on the platform find was compiled on."));
                    }
                    if !"bcdflps".contains(c) {
                        return Err(format!("Unknown argument to {op}: {c}"));
                    }
                    if seen.contains(c) {
                        return Err(format!(
                            "Duplicate file type '{c}' in the argument list to {op}."
                        ));
                    }
                    seen.push(c);
                    match rest.next() {
                        Some(',') if rest.as_str().is_empty() => {
                            return Err(format!("Last file type in list argument to {op} is missing, i.e., list is ending on: ','"))
                        }
                        None | Some(',') => (),
                        Some(_) => return Err(format!("Must separate multiple arguments to {op} using: ','")),
                    }
                }
                return Ok(Type(op == "-xtype", types.into()));
            }
            "-size" => {
                let v = self.take(op)?;
                let invalid = |digits: &str| {
                    number(digits).map_err(|_| format!("Invalid argument `{v}' to -size"))
                };
                let unit = match v.as_bytes().last() {
                    None => return Err("invalid null argument to -size".into()),
                    Some(b'c') => 1,
                    Some(b'w') => 2,
                    Some(b'b') => 512,
                    Some(b'k') => 1024,
                    Some(b'M') => 1 << 20,
                    Some(b'G') => 1 << 30,
                    Some(b'0'..=b'9') => return Ok(Size(invalid(v)?, 512)),
                    _ => {
                        let last = v.chars().next_back().unwrap();
                        return Err(format!("invalid -size type `{last}'"));
                    }
                };
                return Ok(Size(invalid(&v[..v.len() - 1])?, unit));
            }
            "-perm" => {
                let v = self.take(op)?;
                if v.starts_with('+') && v[1..].bytes().all(|b| b.is_ascii_digit()) {
                    return Err(format!("invalid mode {}", locale(v)));
                }
                let mode = v.strip_prefix(['-', '/']).unwrap_or(v);
                let bits = chown::mode(mode, 0, false, 0)
                    .filter(|_| !mode.is_empty())
                    .ok_or_else(|| format!("invalid mode {}", locale(v)))?;
                if bits == 0 && v.starts_with('/') {
                    bu_sys::eprintln!("find: warning: you have specified a mode pattern {v} (which is equivalent to /000). The meaning of -perm /000 has now been changed to be consistent with -perm -000; that is, while it used to match no files, it now matches all files.");
                }
                return Ok(Perm(v.chars().next().unwrap(), bits));
            }
            "-user" | "-group" => {
                let name = self.operand(op)?.as_bytes();
                let user = op == "-user";
                let table = if user { Table::Users } else { Table::Groups };
                let named = table.find_id(name);
                let number = || {
                    let number = name.trim_ascii_start();
                    let number = number.strip_prefix(b"+").unwrap_or(number);
                    bu_sys::identity::parse::id(number)
                };
                let id = match &named {
                    Ok(Some(id)) => Some(*id),
                    Err(why) if is_untold(why) => None,
                    _ => number(),
                };
                let id = id.ok_or_else(|| {
                    let id = if user { "UID" } else { "GID" };
                    let given = locale(OsStr::from_bytes(name));
                    let text = format!(
                        "invalid {} name or {id} argument to {op}: {given}",
                        &op[1..]
                    );
                    match &named {
                        Err(why) => format!("{text}: {}", bu_diag::file_error(why)),
                        Ok(_) => text,
                    }
                })?;
                return Ok(Count(
                    if user { "-uid" } else { "-gid" }.into(),
                    Number('=', id.into()),
                ));
            }
            "-nouser" | "-nogroup" => return Ok(Unknown(op == "-nouser", self.plan.acts)),
            "-uid" | "-gid" | "-links" | "-inum" => return Ok(Count(op.into(), self.number(op)?)),
            "-readable" => return Ok(Access(bu_sys::Access::READ)),
            "-writable" => return Ok(Access(bu_sys::Access::WRITE)),
            "-executable" => return Ok(Access(bu_sys::Access::EXECUTE)),
            "-fstype" => return Ok(Filesystem(self.operand(op)?.into())),
            "-empty" => return Ok(Empty),
            "-samefile" => {
                let m = self.reference(op)?;
                return Ok(Same(m.dev(), m.ino()));
            }
            "-used" => {
                let value = self.take(op)?;
                let (n, part) = period(value, DAY).map_err(|e| match e.is_empty() {
                    true => format!("Invalid argument {value} to {op}"),
                    false => e,
                })?;
                return Ok(Used(n.0, n.1 * DAY + part));
            }
            "-mtime" | "-mmin" | "-atime" | "-amin" | "-ctime" | "-cmin" => {
                let minute = op.ends_with("min");
                let unit = if minute { 60_000_000_000 } else { DAY };
                let value = self.take(op)?;
                // Shift the reference instant by the fractional unit, keeping
                // the original integer comparison and its half-open window.
                let (n, shift) = period(value, unit).map_err(|e| match e.is_empty() {
                    true => format!("invalid argument `{value}' to `{op}'"),
                    false => e,
                })?;
                let mut base = nanos(self.plan.now);
                if self.plan.daystart {
                    let z = &self.plan.zone;
                    let midnight = z
                        .parse("00:00", self.plan.now)
                        .map_err(|_| "invalid day start")?;
                    base = nanos(midnight) + 86_400_000_000_000;
                    if !minute {
                        base -= 1;
                    }
                }
                // -N compares elapsed time directly. Exact and +N count
                // the minute in progress as minute one.
                if minute && n.0 != '-' {
                    base += unit - 1;
                }
                return Ok(Age(op.as_bytes()[1] as char, n, base - shift, unit));
            }
            "-newer" | "-anewer" | "-cnewer" => {
                let m = self.reference(op)?;
                return Ok(Newer(
                    if op == "-newer" {
                        'm'
                    } else {
                        op.as_bytes()[1] as char
                    },
                    stamp(&m, 'm').ok_or("invalid timestamp")?,
                ));
            }
            _ if op.starts_with("-newer") && op.len() == 8 => {
                let x = op.as_bytes()[6] as char;
                let y = op.as_bytes()[7] as char;
                if !"acmB".contains(x) || !"acmBt".contains(y) {
                    return Err(format!("invalid predicate `{op}'"));
                }
                let t = if y == 't' {
                    if self.args.is_empty() {
                        return Err(format!("The ‘{op}’ test needs an argument"));
                    }
                    let input = self.take(op)?;
                    self.plan.zone.parse(input, self.plan.now).map_err(|_| {
                        format!(
                            "I cannot figure out how to interpret {} as a date or time",
                            locale(input)
                        )
                    })?
                } else {
                    stamp(&self.reference(op)?, y)
                        .ok_or("cannot determine birth time of reference file")?
                };
                return Ok(Newer(x, t));
            }
            "-quit" => return Ok(Quit),
            "-prune" => {
                self.prune = true;
                return Ok(Prune);
            }
            "-delete" => {
                self.delete = true;
                self.plan.acts += 1;
                self.plan.depth = true;
                self.plan.implicit = false;
                return Ok(Delete);
            }
            "-exec" | "-execdir" | "-ok" | "-okdir" => {
                self.plan.implicit = false;
                self.plan.acts += 1;
                let ask = op.starts_with("-ok");
                self.prompt |= ask;
                let mut words: Vec<OsString> = vec![];
                loop {
                    let w = self.operand(op)?;
                    if words.is_empty() && w == ";" {
                        return Err(format!("invalid argument `;' to `{op}'"));
                    }
                    if !ask && w == "+" {
                        if let Some(prev) = words
                            .last()
                            .filter(|x| x.as_bytes().ends_with(b"{}") && x.len() > 2)
                        {
                            return Err(format!("In ‘{op} ... {{}} +’ the ‘{{}}’ must appear by itself, but you specified {}", locale(prev)));
                        }
                    }
                    if w == ";" || !ask && w == "+" && words.last().is_some_and(|s| s == "{}") {
                        return action::Exec::new(words, op.ends_with("dir"), ask, w == "+")
                            .map(Exec);
                    }
                    words.push(w.into())
                }
            }
            "-print" | "-print0" | "-printf" | "-ls" | "-fprint" | "-fprint0" | "-fprintf"
            | "-fls" => {
                self.plan.implicit = false;
                let file = if op.starts_with("-f") {
                    Some(self.operand(op)?)
                } else {
                    None
                };
                let fmt = if op == "-fprintf" && self.args.is_empty() {
                    let file = file.unwrap_or_default().as_bytes();
                    return Err(format!(
                        "invalid argument `{}' to `{op}'",
                        file.diagnostic()
                    ));
                } else if op.ends_with("printf") {
                    Some(self.operand(op)?)
                } else {
                    None
                };
                return output::Output::new(op, file, fmt, &mut self.plan.outputs).map(Output);
            }
            "-help" | "--help" | "-version" | "--version" => return Err(op.into()),
            _ if !op.starts_with('-') => {
                // A shell puts names of files in place of a pattern without quotes.
                let before = self.before;
                let hint = if before.is_empty() || fs::symlink_metadata(op).is_err() {
                    String::new()
                } else {
                    format!("\nfind: possible unquoted pattern after predicate `{before}'?")
                };
                return Err(format!("paths must precede expression: `{op}'{hint}"));
            }
            _ => return Err(format!("unknown predicate `{op}'")),
        }
        Ok(Const(true))
    }
    fn reference(&mut self, op: &str) -> Result<Metadata> {
        let path = Path::new(self.operand(op)?);
        metadata(path, self.plan.follow(0), true)
            .map_err(|e| format!("{}: {}", locale(path), bu_diag::file_error(&e)))
    }
}
/// An option applies to the whole traversal wherever it is written, and find warns of one that
/// follows a test or an action.
fn is_global(op: &str) -> bool {
    matches!(
        op,
        "-depth"
            | "-d"
            | "-maxdepth"
            | "-mindepth"
            | "-mount"
            | "-xdev"
            | "-noleaf"
            | "-files0-from"
            | "-ignore_readdir_race"
            | "-noignore_readdir_race"
    )
}
/// The first word that none of these is the one that the warning names.
fn is_option(op: &str) -> bool {
    is_global(op)
        || matches!(
            op,
            "-daystart" | "-follow" | "-regextype" | "-warn" | "-nowarn"
        )
}
use std::ffi::OsStr;
// Among equally expensive tests, short-circuit AND on an unlikely
// predicate and OR on a likely one. Never cross a side-effect barrier.
fn likelihood(x: &Expr) -> u8 {
    match x {
        Const(true) => 100,
        Const(false) => 0,
        Glob(_, pat, _) if pat == "*" => 100,
        Glob(_, pat, _) if !pat.as_bytes().iter().any(|c| b"*?[".contains(c)) => 1,
        Glob(..) => 20,
        Type(false, t) if t == "f" => 80,
        Type(false, t) if t == "d" => 15,
        Same(..) => 1,
        _ => 50,
    }
}

fn describe(x: &Expr) -> String {
    match x {
        And(v) | Or(v) | Comma(v) => {
            let op = match x {
                And(_) => "AND",
                Or(_) => "OR",
                _ => "COMMA",
            };
            format!(
                "{}({})",
                op,
                v.iter().map(describe).collect::<Vec<_>>().join(", ")
            )
        }
        Not(term) => format!("NOT({})", describe(term)),
        Glob(k, p, _) => format!("{k} {}", p.as_bytes().diagnostic()),
        Type(_, kind) => format!("type {kind}"),
        Const(v) => v.to_string(),
        Exec(_) => "exec".into(),
        Output(_) => "output".into(),
        Delete => "delete".into(),
        Expr::Regex(_) => "regex".into(),
        Prune => "prune".into(),
        Quit => "quit".into(),
        _ => "metadata".into(),
    }
}
fn cost(x: &Expr, level: u8) -> Option<u8> {
    match x {
        Const(_) | Glob(..) => Some(0),
        Expr::Regex(_) => Some(1),
        Type(false, _) if level >= 2 => Some(2),
        Size(..) | Count(..) | Perm(..) | Newer(..) | Age(..) | Same(..) | Type(false, _) => {
            Some(3)
        }
        Unknown(..) | Access(_) | Filesystem(_) | Type(true, _) if level == 3 => Some(4),
        _ => None,
    }
}
fn timezone() -> Zone {
    let tz = env::var_os("TZ");
    if let Some(raw) = tz.as_deref().filter(|s| s.to_str().is_none()) {
        let name = raw.as_bytes().strip_prefix(b":").unwrap_or(raw.as_bytes());
        if name
            .split(|&b| b == b'/')
            .all(|s| !matches!(s, b"" | b"." | b".."))
        {
            if let Ok(data) =
                fs::read(Path::new("/usr/share/zoneinfo").join(OsStr::from_bytes(name)))
            {
                if let Ok(zone) = Zone::tzif(&data) {
                    return zone;
                }
            }
        }
        return Zone::utc();
    }
    Zone::load(tz.as_deref().and_then(OsStr::to_str)).unwrap_or_else(|_| Zone::utc())
}
pub(super) fn parse(mut args: &[OsString]) -> Result<std::result::Result<(Plan, Expr), ExitCode>> {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(|e| e.to_string())?;
    let mut plan = Plan {
        walk: Default::default(),
        min: 0,
        max: usize::MAX,
        depth: false,
        ignore_race: false,
        level: 1,
        zone: timezone(),
        times: Times::current(),
        now: Timestamp::new(now.as_secs() as i64, now.subsec_nanos())
            .map_err(|_| "invalid system time")?,
        daystart: false,
        roots: vec![],
        files: None,
        debug: HashSet::new(),
        implicit: true,
        acts: 0,
        outputs: Vec::new(),
    };
    while let Some(a) = args.first() {
        match a.to_str().unwrap_or("") {
            "-D" => {
                args = &args[1..];
                let categories = args.first().and_then(|s| s.to_str()).ok_or(
                    "Missing argument after the -D option.\n\
                         Try 'find --help' for more information.",
                )?;
                for category in categories.split(',') {
                    match category {
                        "help" => {
                            return Ok(Err(diag().help(
                                "Diagnostics: exec, opt, rates, search, stat, time, tree, all\n",
                                0,
                            )))
                        }
                        "all" | "exec" | "opt" | "rates" | "search" | "stat" | "time" | "tree" => {
                            plan.debug.insert(category.into());
                        }
                        _ => {
                            diag()
                                .error(format!("Ignoring unrecognised debug flag ‘{category}’"), 1);
                        }
                    }
                }
            }
            "-P" => plan.walk.follow = Follow::Physical,
            "-H" => plan.walk.follow = Follow::Arguments,
            "-L" => plan.walk.follow = Follow::Logical,
            "--" => {
                args = &args[1..];
                break;
            }
            s if s.starts_with("-O") => {
                let level = &s[2..];
                if level.is_empty() {
                    return Err(
                        "The -O option must be immediately followed by a decimal integer".into(),
                    );
                }
                if !level.starts_with(|c: char| c.is_ascii_digit()) {
                    return Err("Please specify a decimal number immediately after -O".into());
                }
                plan.level = level
                    .parse::<u16>()
                    .map_err(|_| format!("Invalid optimisation level {level}"))?
                    .clamp(1, 3) as u8
            }
            _ => break,
        }
        args = &args[1..]
    }
    while let Some(a) = args.first() {
        if a.as_bytes().starts_with(b"-") && a != "-" || matches!(a.to_str(), Some("!" | "(")) {
            break;
        }
        plan.roots.push(a.into());
        args = &args[1..];
    }
    let mut p = Parser {
        args,
        plan,
        syntax: "emacs",
        prune: false,
        delete: false,
        explicit_depth: false,
        prompt: false,
        warn: bu_sys::isatty_fd(0),
        last: "",
        before: "",
        first: "",
    };
    let expr = if args.is_empty() {
        Const(true)
    } else {
        match p.expression(0, 0) {
            Err(s) if matches!(s.as_str(), "-help" | "--help") => {
                return Ok(Err(diag().help(HELP, 0)))
            }
            Err(s) if matches!(s.as_str(), "-version" | "--version") => {
                return Ok(Err(diag().version(env!("CARGO_PKG_VERSION"), 0)))
            }
            other => other?,
        }
    };
    if !p.args.is_empty() {
        return Err("you have too many ')'".into());
    }
    if p.prune && p.delete && !p.explicit_depth {
        return Err("The -delete action automatically turns on -depth, but -prune does nothing when -depth is in effect.  If you want to carry on anyway, just explicitly use the -depth option.".into());
    }
    if p.plan.files.is_some() && p.prompt {
        return Err("Option -files0-from is incompatible with -ok and -okdir".into());
    }
    if p.plan.files.is_none() && p.plan.roots.is_empty() {
        p.plan.roots.push(".".into())
    }
    if p.plan.trace("time") {
        let now = nanos(p.plan.now);
        bu_sys::eprintln!(
            "time: ages count back from @{}.{:09}",
            now.div_euclid(1_000_000_000),
            now.rem_euclid(1_000_000_000)
        );
    }
    if p.plan.trace("tree") {
        bu_sys::eprintln!("tree: {}", describe(&expr));
    }
    Ok(Ok((p.plan, expr)))
}

/// Which searches hand a file without an owner to something that can remove it.
#[test]
fn what_acts_after_nouser() {
    for (args, wanted) in [
        ("-nouser -delete", true),
        ("-nouser -name -exec -print", false),
        ("-nouser -printf -delete", false),
        ("-nouser -fprintf /dev/null -ok", false),
        ("-nouser -name -exec -execdir echo {} +", true),
        ("-nouser ( -name a -o -ok echo ; )", true),
        ("-exec echo ; -nouser -print", false),
    ] {
        let words: Vec<_> = args.split_whitespace().map(OsString::from).collect();
        let (plan, expr) = parse(&words).unwrap().unwrap();
        fn before(expr: &Expr) -> Option<usize> {
            match expr {
                Unknown(_, before) => Some(*before),
                And(terms) => terms.iter().find_map(before),
                _ => None,
            }
        }
        assert_eq!(plan.acts > before(&expr).unwrap(), wanted, "{args}");
    }
}

#[test]
fn minute_windows() {
    for (args, age, expected) in [
        ("-mmin -1", 30, true),
        ("-amin -60", 3570, true),
        ("-cmin -1", 61, false),
        ("-mmin 1", 30, true),
        ("-mmin +1", 30, false),
        ("-daystart -mmin -1", 43200, false),
        ("-daystart -mmin +1", 43200, true),
    ] {
        let words: Vec<_> = args.split_whitespace().map(OsString::from).collect();
        let (plan, expr) = parse(&words).unwrap().unwrap();
        let term = match &expr {
            And(terms) => terms.last().unwrap(),
            other => other,
        };
        let Age(_, n, base, unit) = term else {
            panic!("{args}")
        };
        let end = if plan.daystart {
            nanos(plan.zone.parse("00:00", plan.now).unwrap()) + 86_400_000_000_000
        } else {
            nanos(plan.now)
        };
        let stamp = end - age * 1_000_000_000i128;
        assert_eq!(n.test((base - stamp).div_euclid(*unit)), expected, "{args}");
    }
}
