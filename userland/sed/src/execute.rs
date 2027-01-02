use crate::{
    replace,
    script::{Action, Address, Instruction, Program},
    streams::{Input, Output, Record, SideFiles},
    Config,
};
use bu_bytes::{ByteSlice, ByteString};
use std::{
    io::{self, BufRead, BufReader, Write},
    os::unix::process::CommandExt,
    process::{Command, Stdio},
};

/// TEXT on one line of ASCII, as --debug shows it.
fn shown(text: &[u8]) -> String {
    let mut out = String::new();
    for &b in text {
        match b {
            b'\\' => out.push_str("\\\\"),
            7 => out.push_str("\\a"),
            9 => out.push_str("\\t"),
            b'\n' => out.push_str("\\n"),
            11 => out.push_str("\\v"),
            12 => out.push_str("\\f"),
            b'\r' => out.push_str("\\r"),
            b' '..=b'~' => out.push(char::from(b)),
            _ => out.push_str(&format!("\\o{b:03o}")),
        }
    }
    out
}

struct Patterns<'a> {
    program: &'a Program,
    last: Option<usize>,
}
impl<'a> Patterns<'a> {
    fn get(&mut self, id: Option<usize>) -> io::Result<&'a bu_regex::Regex> {
        self.last = id.or(self.last);
        let index = self.last.ok_or_else(|| {
            io::Error::other(crate::streams::FileFailure(
                [
                    &self.program.end,
                    b"no previous regular expression".as_slice(),
                ]
                .concat(),
                1,
            ))
        })?;
        Ok(&self.program.patterns[index])
    }
    fn matches(&mut self, a: &Address, input: &mut Input, text: &[u8]) -> io::Result<bool> {
        let n = input.line;
        Ok(match a {
            Address::Last => input.last()?,
            Address::Line(first, step) => {
                n == *first || (n > *first && *step != 0 && (n - first) % step == 0)
            }
            Address::Pattern(id) => self
                .get(*id)?
                .is_match_bytes(text)
                .map_err(io::Error::other)?,
            _ => false,
        })
    }
}
#[derive(Default, Clone)]
struct Range {
    active: Option<usize>,
    finished: bool,
}
impl Range {
    fn select(
        &mut self,
        cmd: &Instruction,
        input: &mut Input,
        text: &[u8],
        patterns: &mut Patterns,
    ) -> io::Result<bool> {
        let Some(start) = &cmd.start else {
            return Ok(!cmd.invert);
        };
        let Some(end) = &cmd.end else {
            return Ok(patterns.matches(start, input, text)? != cmd.invert);
        };
        let n = input.line;
        let numeric = matches!(start, Address::Line(_, 0));
        let continuing = self.active.is_some();
        if !continuing {
            let begins = match start {
                Address::Line(first, 0) => !self.finished && n >= *first,
                _ => patterns.matches(start, input, text)?,
            };
            if !begins {
                return Ok(cmd.invert);
            }
            self.active = Some(if matches!(start, Address::Line(0, 0)) {
                0
            } else {
                n
            });
            if matches!(end, Address::Pattern(_)) && self.active == Some(n) {
                return Ok(!cmd.invert);
            }
        }
        let first = self.active.unwrap();
        let stop = match end {
            Address::Line(line, 0) => n >= *line,
            Address::Relative(extra) => n - first >= *extra,
            // The end is known from the start, and n or N can go past it.
            Address::Multiple(step) => *step == 0 || n / step > first / step,
            _ => patterns.matches(end, input, text)?,
        };
        if stop {
            self.active = None;
            self.finished = numeric;
            // A fresh range includes its start even for 3,1. After n/N
            // we may have skipped the end, or even both numeric addresses.
            let skipped_start = matches!(start, Address::Line(line, 0) if n > *line);
            if (continuing || skipped_start) && matches!(end, Address::Line(line, 0) if n > *line) {
                return Ok(cmd.invert);
            }
        }
        Ok(!cmd.invert)
    }
}

fn shell(command: &ByteString) -> io::Result<Vec<u8>> {
    Ok(Command::new("/bin/sh")
        .arg0("sh")
        .arg("-c")
        .arg(command.as_os_str())
        .stderr(Stdio::inherit())
        .output()?
        .stdout)
}
fn evaluate(record: &mut Record, end: u8) -> io::Result<()> {
    let mut result = shell(&record.text)?;
    if result.last() == Some(&end) {
        result.pop();
    }
    record.text = ByteString(result);
    Ok(())
}

