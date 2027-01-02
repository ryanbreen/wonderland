//! `--run-tests`: a file of filters, each with an input and the results that it has to give.
use crate::input::{Form, Inputs};
use crate::machine::{Env, Machine};
use crate::modules::{self, Modules};
use crate::object::Object;
use crate::operate::Stop;
use crate::options::Options;
use crate::print::Style;
use crate::value::Value;
use crate::{compile, read, tell, utf8, Output, PIECE};
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader};

/// Which tests to run.
#[derive(Default)]
pub struct Trials {
    /// Without one, they come from standard input.
    pub file: Option<OsString>,
    pub skip: Option<usize>,
    pub take: Option<usize>,
}

struct Lines {
    /// Read as the tests need it: it can have no end.
    input: Box<dyn BufRead>,
    /// The number of the last one.
    number: usize,
    /// Why there are no more.
    fault: Option<io::Error>,
}

impl Lines {
    /// The next line, with its end.
    fn next(&mut self) -> Option<String> {
        let mut line = Vec::new();
        match self.input.read_until(b'\n', &mut line) {
            Ok(0) => return None,
            Ok(_) => {}
            Err(error) => {
                self.fault = Some(error);
                return None;
            }
        }
        self.number += 1;
        Some(utf8::lossy(&line).to_string())
    }

    /// The next filter, behind empty lines and comments.
    fn filter(&mut self) -> Option<String> {
        loop {
            let line = self.next()?;
            if !ends(&line) {
                return Some(bare(&line).into());
            }
        }
    }

    /// The next result of a test, unless the test ends here.
    fn result(&mut self) -> Option<String> {
        self.next().filter(|line| !ends(line))
    }

    fn skip_test(&mut self) {
        while self.result().is_some() {}
    }
}

fn bare(line: &str) -> &str {
    line.strip_suffix('\n').unwrap_or(line)
}

/// Whether a line ends a test: an empty one or a comment.
fn ends(line: &str) -> bool {
    let text = line.trim_start_matches([' ', '\t', '\r', '\n']);
    text.is_empty() || text.starts_with('#')
}

fn shown(value: &Value) -> String {
    let mut text = Vec::new();
    Style::default().write(&mut text, value);
    String::from_utf8_lossy(&text).into_owned()
}

/// Run the tests, and return the status.
pub fn run(options: &Options, trials: &Trials, stack: usize) -> u8 {
    let input: io::Result<Box<dyn BufRead>> = match &trials.file {
        Some(path) => std::fs::File::open(path).map(|file| Box::new(BufReader::new(file)) as _),
        None => bu_sys::stdin().map(|input| Box::new(BufReader::new(input)) as _),
    };
    let fault = |error: &io::Error| {
        bu_sys::eprintln!("fopen: {}", bu_sys::errno::reason(error));
        1
    };
    let input = match input {
        Ok(input) => input,
        Err(error) => return fault(&error),
    };
    let mut lines = Lines {
        input,
        number: 0,
        fault: None,
    };
    let mut output = Output {
        buffer: Vec::new(),
        each: false,
    };
    let (mut count, mut passed, mut malformed, mut skipped) = (0, 0, 0, 0);
    let (mut take, skip) = (trials.take, trials.skip.unwrap_or_default());
    let (mut must_fail, mut any_message) = (false, false);
    loop {
        if output.buffer.len() >= PIECE && output.flush().is_err() {
            return 2;
        }
        let Some(filter) = lines.filter() else { break };
        match &*filter {
            "%%FAIL" => must_fail = true,
            "%%FAIL IGNORE MSG" => (must_fail, any_message) = (true, true),
            _ => {
                let fails = std::mem::take(&mut must_fail);
                let any = std::mem::take(&mut any_message);
                if skipped < skip {
                    skipped += 1;
                    lines.skip_test();
                    continue;
                }
                if count == 0 && trials.skip.is_some() {
                    output.say(format_args!("Skipped {skipped} tests"));
                }
                if let Some(left) = &mut take {
                    if *left == 0 {
                        let limit = trials.take.unwrap_or_default();
                        output.say(format_args!(
                            "Hit the number of tests limit ({limit}), breaking"
                        ));
                        break;
                    }
                    *left -= 1;
                }
                count += 1;
                output.say(format_args!(
                    "Test #{}: '{filter}' at line number {}",
                    skipped + count,
                    lines.number
                ));
                let mut test = Test {
                    filter: &filter,
                    lines: &mut lines,
                    output: &mut output,
                };
                let (good, wrong) = match fails {
                    true => test.refused(options, any),
                    false => test.run(options, stack),
                };
                passed += usize::from(good);
                malformed += wrong;
            }
        }
    }
    if let Some(error) = &lines.fault {
        return output.flush().map_or(2, |()| fault(error));
    }
    output.say(format_args!(
        "{passed} of {count} tests passed ({malformed} malformed, {skipped} skipped)"
    ));
    let missing = skipped < skip;
    if missing {
        output.say(format_args!(
            "WARN: skipped past the end of file, exiting with status 2"
        ));
    }
    match output.flush() {
        Err(Stop::Exit(status)) => status,
        _ if missing => 2,
        _ => u8::from(passed != count),
    }
}

