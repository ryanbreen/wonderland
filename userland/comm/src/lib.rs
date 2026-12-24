#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::process::ExitCode;
const HELP: &str = r#"Usage: comm [OPTION]... FILE1 FILE2
Compare two sorted inputs, one record at a time.
  -1  Hide left-only rows    -2  Hide right-only rows    -3  Hide matches
  --check-order  Stop at disorder    --nocheck-order  Trust input
  --output-delimiter=TEXT  Separate columns    --total  Append counts
  -z, --zero-terminated  Use NUL records
  --help  Show usage    --version  Show release
"#;
const OPTIONS: &[Spec] = &[
    Spec::new("left", Some('1'), Arg::Flag),
    Spec::new("right", Some('2'), Arg::Flag),
    Spec::new("common", Some('3'), Arg::Flag),
    Spec::new("check-order", None, Arg::Flag),
    Spec::new("nocheck-order", None, Arg::Flag),
    Spec::new("output-delimiter", None, Arg::Required),
    Spec::new("total", None, Arg::Flag),
    Spec::new("zero-terminated", Some('z'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
use bu_collate::Collation;
use std::cmp::Ordering;
use std::io::{self, BufRead, Write};

/// Read a row without the byte that ends it. False means that there is none.
fn next(input: &mut impl BufRead, term: u8, row: &mut Vec<u8>) -> io::Result<bool> {
    row.clear();
    if input.read_until(term, row)? == 0 {
        return Ok(false);
    }
    if row.last() == Some(&term) {
        row.pop();
    }
    Ok(true)
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("comm");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();

    let parsed = match bu_opt::getopt_long(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage(e, 1),
    };
    for o in &parsed.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    let [left, right] = parsed.operands.as_slice() else {
        return diag.usage(
            match parsed.operands.as_slice() {
                [] => "missing operand".to_owned(),
                [a] => format!(
                    "missing operand after ‘{}’",
                    a.to_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| bu_quote::diagnostic(a))
                ),
                [_, _, extra, ..] => format!(
                    "extra operand ‘{}’",
                    extra
                        .to_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| bu_quote::diagnostic(extra))
                ),
                _ => unreachable!(),
            },
            1,
        );
    };

    let mut show = [true; 3];
    let (mut total, mut term, mut check, mut delim) = (false, b'\n', None, None);
    for o in parsed.options {
        match o.name {
            "left" => show[0] = false,
            "right" => show[1] = false,
            "common" => show[2] = false,
            "total" => total = true,
            "zero-terminated" => term = 0,
            "check-order" | "nocheck-order" => check = Some(o.name == "check-order"),
            "output-delimiter" => {
                let s = o.value.unwrap().as_encoded_bytes();
                if delim.is_some_and(|d| d != s) {
                    return diag.error("multiple output delimiters specified", 1);
                }
                delim = Some(s)
            }
            _ => {}
        }
    }
    let sep = match delim {
        Some([]) => b"\0",
        Some(s) => s,
        None => b"\t",
    };
    let mut inputs = Vec::new();
    let second = usize::from(*left != "-" || *right != "-");
    for f in [left, right].into_iter().take(second + 1) {
        match bu_diag::input(f) {
            Ok(reader) => inputs.push(reader),
            Err(e) => return diag.error(e, 1),
        }
    }
    let collation = Collation::current();
    let mut warned = [false; 2];
    let result = bu_diag::stdout(|out| {
        let mut counts = [0usize; 3];
        // The row of each input, whether there is one, and the row after it.
        let mut rows = [Vec::new(), Vec::new()];
        let mut live = [false; 2];
        for i in 0..2 {
            live[i] = next(&mut inputs[i * second], term, &mut rows[i])?;
        }
        let mut after = [Vec::new(), Vec::new()];
        let mut unpaired = false;
        loop {
            let [a, b] = &rows;
            let (column, row) = match live {
                [false, false] => break,
                [true, false] => (0, a),
                [false, true] => (1, b),
                [true, true] => match collation.compare(a, b) {
                    Ordering::Less => (0, a),
                    Ordering::Greater => (1, b),
                    // Lines that a locale has as equal can have other bytes.
                    Ordering::Equal => (2, b),
                },
            };
            counts[column] += 1;
            unpaired |= column != 2;
            if show[column] {
                for _ in show[..column].iter().filter(|&&enabled| enabled) {
                    out.write_all(sep)?
                }
                out.write_all(row)?;
                out.write_all(&[term])?
            }
            for i in 0..2 {
                if column == 2 || column == i {
                    live[i] = next(&mut inputs[i * second], term, &mut after[i])?;
                }
            }
            unpaired |= column == 2 && live[0] != live[1];
            for i in 0..2 {
                if column != 2 && column != i {
                    continue;
                }
                if check.unwrap_or(unpaired)
                    && !warned[i]
                    && live[i]
                    && collation.compare(&rows[i], &after[i]).is_gt()
                {
                    diag.error(format!("file {} is not in sorted order", i + 1), 1);
                    warned[i] = true;
                    if check == Some(true) {
                        return Ok(());
                    }
                }
                std::mem::swap(&mut rows[i], &mut after[i]);
            }
        }
        if total {
            for count in counts {
                write!(out, "{count}")?;
                out.write_all(sep)?
            }
            out.write_all(b"total")?;
            out.write_all(&[term])?
        }
        Ok(())
    });
    let failed = warned.contains(&true);
    if failed && check.is_none() {
        diag.error("input is not in sorted order", 1);
    }
    diag.finish(result, u8::from(failed))
}