/// Where --debug writes: APART, which is standard output while a file is edited, or else OUT.
fn trace<'a>(
    apart: &'a mut Option<&mut dyn Write>,
    out: &'a mut Output<impl Write>,
) -> &'a mut dyn Write {
    match apart {
        Some(apart) => *apart,
        None => &mut out.dest,
    }
}

pub fn run(
    config: &Config,
    program: &Program,
    input: &mut Input,
    out: &mut Output<impl Write>,
    side: &mut SideFiles,
    mut apart: Option<&mut dyn Write>,
) -> io::Result<Option<u8>> {
    let mut ranges = vec![Range::default(); program.code.len()];
    let mut patterns = Patterns {
        program,
        last: None,
    };
    let mut hold = Record::new(ByteString::default());
    let mut queue = crate::streams::AppendQueue::default();
    let sep = config.sep;
    side.reset();
    let mut space = Record::new(ByteString::default());
    let mut scratch = ByteString::default();
    while input.read(&mut space)? {
        let mut pc = 0;
        let mut success = false;
        let mut replaced = false;
        let mut print = !config.quiet;
        let mut start = 0;
        let mut quit = None;
        let mut abrupt = false;
        // Measured: --debug names no end after a D that finds no newline.
        let mut ended = config.debug;
        if config.debug {
            let name = if input.name == b"-" {
                "'STDIN'".to_owned()
            } else {
                format!("'{}'", input.name.diagnostic())
            };
            writeln!(
                trace(&mut apart, out),
                "INPUT:   {name} line {}\nPATTERN: {}",
                input.line,
                shown(&space.text)
            )?;
        }
        while let Some(cmd) = program.code.get(pc) {
            let index = pc;
            pc += 1;
            let selected = ranges[index].select(cmd, input, &space.text[start..], &mut patterns)?;
            if config.debug {
                writeln!(trace(&mut apart, out), "COMMAND: {}", cmd.display)?
            }
            if !selected {
                if let Action::Jump('{', target) = cmd.action {
                    pc = target - 1
                }
                continue;
            }
            // D restarts the script on a suffix. Leave the bytes in place
            // through branches, addresses and prints until a mutation needs them.
            if start != 0
                && !matches!(
                    cmd.action,
                    Action::Jump(..) | Action::Simple('p' | 'P' | 'd' | 'D' | '}' | ':' | 'v')
                )
            {
                space.text.drain(..start);
                start = 0;
            }
            match &cmd.action {
                Action::Jump('{', _) | Action::Simple('}' | ':' | 'v') => continue,
                Action::Jump(kind, target) => {
                    if *kind == 'b' || (*kind == 't') == success {
                        pc = *target;
                    }
                    if *kind != 'b' {
                        success = false
                    }
                }
                Action::Replace(sub) => {
                    let debug = config.debug.then(|| trace(&mut apart, out));
                    if replace::apply(
                        sub,
                        patterns.get(sub.pattern)?,
                        &mut space.text,
                        &mut scratch,
                        config,
                        debug,
                    )? {
                        success = true;
                        replaced = true;
                        if sub.print {
                            out.print(&space, false)?
                        }
                        if sub.evaluate {
                            evaluate(&mut space, sep)?
                        }
                        if sub.after {
                            out.print(&space, false)?
                        }
                        if let Some(name) = &sub.write {
                            out.dest.flush()?;
                            trace(&mut apart, out).flush()?;
                            side.write(name, &space, false)?
                        }
                    }
                }
                Action::Map(map) => {
                    space.text = space
                        .text
                        .units()
                        .map(|c| map.get(&c).copied().unwrap_or(c))
                        .collect()
                }
                Action::MapBytes(map) => {
                    for b in space.text.iter_mut() {
                        *b = map[usize::from(*b)];
                    }
                }
                Action::Simple('d' | 'D') => {
                    if matches!(cmd.action, Action::Simple('D')) {
                        if let Some(i) = bu_regex::find_byte(&space.text[start..], sep) {
                            start += i + 1;
                            pc = 0;
                            if config.debug {
                                let text = shown(&space.text[start..]);
                                writeln!(trace(&mut apart, out), "PATTERN: {text}")?
                            }
                            continue;
                        }
                        ended = false;
                    }
                    print = false;
                    break;
                }
                Action::Simple(kind @ ('n' | 'N')) => {
                    if *kind == 'n' && print {
                        out.print(&space, false)?
                    }
                    // At EOF, N ends this cycle. Its auto-print precedes queued text.
                    if *kind == 'n' || !input.last()? {
                        queue.flush(out)?;
                    }
                    let more = !input.last()?
                        && if *kind == 'n' {
                            input.read(&mut space)?
                        } else {
                            input.append(&mut space)?
                        };
                    if !more {
                        if *kind == 'n'
                            || config.posix
                            || bu_bytes::var("POSIXLY_CORRECT").is_some()
                        {
                            print = false
                        }
                        break;
                    }
                    success = false;
                }
                Action::Simple(kind @ ('p' | 'P')) => {
                    out.print_slice(&space.text[start..], space.terminated, *kind == 'P')?
                }
                Action::Simple('h') => hold.copy(&space),
                Action::Simple('H') => hold.append(&space, sep),
                Action::Simple('g') => space.copy(&hold),
                Action::Simple('G') => space.append(&hold, sep),
                Action::Simple('x') => std::mem::swap(&mut hold, &mut space),
                Action::Simple('z') => space.text.clear(),
                Action::Simple('=') => out.print(
                    &Record::new(ByteString(input.line.to_string().into_bytes())),
                    false,
                )?,
                Action::Simple('F') => {
                    out.print(&Record::new(ByteString(input.name.to_vec())), false)?
                }
                Action::Number('l', width) => out.print(
                    &Record::new(ByteString(
                        replace::list(&space.text, width.unwrap_or(config.width), sep),
                    )),
                    false,
                )?,
                Action::Number(kind, status) => {
                    abrupt = *kind == 'Q';
                    if abrupt {
                        print = false;
                        queue = Default::default();
                    }
                    quit = Some(status.unwrap_or_default() as u8);
                    break;
                }
                // Even an empty write supplies a pending record separator.
                Action::Simple('a') => queue.empty = true,
                Action::Simple('i') => {}
                Action::Simple('c') => {
                    print = false;
                    break;
                }
                Action::Text('a', text) => {
                    queue.text.extend_from_slice(text);
                    queue.text.push(b'\n');
                }
                Action::Text('i', text) => {
                    out.raw(text)?;
                    out.raw(&[sep])?
                }
                Action::Text('c', text) => {
                    if ranges[index].active.is_none() {
                        out.raw(text)?;
                        out.raw(&[sep])?
                    }
                    print = false;
                    break;
                }
                Action::Before(name) => {
                    if let Ok(mut reader) = bu_io::input(name.as_os_str()) {
                        io::copy(&mut reader, &mut out.dest)?;
                    }
                }
                Action::Text(kind @ ('r' | 'R'), name) => {
                    if *kind == 'R' {
                        side.queue_line(name, sep, &mut queue.text)?;
                    } else {
                        queue.files.push((queue.text.len(), name));
                    }
                }
                Action::Text(kind @ ('w' | 'W'), name) => {
                    out.dest.flush()?;
                    trace(&mut apart, out).flush()?;
                    side.write(name, &space, *kind == 'W')?
                }
                Action::Text('e', command) => {
                    if command.is_empty() {
                        evaluate(&mut space, sep)?;
                        // The original keeps the missing end of the last line only for a
                        // text that s changed.
                        space.terminated |= !replaced;
                    } else {
                        let mut child = Command::new("/bin/sh")
                            .arg0("sh")
                            .arg("-c")
                            .arg(command.as_os_str())
                            .stdout(Stdio::piped())
                            .spawn()?;
                        let mut text = BufReader::new(child.stdout.take().unwrap());
                        // A line that was printed without its end gets it before more text.
                        let copied = text.fill_buf().map(|ready| !ready.is_empty());
                        let copied = copied.and_then(|some| match some {
                            true => out.begin().and_then(|()| io::copy(&mut text, &mut out.dest)),
                            false => Ok(0),
                        });
                        child.wait()?;
                        copied?;
                    }
                }
                _ => unreachable!("compiler emitted unsupported instruction"),
            }
            if config.debug {
                if matches!(
                    cmd.action,
                    Action::Map(_)
                        | Action::MapBytes(_)
                        | Action::Replace(_)
                        | Action::Simple('g' | 'G' | 'x' | 'z' | 'n' | 'N')
                ) {
                    writeln!(trace(&mut apart, out), "PATTERN: {}", shown(&space.text))?
                }
                if matches!(cmd.action, Action::Simple('h' | 'H' | 'x')) {
                    writeln!(trace(&mut apart, out), "HOLD:    {}", shown(&hold.text))?
                }
            }
        }
        if ended && quit.is_none() {
            writeln!(trace(&mut apart, out), "END-OF-CYCLE:")?
        }
        if print {
            out.print_slice(&space.text[start..], space.terminated, false)?
        }
        queue.flush(out)?;
        if quit.is_some() {
            // Here the last line gets the end that its file lacks.
            if !abrupt {
                out.begin()?;
            }
            return Ok(quit);
        }
    }
    Ok(None)
}
