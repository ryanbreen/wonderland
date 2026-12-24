//! Expression evaluator shared by test and its closing-bracket form.
#![forbid(unsafe_code)]
use bu_diag::{Diagnostics, SUCCESS, TROUBLE};
use bu_opt::Info;
use bu_quote::Style;
use std::cmp::Ordering;
use std::ffi::OsStr;
use std::fs::{self, Metadata};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::process::ExitCode;

const HELP: &str = "\
Usage: [ EXPRESSION ]
Return 0 for true, 1 for false or 2 for an invalid expression.
Separate every operand, operator and bracket with spaces.
  -n STRING, -z STRING         Check for nonempty or empty text
  STRING = STRING              Compare text with =, !=, < or >
  N -eq M                      Compare integers with -eq -ne -lt -le -gt -ge
  -e FILE, -d FILE, -f FILE    Check existence, directory or regular file
  -L FILE, -h FILE             Check for a symbolic link
  -b, -c, -p, -S FILE          Check for a block or character device, pipe, or socket
  -s FILE, -N FILE             Check for a size above zero, or a change since the last read
  -r FILE, -w FILE, -x FILE    Check for read, write, or execute permission
  -O FILE, -G FILE             Check that you, or your group, own a file
  -u FILE, -g FILE, -k FILE    Check for the set-user-ID, set-group-ID, or sticky bit
  -t FD                        Check that a descriptor is open on a terminal
  A -ef B, A -nt B, A -ot B    Compare identity or modification times
  ! EXPR, ( EXPR )             Negate or group a condition
  EXPR -a EXPR, EXPR -o EXPR   Combine conditions with AND or OR
  --help, --version            Show this guide or the version without a closing bracket
";

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    run_with_args(false, env!("CARGO_PKG_VERSION"), argv)
}

pub fn run_with_args(
    bracket: bool,
    version: &str,
    argv: impl Iterator<Item = std::ffi::OsString>,
) -> ExitCode {
    run(bracket, false, version, argv)
}

/// As a shell runs it, where a group can hold any expression, also a group, and
/// -l gives no length.
pub fn builtin(
    bracket: bool,
    version: &str,
    argv: impl Iterator<Item = std::ffi::OsString>,
) -> ExitCode {
    run(bracket, true, version, argv)
}

fn run(
    bracket: bool,
    shell: bool,
    version: &str,
    argv: impl Iterator<Item = std::ffi::OsString>,
) -> ExitCode {
    let mut args = argv;
    let path = args.next().unwrap_or_default();
    let name = std::path::Path::new(&path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(if bracket { "[" } else { "test" });
    let diag = Diagnostics(name);
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, TROUBLE);
    }
    let words: Vec<_> = args.collect();
    let mut expr: Vec<_> = words.iter().map(|word| word.as_bytes()).collect();
    if bracket {
        match bu_opt::information(words.iter().cloned()) {
            Some(Info::Help) => return diag.help(HELP, SUCCESS),
            Some(Info::Version) => return Diagnostics("[").version(version, SUCCESS),
            None => {}
        }
        if expr.pop() != Some(b"]".as_slice()) {
            return diag.error("missing ‘]’", TROUBLE);
        }
    }
    match evaluate(&expr, shell) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => diag.error(e, TROUBLE),
    }
}

type Condition = Result<bool, String>;

fn quote(s: &[u8]) -> String {
    String::from_utf8(Style::Locale.quote_bytes(s)).expect("locale quoting escapes invalid bytes")
}

fn mtime(file: &Metadata) -> (i64, i64) {
    (file.mtime(), file.mtime_nsec())
}

/// Compare two files with `-ef`, `-nt`, or `-ot`.
pub fn file_pair(a: &[u8], op: &[u8], b: &[u8]) -> bool {
    let left = fs::metadata(OsStr::from_bytes(a)).ok();
    let right = fs::metadata(OsStr::from_bytes(b)).ok();
    match op {
        b"-ef" => left
            .zip(right)
            .is_some_and(|(x, y)| (x.dev(), x.ino()) == (y.dev(), y.ino())),
        b"-nt" => left.as_ref().map(mtime) > right.as_ref().map(mtime),
        b"-ot" => left.as_ref().map(mtime) < right.as_ref().map(mtime),
        _ => unreachable!(),
    }
}