struct Test<'a> {
    filter: &'a str,
    lines: &'a mut Lines,
    output: &'a mut Output,
}

impl Test<'_> {
    fn tree(&self, options: &Options) -> std::result::Result<crate::tree::Tree, Vec<String>> {
        let here = std::env::current_dir().unwrap_or_default();
        let constants = compile::constants(&Object::default(), &Value::Null);
        let mut shared = compile::Shared::new(Modules::new(options.search.clone(), constants));
        modules::program(self.filter, &here, &mut shared)
    }

    /// A filter that must not compile, and its message. The results are whether the test passed,
    /// and how many faults the file has here.
    fn refused(&mut self, options: &Options, any: bool) -> (bool, usize) {
        let filter = self.filter;
        let tree = self.tree(options);
        let Some(wanted) = self.lines.next() else {
            return (false, 1);
        };
        let line = self.lines.number;
        let Err(mistakes) = tree else {
            self.output.say(format_args!(
                "*** Test program compiled that should not have at line {line}: {filter}"
            ));
            self.lines.skip_test();
            return (false, 1);
        };
        let message = mistakes
            .last()
            .and_then(|text| text.lines().next())
            .unwrap_or_default();
        if any || message == bare(&wanted) {
            return (true, 0);
        }
        self.output.say(format_args!(
            "*** Erroneous test program failed with wrong message ({message}) at line {line}: \
             {filter}"
        ));
        (false, 1)
    }

    fn run(&mut self, options: &Options, stack: usize) -> (bool, usize) {
        let filter = self.filter;
        let tree = match self.tree(options) {
            Ok(tree) => tree,
            Err(mistakes) => {
                tell(&mistakes);
                let line = self.lines.number;
                self.output.say(format_args!(
                    "*** Test program failed to compile at line {line}: {filter}"
                ));
                self.lines.skip_test();
                return (false, 1);
            }
        };
        let Some(text) = self.lines.next() else {
            return (false, 1);
        };
        let Ok(input) = read::parse(&text) else {
            let line = self.lines.number;
            self.output
                .say(format_args!("*** Input is invalid on line {line}: {text}"));
            return (false, 1);
        };
        let (mut good, mut wrong, mut over) = (true, 0, false);
        let here = Value::from(".".to_string());
        let nothing = vec!["/dev/null".into()];
        let inputs = Inputs::new(nothing, Form::Json, false, false, false);
        let search = options
            .search
            .iter()
            .cloned()
            .map(Value::from)
            .collect::<Vec<_>>()
            .into();
        let machine = Machine::new(inputs, search, here, Style::default(), stack);
        // An error of the filter ends its results, and no more.
        let _ = machine.run(tree, &Env::default(), input, (), &mut |value, ()| {
            let wanted = self.wanted(&mut wrong);
            let line = self.lines.number;
            match wanted {
                None => {
                    let value = shown(&value);
                    self.output.say(format_args!(
                        "*** Superfluous result: {value} for test at line number {line}, {filter}"
                    ));
                    (good, over) = (false, true);
                    return Err(Stop::Exit(0));
                }
                Some(wanted) if wanted != value => {
                    let (wanted, value) = (shown(&wanted), shown(&value));
                    self.output.say(format_args!(
                        "*** Expected {wanted}, but got {value} for test at line number {line}: \
                         {filter}"
                    ));
                    good = false;
                }
                Some(_) => {}
            }
            Ok(())
        });
        if !over && self.wanted(&mut wrong).is_some() {
            let line = self.lines.number;
            self.output.say(format_args!(
                "*** Insufficient results for test at line number {line}: {filter}"
            ));
            good = false;
        }
        (good, wrong)
    }

    /// The next result that the file has for this test. One that is not JSON counts in `wrong`.
    fn wanted(&mut self, wrong: &mut usize) -> Option<Value> {
        loop {
            let text = self.lines.result()?;
            if let Ok(value) = read::parse(&text) {
                return Some(value);
            }
            let line = self.lines.number;
            self.output.say(format_args!(
                "*** Expected result is invalid on line {line}: {text}"
            ));
            *wrong += 1;
        }
    }
}