/// Apply a unary operator such as `-f`. The error says why it cannot be.
pub fn unary(op: &[u8], arg: &[u8]) -> Condition {
    match op {
        b"-n" => return Ok(!arg.is_empty()),
        b"-z" => return Ok(arg.is_empty()),
        b"-h" | b"-L" => {
            return Ok(fs::symlink_metadata(OsStr::from_bytes(arg)).is_ok_and(|f| f.is_symlink()))
        }
        b"-r" => return Ok(bu_sys::check_access(arg, bu_sys::Access::READ).is_ok()),
        b"-w" => return Ok(bu_sys::check_access(arg, bu_sys::Access::WRITE).is_ok()),
        b"-x" => return Ok(bu_sys::check_access(arg, bu_sys::Access::EXECUTE).is_ok()),
        b"-t" => {
            let (negative, digits) = decimal(arg)?;
            let fd = if digits.is_empty() {
                Some(0)
            } else {
                digits.parse::<u32>().ok()
            };
            return Ok(!negative && fd.is_some_and(bu_sys::isatty_fd));
        }
        b"-b" | b"-c" | b"-d" | b"-e" | b"-f" | b"-g" | b"-G" | b"-k" | b"-N" | b"-O" | b"-p"
        | b"-s" | b"-S" | b"-u" => {}
        _ => return Err(format!("{}: unary operator expected", quote(op))),
    }
    let Ok(f) = fs::metadata(OsStr::from_bytes(arg)) else {
        return Ok(false);
    };
    Ok(match op {
        b"-b" => f.file_type().is_block_device(),
        b"-c" => f.file_type().is_char_device(),
        b"-d" => f.is_dir(),
        b"-e" => true,
        b"-f" => f.is_file(),
        b"-g" => f.mode() & 0o2000 != 0,
        b"-G" => f.gid() == bu_sys::effective_gid(),
        b"-k" => f.mode() & 0o1000 != 0,
        b"-N" => mtime(&f) > (f.atime(), f.atime_nsec()),
        b"-O" => f.uid() == bu_sys::user_ids().1,
        b"-p" => f.file_type().is_fifo(),
        b"-s" => f.len() != 0,
        b"-S" => f.file_type().is_socket(),
        b"-u" => f.mode() & 0o4000 != 0,
        _ => unreachable!(),
    })
}

// Compare signs and significant digits so integer size is limited only by argv.
fn decimal(input: &[u8]) -> Result<(bool, &str), String> {
    let s = std::str::from_utf8(input)
        .map_err(|_| format!("invalid integer {}", quote(input)))?
        .trim_ascii();
    let magnitude = s.strip_prefix(['+', '-']).unwrap_or(s);
    if magnitude.is_empty() || !magnitude.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("invalid integer {}", quote(input)));
    }
    let digits = magnitude.trim_start_matches('0');
    Ok((s.starts_with('-') && !digits.is_empty(), digits))
}

fn compare(a: &[u8], b: &[u8]) -> Result<Ordering, String> {
    let (neg_a, x) = decimal(a)?;
    let (neg_b, y) = decimal(b)?;
    let magnitude = (x.len(), x).cmp(&(y.len(), y));
    Ok(neg_b.cmp(&neg_a).then(if neg_a {
        magnitude.reverse()
    } else {
        magnitude
    }))
}

fn numeric(op: &[u8]) -> bool {
    matches!(op, b"-eq" | b"-ne" | b"-gt" | b"-ge" | b"-lt" | b"-le")
}

fn binary(op: &[u8]) -> bool {
    numeric(op)
        || matches!(
            op,
            b"=" | b"==" | b"!=" | b"<" | b">" | b"-ef" | b"-ot" | b"-nt"
        )
}

fn pair(a: &[u8], op: &[u8], b: &[u8]) -> Condition {
    Ok(match op {
        b"=" | b"==" => a == b,
        b"!=" => a != b,
        b"<" => a < b,
        b">" => a > b,
        b"-ef" | b"-ot" | b"-nt" => file_pair(a, op, b),
        b"-eq" => compare(a, b)?.is_eq(),
        b"-ne" => compare(a, b)?.is_ne(),
        b"-lt" => compare(a, b)?.is_lt(),
        b"-le" => compare(a, b)?.is_le(),
        b"-gt" => compare(a, b)?.is_gt(),
        b"-ge" => compare(a, b)?.is_ge(),
        _ => unreachable!(),
    })
}

/// Whether a word has the form of a unary operator.
fn operator(word: &[u8]) -> bool {
    word.len() == 2 && word[0] == b'-'
}

/// Whether there is such a unary operator.
fn known(word: &[u8]) -> bool {
    operator(word) && b"bcdefgGhkLnNOprsStuwxz".contains(&word[1])
}

fn evaluate(args: &[&[u8]], shell: bool) -> Condition {
    let Some(last) = args.last() else {
        return Ok(false);
    };
    let mut words = Words {
        left: args,
        last,
        shell,
    };
    let value = words.counted(args.len(), 0)?;
    if let Some(arg) = words.left.first() {
        return Err(format!("extra argument {}", quote(arg)));
    }
    Ok(value)
}

struct Words<'a> {
    left: &'a [&'a [u8]],
    /// The last word of all, which a message about a missing one names.
    last: &'a [u8],
    shell: bool,
}

impl<'a> Words<'a> {
    fn take(&mut self) -> Result<&'a [u8], String> {
        let Some((word, rest)) = self.left.split_first() else {
            return Err(self.missing());
        };
        self.left = rest;
        Ok(word)
    }

    fn missing(&self) -> String {
        format!("missing argument after {}", quote(self.last))
    }

    fn eat(&mut self, token: &[u8]) -> bool {
        self.left.first() == Some(&token) && self.take().is_ok()
    }

    /// Evaluate the next `count` words. POSIX reads up to four of them by their
    /// number, so that a word can look like an operator.
    fn counted(&mut self, count: usize, depth: usize) -> Condition {
        match self.left[..count] {
            [_] => Ok(!self.take()?.is_empty()),
            [b"!", _] | [b"!", _, _, _] => {
                self.take()?;
                Ok(!self.counted(count - 1, depth)?)
            }
            [op, _] if operator(op) => self.unary(),
            [_, _] => Err(self.missing()),
            [_, op, _] if binary(op) => {
                let left = self.take()?;
                self.comparison(left)
            }
            // A shell reads the words that these join as text.
            [left, op @ (b"-a" | b"-o"), right] if self.shell && count == self.left.len() => {
                self.left = &[];
                let (left, right) = (!left.is_empty(), !right.is_empty());
                Ok(if op == b"-a" {
                    left && right
                } else {
                    left || right
                })
            }
            [b"!", _, _] => {
                self.take()?;
                Ok(!self.counted(2, depth)?)
            }
            [b"(", .., b")"] if count <= 4 => {
                self.take()?;
                let value = self.counted(count - 2, depth)?;
                self.take()?;
                Ok(value)
            }
            [_, op, _] if !matches!(op, b"-a" | b"-o") => {
                Err(format!("{}: binary operator expected", quote(op)))
            }
            _ => self.expression(depth),
        }
    }

    // AND binds tighter than OR. Always parse both sides to detect syntax errors.
    fn expression(&mut self, depth: usize) -> Condition {
        let mut result = false;
        loop {
            let mut term = self.primary(depth)?;
            while self.eat(b"-a") {
                term &= self.primary(depth)?;
            }
            result |= term;
            if !self.eat(b"-o") {
                return Ok(result);
            }
        }
    }

    /// The operator and what follows it. -l before a word is for its length,
    /// which only the integer operators use. To a shell -l is a word like others.
    fn comparison(&mut self, left: &[u8]) -> Condition {
        let op = self.take()?;
        let length = !self.shell && self.left.len() > 1 && self.eat(b"-l");
        let right = self.take()?;
        if !length {
            pair(left, op, right)
        } else if numeric(op) {
            pair(left, op, right.len().to_string().as_bytes())
        } else {
            // The original then compares the operator itself, and so do we.
            no_length(op)?;
            pair(op, op, right)
        }
    }

    fn unary(&mut self) -> Condition {
        let op = self.take()?;
        // An operator that there is not is named even without its argument.
        let arg = self.take().or_else(|e| unary(op, b"0").and(Err(e)))?;
        unary(op, arg)
    }

    fn group(&mut self, depth: usize) -> Condition {
        if depth >= 256 {
            return Err("too many nested groups".into());
        }
        if self.left.is_empty() {
            return Err(self.missing());
        }
        let close = self.left[1..].iter().take(4).position(|word| word == b")");
        let value = match close {
            Some(1..) if self.shell => self.expression(depth + 1)?,
            Some(at) => self.counted(at + 1, depth + 1)?,
            None => self.expression(depth + 1)?,
        };
        if self.eat(b")") {
            return Ok(value);
        }
        Err(match self.left.first() {
            Some(word) => format!("‘)’ expected, found {}", quote(word)),
            None => "‘)’ expected".into(),
        })
    }

    fn primary(&mut self, depth: usize) -> Condition {
        let mut invert = false;
        while self.eat(b"!") {
            invert = !invert;
        }
        let value = match self.left {
            [b"(", ..] => {
                self.take()?;
                self.group(depth)?
            }
            [b"-l", _, op, _, ..] if !self.shell && binary(op) => {
                self.take()?;
                let left = self.take()?;
                if numeric(op) {
                    self.comparison(left.len().to_string().as_bytes())?
                } else {
                    no_length(op)?;
                    self.comparison(left)?
                }
            }
            [_, op, _, ..] if binary(op) => {
                let left = self.take()?;
                self.comparison(left)?
            }
            // To a shell a word that is no operator is text.
            [op, ..] if operator(op) && !(self.shell && !known(op)) => self.unary()?,
            _ => !self.take()?.is_empty(),
        };
        Ok(invert ^ value)
    }
}

/// -l gives a length to compare, not the name of a file.
fn no_length(op: &[u8]) -> Result<(), String> {
    match op {
        b"-ef" | b"-nt" | b"-ot" => Err(format!("{} does not accept -l", op.escape_ascii())),
        _ => Ok(()),
    }
}
