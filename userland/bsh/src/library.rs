//! The functions that the shell gives JavaScript.
use crate::{
    lines,
    programs::{open_input, open_output, Broken, From, Order, Run, Stage, To},
    rules,
    session::{path, Shell},
    text::{from_js, shown, to_js, Bytes},
    traps::{trap_name, trap_number, Action},
    words::{self, Piece, Stop},
};
use bu_diag::file_error;
use bu_jobs::{limits, path::Found, umask};
use bu_js::{Call, ErrorKind, JsStr, Key, ObjId, Res, Value, Vm};
use bu_sys::{
    errno::ESRCH,
    signal::{self, signame, SIGCONT, SIGHUP, SIGTERM},
};
use std::{fs, io, rc::Rc};

/// The most values that a script can give a program.
const MOST: usize = 1 << 24;

// Values and bytes.

pub fn text(vm: &mut Vm, bytes: &[u8]) -> Value {
    vm.text(to_js(bytes))
}
pub fn optional(vm: &mut Vm, bytes: Option<Bytes>) -> Value {
    bytes.map_or(Value::Undefined, |own| text(vm, &own))
}
pub fn list(vm: &mut Vm, items: &[Bytes]) -> Value {
    let values = items.iter().map(|item| text(vm, item)).collect();
    vm.new_array(values).into()
}
fn fault<T>(vm: &mut Vm, message: impl std::fmt::Display) -> Res<T> {
    vm.throw(ErrorKind::Error, message)
}
/// An error of the system about a file.
fn denied<T>(vm: &mut Vm, name: &[u8], error: &io::Error) -> Res<T> {
    fault(vm, format!("{}: {}", shown(name), file_error(error)))
}
/// A string that the system takes, which has no NUL.
fn system_text(vm: &mut Vm, v: Value, what: &str) -> Res<Bytes> {
    let kind = match v {
        Value::Undefined => "undefined",
        Value::Null => "null",
        Value::Obj(_) | Value::Sym(_) => "an object",
        _ => {
            let bytes = from_js(&vm.to_str(v)?);
            if bytes.contains(&0) {
                return vm.type_error(format!("{what} contains NUL"));
            }
            return Ok(bytes);
        }
    };
    vm.type_error(format!("{what} is {kind}, and has to be a string"))
}
fn name_of(vm: &mut Vm, c: &Call, what: &str) -> Res<Bytes> {
    let v = c.arg(vm, 0);
    system_text(vm, v, what)
}
/// The elements of an array.
pub fn elements(vm: &mut Vm, v: Value) -> Res<Vec<Value>> {
    let Value::Obj(o) = v else {
        return Ok(Vec::new());
    };
    let len = vm.get_name(o, "length")?;
    let len = vm.to_number(len)? as usize;
    if len > MOST {
        return vm.range_error("the array is too long");
    }
    (0..len).map(|i| vm.get(o, Key::Idx(i as u32))).collect()
}
/// The arguments that a value stands for. An array gives one for each element.
pub fn arguments(vm: &mut Vm, v: Value, out: &mut Vec<Bytes>) -> Res<()> {
    if vm.is_list(v) {
        for v in elements(vm, v)? {
            // Only the outer one has elements of its own.
            out.push(system_text(vm, v, "argument")?);
        }
    } else {
        out.push(system_text(vm, v, "argument")?);
    }
    Ok(())
}
fn is_options(vm: &mut Vm, v: Value) -> bool {
    v.is_object()
        && !vm.is_list(v)
        && !vm.is_callable(v)
        && !vm.is_error(v)
        && vm.is_promise(v).is_none()
        && vm.bytes_of(v).is_none()
}
/// Text, or the bytes of an array.
fn content(vm: &mut Vm, v: Value) -> Res<Bytes> {
    if let Some(bytes) = vm.bytes_of(v) {
        return Ok(bytes);
    }
    match v {
        Value::Undefined | Value::Null => vm.type_error("there is no text to write"),
        Value::Obj(_) => vm.type_error("only text and bytes can be written: use JSON.stringify"),
        v => Ok(from_js(&vm.to_str(v)?)),
    }
}

// Programs.

const OPTIONS: [&str; 7] = [
    "input", "stdin", "stdout", "stderr", "cwd", "env", "encoding",
];

/// Read the object with options that a call ends with. The result says whether the script wants
/// bytes.
fn options(shell: &Shell, vm: &mut Vm, v: Value, order: &mut Order) -> Res<bool> {
    let Value::Obj(o) = v else {
        return Ok(false);
    };
    let usual = Value::Obj(vm.new_object());
    let usual = vm.property_names(usual);
    for name in vm.property_names(v) {
        if !usual.contains(&name) && !OPTIONS.contains(&&*name) {
            let known = OPTIONS.join(", ");
            return vm.type_error(format!("there is no option {name}: there are {known}"));
        }
    }
    let mut raw = false;
    for name in OPTIONS {
        let v = vm.get_name(o, name)?;
        if v.is_undefined() {
            continue;
        }
        match name {
            "input" => order.input = From::Text(content(vm, v)?),
            "stdin" => {
                let word = system_text(vm, v, "stdin")?;
                order.input = match &word[..] {
                    b"inherit" => From::Same,
                    b"ignore" => From::Null,
                    _ => From::File(word),
                };
            }
            "stdout" => order.output = place(vm, v, false)?,
            "stderr" => order.errors = place(vm, v, true)?,
            "cwd" => {
                let own = system_text(vm, v, "cwd")?;
                // Later it would look as if the program were not there.
                if let Err(error) = fs::read_dir(path(&own)) {
                    if !matches!(error.kind(), io::ErrorKind::PermissionDenied) {
                        return denied(vm, &own, &error);
                    }
                }
                order.directory = Some(own);
            }
            "env" => {
                let Value::Obj(env) = v else {
                    return vm.type_error("env has to be an object");
                };
                let mut changes = Vec::new();
                for name in vm.property_names(v) {
                    if usual.contains(&name) {
                        continue;
                    }
                    if name.is_empty() || name.contains(['=', '\0']) {
                        return vm.type_error(format!("'{name}' is no name of a variable"));
                    }
                    let value = vm.get_name(env, &name)?;
                    let value = if value.is_nullish() {
                        None
                    } else {
                        Some(system_text(vm, value, &name)?)
                    };
                    changes.push((from_js(&JsStr::from(&*name)), value));
                }
                order.variables = Some(shell.variables.borrow().changed(&changes));
            }
            _ => {
                raw = wants_bytes(vm, v)?;
            }
        }
    }
    Ok(raw)
}
fn wants_bytes(vm: &mut Vm, v: Value) -> Res<bool> {
    match &*vm.to_text(v)? {
        "bytes" => Ok(true),
        "utf8" | "utf-8" => Ok(false),
        _ => vm.type_error("encoding has to be \"utf8\" or \"bytes\""),
    }
}
/// Where output goes: `inherit`, `ignore`, `pipe`, or a file.
fn place(vm: &mut Vm, v: Value, errors: bool) -> Res<To> {
    if let Value::Obj(o) = v {
        if is_options(vm, v) {
            let file = vm.get_name(o, "file")?;
            let append = vm.get_name(o, "append")?;
            return Ok(To::File(system_text(vm, file, "file")?, vm.truthy(append)));
        }
    }
    let word = system_text(vm, v, if errors { "stderr" } else { "stdout" })?;
    Ok(match &word[..] {
        b"inherit" => To::Same,
        b"ignore" => To::Null,
        b"pipe" => To::Script,
        b"stdout" if errors => To::Output,
        _ => To::File(word, false),
    })
}

/// The parts of a template with a tag, if the call is one.
fn template(vm: &mut Vm, c: &Call) -> Res<Option<Vec<(Bytes, Option<Vec<Bytes>>)>>> {
    let first = c.arg(vm, 0);
    if !vm.is_list(first) {
        return Ok(None);
    }
    let Some(raw) = vm.peek(first, "raw").filter(|raw| vm.is_list(*raw)) else {
        return Ok(None);
    };
    let values = c.args(vm);
    let mut out = Vec::new();
    for (i, part) in elements(vm, raw)?.into_iter().enumerate() {
        let part = from_js(&vm.to_str(part)?);
        let value = match values.get(i + 1) {
            Some(v) => {
                let mut words = Vec::new();
                arguments(vm, *v, &mut words)?;
                Some(words)
            }
            None => None,
        };
        out.push((part, value));
    }
    Ok(Some(out))
}

/// The programs of a command line in a script, which is one pipeline.
fn stages(shell: &Shell, vm: &mut Vm, pieces: Vec<Piece>, typed: bool) -> Res<Vec<Stage>> {
    let alias = |name: &[u8]| shell.aliases.borrow().get(name).filter(|_| typed).cloned();
    let list = match words::parse(pieces, &alias) {
        Ok(list) => list,
        Err(Stop::Unfinished) => return vm.type_error("a quote is open, or a command is missing"),
        Err(Stop::Shell(sign)) => {
            return vm.type_error(format!(
                "'{sign}' has a meaning only to sh: quote it, or give the line to sh -c"
            ));
        }
        Err(Stop::Wrong(message)) => return vm.type_error(message),
    };
    let mut list = list.into_iter();
    let (Some(own), None) = (list.next(), list.next()) else {
        return vm.type_error("write one command, or some with '|' between them");
    };
    if own.background {
        return vm.type_error("'&' has no place here: a program runs on without await");
    }
    lines::stages(shell, own.commands).or_else(|message| fault(vm, message))
}

/// How the programs of a call start.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    Exec,
    Pipe,
    Run,
    Spawn,
}

fn order(shell: &Shell, vm: &mut Vm, c: &Call, how: Way) -> Res<(Order, bool)> {
    let mut own = c.args(vm);
    let mut last = None;
    let stages = if let Some(parts) = template(vm, c)? {
        let mut pieces = Vec::new();
        for (text, values) in &parts {
            pieces.push(Piece::Text(text));
            pieces.extend(values.clone().map(Piece::Values));
        }
        stages(shell, vm, pieces, false)?
    } else {
        last = own.last().copied().filter(|v| is_options(vm, *v));
        if last.is_some() {
            own.pop();
        }
        if own.is_empty() {
            return vm.type_error("there is no command");
        }
        if how == Way::Pipe {
            let mut out = Vec::new();
            let typed = shell.typed.get();
            for v in own {
                if vm.is_list(v) {
                    let mut words = Vec::new();
                    arguments(vm, v, &mut words)?;
                    out.push(Stage::new(words));
                } else {
                    let line = system_text(vm, v, "argument")?;
                    out.extend(stages(shell, vm, vec![Piece::Text(&line)], typed)?);
                }
            }
            out
        } else {
            let mut words = Vec::new();
            for v in own {
                arguments(vm, v, &mut words)?;
            }
            vec![Stage::new(words)]
        }
    };
    if stages.iter().any(|stage| stage.words.is_empty()) {
        return vm.type_error("there is no command");
    }
    let mut order = Order::new(stages);
    if matches!(how, Way::Exec | Way::Pipe) {
        (order.output, order.errors, order.front) = (To::Script, To::Script, false);
    }
    if how == Way::Spawn {
        (order.background, order.front) = (true, false);
        if !shell.control.get() {
            // Without job control it would take what is for the script.
            order.input = From::Null;
        }
    }
    let raw = match last {
        Some(v) => options(shell, vm, v, &mut order)?,
        None => false,
    };
    Ok((order, raw))
}

/// `exec`, and `pipe`: a promise that gives the result, and has it as soon as someone asks.
fn exec(shell: &Rc<Shell>, vm: &mut Vm, c: &Call, how: Way) -> Res {
    let (order, raw) = order(shell, vm, c, how)?;
    let run = match shell.start(order) {
        Ok(run) => run,
        Err(message) => return fault(vm, message),
    };
    run.raw.set(raw);
    let promise = vm.new_promise();
    *run.promise.borrow_mut() = Some(vm.keep(promise.into()));
    vm.define_visible(promise, "pid", run.pid.into());
    for name in ["exitCode", "stdout", "stderr", "signal"] {
        let (shell, run) = (shell.clone(), run.clone());
        vm.define_getter(promise, name, move |vm, _| {
            wait(&shell, vm, &run)?;
            let done = settle(&shell, vm, &run);
            vm.get_name(done, name)
        });
    }
    let (own, of) = (shell.clone(), run);
    let kill = vm.host_function("kill", 1, move |vm, c| {
        let v = c.arg(vm, 0);
        let number = signal_of(vm, v)?;
        let sent = own.with_job(&of, |job| !job.ended() && job.signal(number).is_ok());
        Ok((sent == Some(true)).into())
    });
    vm.define(promise, "kill", kill.into());
    Ok(promise.into())
}
/// Wait for programs in the middle of a script. A key can end the script then.
pub fn wait(shell: &Shell, vm: &mut Vm, run: &Run) -> Res<()> {
    match shell.wait_for(run) {
        Ok(()) => shell.run_traps(vm),
        Err(broken) => {
            shell.broken.set(Some(broken));
            vm.end()
        }
    }
}
/// Tell the script how programs ended, once they did. The result is what the promise gives.
pub fn settle(shell: &Shell, vm: &mut Vm, run: &Rc<Run>) -> ObjId {
    let own = vm.new_object();
    if !run.is_done() {
        return own;
    }
    let Some(handle) = run.promise.take() else {
        // Someone still has the function of a property, and the object has them all.
        return describe(vm, run, own);
    };
    describe(vm, run, own);
    if let Some(promise) = vm.is_promise(vm.kept(&handle)) {
        describe(vm, run, promise);
        vm.settle_promise(promise, Ok(own.into()));
    }
    vm.release(handle);
    // The next prompt tells of a job, and forgets it then.
    if run.number.get() == 0 {
        shell.forget(run);
    }
    own
}
fn describe(vm: &mut Vm, run: &Run, to: ObjId) -> ObjId {
    let ended = run.ended.borrow();
    let Some(ended) = &*ended else {
        return to;
    };
    vm.define_visible(to, "exitCode", ended.status.into());
    for (name, bytes) in ["stdout", "stderr"].into_iter().zip(&ended.texts) {
        let v = match run.raw.get() {
            true => vm.new_bytes(bytes.clone()).into(),
            false => text(vm, bytes),
        };
        vm.define_visible(to, name, v);
    }
    vm.define_visible(to, "pid", run.pid.into());
    let signal = match ended.signal {
        Some(name) => vm.text(name),
        None => Value::Undefined,
    };
    if ended.signal.is_some() || vm.is_promise(to.into()).is_some() {
        vm.define_visible(to, "signal", signal);
    }
    to
}

/// A signal by its name or its number, or the usual one.
fn signal_of(vm: &mut Vm, v: Value) -> Res<i32> {
    if v.is_undefined() {
        return Ok(SIGTERM);
    }
    let name = vm.to_text(v)?;
    match signal_number(&name) {
        Some(number) => Ok(number),
        None => vm.type_error(format!("there is no signal {name}")),
    }
}
pub fn signal_number(name: &str) -> Option<i32> {
    let number = name.parse().ok().filter(|n| (0..=64).contains(n));
    number.or_else(|| {
        (1..=64).find(|&n| {
            let own = signame(n);
            let short = own.strip_prefix("SIG").unwrap_or(own);
            own.eq_ignore_ascii_case(name) || short.eq_ignore_ascii_case(name)
        })
    })
}

/// What a value names for `kill` and `wait`.
enum Target {
    Run(Rc<Run>),
    /// Programs that are over, with their status. The system can have given their number to
    /// somebody else.
    Ended(i32),
    /// A process that this shell did not start.
    Process(i32),
}

/// The programs that a value names: a promise of `exec`, a job, or a process.
fn target(shell: &Shell, vm: &mut Vm, v: Value) -> Res<Target> {
    if let Some(run) = shell.run_of(vm, v) {
        return Ok(Target::Run(run));
    }
    let find = |pid: i32| {
        // A program that did not start has this number, and any pipeline can have one.
        if pid == 0 {
            return None;
        }
        let has = |run: &&Rc<Run>| shell.with_job(run, |job| job.has(pid)) == Some(true);
        let runs = shell.runs.borrow();
        let own = runs.iter().find(|run| run.pid == pid || has(run)).cloned();
        own.map(Target::Run)
            .or_else(|| shell.past_status(pid).map(Target::Ended))
    };
    if v.is_object() {
        if let Some(Value::Num(status)) = vm.peek(v, "exitCode") {
            return Ok(Target::Ended(status as i32));
        }
        // One of `jobs()` has the number of a program of this shell.
        let found = match vm.peek(v, "pid") {
            Some(Value::Num(pid)) => find(pid as i32),
            _ => None,
        };
        return found.map_or_else(|| vm.type_error("this is no program"), Ok);
    }
    let name = system_text(vm, v, "the program")?;
    if name.starts_with(b"%") {
        return match shell.find_job(&name) {
            Ok(run) => Ok(Target::Run(run)),
            Err(message) => fault(vm, message),
        };
    }
    let number = String::from_utf8_lossy(&name).parse::<i32>();
    let Ok(pid) = number else {
        return vm.type_error(format!("{} is no process and no job", shown(&name)));
    };
    Ok(find(pid).unwrap_or(Target::Process(pid)))
}

// Showing values.

/// The text of a value for `print`: a string as it is, and anything else as the prompt shows it.
fn printed(shell: &Shell, vm: &mut Vm, v: Value) -> Res<Bytes> {
    if let Value::Str(_) = v {
        return Ok(from_js(&vm.to_str(v)?));
    }
    let v = finished(shell, vm, v)?;
    Ok(from_js(&JsStr::from(&*vm.show(v))))
}
/// The result of programs, for a promise that has one.
pub fn finished(shell: &Shell, vm: &mut Vm, v: Value) -> Res {
    if let Some(run) = shell.run_of(vm, v) {
        wait(shell, vm, &run)?;
        return Ok(settle(shell, vm, &run).into());
    }
    Ok(match vm.is_promise(v).and_then(|p| vm.promise_result(p)) {
        // What `show` says of a promise is of no use for one that has the output of a program.
        Some(Ok(own)) if vm.peek(v, "exitCode").is_some() => own,
        _ => v,
    })
}
/// The text of the arguments of `console.log`, whose first can have places for the others.
fn formatted(shell: &Shell, vm: &mut Vm, values: &[Value]) -> Res<Bytes> {
    let mut rest = values.iter().copied().peekable();
    let mut out = Bytes::new();
    if let (Some(Value::Str(_)), true) = (values.first(), values.len() > 1) {
        let form = from_js(&vm.to_str(values[0])?);
        rest.next();
        let mut bytes = form.iter().copied().peekable();
        while let Some(b) = bytes.next() {
            let sign = bytes.peek().copied();
            let known = sign.is_some_and(|sign| b"sdifoOc".contains(&sign));
            if b == b'%' && sign == Some(b'%') {
                bytes.next();
                out.push(b'%');
            } else if b == b'%' && known && rest.peek().is_some() {
                bytes.next();
                let v = rest.next().unwrap_or(Value::Undefined);
                match sign {
                    Some(b'c') => {}
                    Some(b'd' | b'i' | b'f') => {
                        let n = match v {
                            Value::Obj(_) | Value::Sym(_) => f64::NAN,
                            v => vm.to_number(v)?,
                        };
                        let n = if sign == Some(b'i') { n.trunc() } else { n };
                        out.extend(vm.to_text(n.into())?.as_bytes());
                    }
                    Some(b's') => out.extend(printed(shell, vm, v)?),
                    _ => out.extend(from_js(&JsStr::from(&*vm.show(v)))),
                }
            } else {
                out.push(b);
            }
        }
        if rest.peek().is_some() {
            out.push(b' ');
        }
    }
    let mut first = true;
    for v in rest {
        if !std::mem::take(&mut first) {
            out.push(b' ');
        }
        out.extend(printed(shell, vm, v)?);
    }
    Ok(out)
}
/// Write a line, with the indent of `console.group`.
fn write_line(shell: &Shell, mut line: Bytes, errors: bool) {
    let indent = b" ".repeat(shell.indent.get());
    if !indent.is_empty() {
        let rows = line
            .split(|b| *b == b'\n')
            .map(|row| [&indent, row].concat());
        line = rows.collect::<Vec<_>>().join(&b'\n');
    }
    line.push(b'\n');
    if errors {
        shell.error_text(&line);
    } else {
        shell.write(&line);
    }
}

/// Add a function to an object.
fn method(
    shell: &Rc<Shell>,
    vm: &mut Vm,
    to: ObjId,
    name: &str,
    len: u8,
    f: impl Fn(&Shell, &mut Vm, &Call) -> Res + 'static,
) {
    let own = shell.clone();
    let f = vm.host_function(name, len, move |vm, c| f(&own, vm, c));
    vm.define(to, name, f.into());
}

/// Give the engine everything.
pub fn install(shell: &Rc<Shell>, vm: &mut Vm) {
    let before = vm.variable_names();
    programs(shell, vm);
    files(shell, vm);
    session(shell, vm);
    console(shell, vm);
    for name in vm.variable_names() {
        let known = match before.contains(&name) {
            true => &shell.language,
            false => &shell.given,
        };
        if let Some(v) = vm.variable(&name) {
            known.borrow_mut().insert(name, vm.keep(v));
        }
    }
    let own = shell.clone();
    vm.on_drop(move |vm, promise| {
        match own.run_of(vm, promise.into()) {
            // A command that nobody waits for is one that the next line follows.
            Some(run) => {
                wait(&own, vm, &run)?;
                settle(&own, vm, &run);
            }
            None => own.dropped.set(Some(promise)),
        }
        Ok(())
    });
}

fn programs(shell: &Rc<Shell>, vm: &mut Vm) {
    let global = vm.global();
    for (name, how) in [("exec", Way::Exec), ("pipe", Way::Pipe)] {
        let own = shell.clone();
        vm.global_function(name, 1, move |vm, c| exec(&own, vm, c, how));
    }
    method(shell, vm, global, "run", 1, |shell, vm, c| {
        let (order, _) = order(shell, vm, c, Way::Run)?;
        let run = shell.start(order).or_else(|message| fault(vm, message))?;
        wait(shell, vm, &run)?;
        shell.forget(&run);
        let status = run.ended.borrow().as_ref().map_or(1, |ended| ended.status);
        Ok(status.into())
    });
    method(shell, vm, global, "spawn", 1, |shell, vm, c| {
        let (order, _) = order(shell, vm, c, Way::Spawn)?;
        let run = shell.start(order).or_else(|message| fault(vm, message))?;
        shell.tell_of(&run);
        Ok(run.pid.into())
    });
    method(shell, vm, global, "kill", 2, |shell, vm, c| {
        let (v, name) = (c.arg(vm, 0), c.arg(vm, 1));
        let number = signal_of(vm, name)?;
        let sent = match target(shell, vm, v)? {
            // A script cannot always know that it is over.
            Target::Run(run) if shell.with_job(&run, |job| job.ended()) != Some(false) => Ok(()),
            Target::Run(run) => shell.signal(&run, number),
            Target::Ended(_) if v.is_object() => Ok(()),
            // The number 0 would stand for this shell, and for whoever started it.
            Target::Ended(_) | Target::Process(0) => Err(io::Error::from_raw_os_error(ESRCH)),
            Target::Process(pid) => signal::kill(pid, number),
        };
        match sent {
            Ok(()) => Ok(Value::Undefined),
            Err(error) => {
                let name = vm.show(v);
                fault(vm, format!("kill {name}: {}", file_error(&error)))
            }
        }
    });
    method(shell, vm, global, "wait", 1, |shell, vm, c| {
        let v = c.arg(vm, 0);
        let runs = if v.is_undefined() {
            let runs = shell.runs.borrow();
            runs.iter().filter(|run| run.background).cloned().collect()
        } else {
            match target(shell, vm, v)? {
                Target::Run(run) => vec![run],
                Target::Ended(status) => return Ok(status.into()),
                Target::Process(_) => {
                    return fault(vm, "wait: this is no program of this shell");
                }
            }
        };
        let mut status = 0;
        for run in runs {
            let signal = shell.wait_quietly(&run).or_else(|broken| {
                shell.broken.set(Some(broken));
                vm.end()
            })?;
            if let Some(signal) = signal {
                shell.run_traps(vm)?;
                return Ok((128 + signal).into());
            }
            status = shell.status_now(&run);
            if !run.is_done() {
                // It is stopped, and stays a job.
                continue;
            }
            if run.promise.borrow().is_some() {
                settle(shell, vm, &run);
            }
            shell.forget(&run);
        }
        Ok(status.into())
    });
    method(shell, vm, global, "jobs", 0, |shell, vm, _| {
        shell.look();
        let jobs = shell.jobs.borrow();
        let mut out = Vec::new();
        for job in &jobs.list {
            let own = vm.new_object();
            vm.define_visible(own, "number", job.number.into());
            // One that did not start has no number.
            let mut pids = job.processes.iter().map(|process| process.pid);
            let pid = pids.find(|pid| *pid != 0).unwrap_or(0);
            vm.define_visible(own, "pid", pid.into());
            let state = vm.text(job.shown_state().text());
            vm.define_visible(own, "state", state);
            let command = text(vm, &job.text);
            vm.define_visible(own, "command", command);
            out.push(own.into());
        }
        Ok(vm.new_array(out).into())
    });
    for (name, front) in [("fg", true), ("bg", false)] {
        method(shell, vm, global, name, 1, move |shell, vm, c| {
            let v = c.arg(vm, 0);
            let id = match v {
                Value::Undefined => b"%+".to_vec(),
                v => {
                    let id = system_text(vm, v, "the job")?;
                    let number = !id.is_empty() && id.iter().all(u8::is_ascii_digit);
                    if number {
                        [&b"%"[..], &id].concat()
                    } else {
                        id
                    }
                }
            };
            let run = shell.find_job(&id).or_else(|message| fault(vm, message))?;
            match shell.go_on(&run, front) {
                Ok(status) => {
                    if front && run.promise.borrow().is_some() {
                        settle(shell, vm, &run);
                    }
                    Ok(status.map_or(Value::Undefined, Value::from))
                }
                Err(broken) => {
                    shell.broken.set(Some(broken));
                    vm.end()
                }
            }
        });
    }
    method(shell, vm, global, "which", 1, |shell, vm, c| {
        let name = name_of(vm, c, "the name")?;
        Ok(match shell.find_program(&name) {
            Found::Path(own) if bu_jobs::path::is_executable(&own) => text(vm, &own),
            _ => Value::Null,
        })
    });
    method(shell, vm, global, "exit", 1, |shell, vm, c| {
        let v = c.arg(vm, 0);
        let status = match v {
            Value::Undefined => shell.status.get(),
            v => {
                let n = vm.to_number(v)?;
                if !n.is_finite() {
                    return vm.type_error("the exit status has to be a number");
                }
                n.rem_euclid(256.0) as i32
            }
        };
        shell.leaving.set(Some(status));
        vm.end()
    });
}

fn files(shell: &Rc<Shell>, vm: &mut Vm) {
    let global = vm.global();
    method(shell, vm, global, "readFile", 1, |_, vm, c| {
        let name = name_of(vm, c, "the name of the file")?;
        let how = c.arg(vm, 1);
        let how = match how {
            Value::Obj(o) => vm.get_name(o, "encoding")?,
            how => how,
        };
        let raw = !how.is_undefined() && wants_bytes(vm, how)?;
        let read = open_input(&name).and_then(|file| {
            let mut bytes = Bytes::new();
            io::Read::read_to_end(&mut fs::File::from(file), &mut bytes)?;
            Ok(bytes)
        });
        match read {
            Ok(bytes) if raw => Ok(vm.new_bytes(bytes).into()),
            Ok(bytes) => Ok(text(vm, &bytes)),
            Err(error) => denied(vm, &name, &error),
        }
    });
    for (name, append) in [("writeFile", false), ("appendFile", true)] {
        method(shell, vm, global, name, 2, move |_, vm, c| {
            let name = name_of(vm, c, "the name of the file")?;
            let v = c.arg(vm, 1);
            let bytes = content(vm, v)?;
            let written = open_output(&name, append)
                .and_then(|file| io::Write::write_all(&mut fs::File::from(file), &bytes));
            match written {
                Ok(()) => Ok(Value::Undefined),
                Err(error) => denied(vm, &name, &error),
            }
        });
    }
    method(shell, vm, global, "glob", 1, |shell, vm, c| {
        let pattern = name_of(vm, c, "the pattern")?;
        let mut own = bu_glob::Text::default();
        let home = pattern
            .strip_prefix(b"~/")
            .and_then(|rest| Some((shell.home(b"")?, rest)));
        match home {
            Some((home, rest)) => {
                own.add(&home, true);
                own.add(b"/", true);
                own.add(rest, false);
            }
            None => own.add(&pattern, false),
        }
        if !bu_glob::is_active(own.bytes(), own.flags(), false) {
            // A name without a pattern is there or not.
            let found = path(own.bytes()).symlink_metadata().is_ok();
            let names = found.then(|| own.bytes().to_vec());
            return Ok(list(vm, names.as_slice()));
        }
        let found = shell.paths(&own);
        Ok(list(vm, &found))
    });
    method(shell, vm, global, "cd", 1, |shell, vm, c| {
        let v = c.arg(vm, 0);
        let to = match v {
            Value::Undefined => None,
            v => Some(system_text(vm, v, "the directory")?),
        };
        match shell.go_to(to.as_deref()) {
            Ok(_) => Ok(Value::Undefined),
            Err(message) => fault(vm, format!("cd: {message}")),
        }
    });
    method(shell, vm, global, "pwd", 0, |shell, vm, _| {
        let own = shell.directory.borrow().clone();
        Ok(text(vm, &own))
    });
    method(shell, vm, global, "source", 1, |shell, vm, c| {
        let name = name_of(vm, c, "the name of the file")?;
        let bytes = match fs::read(path(&name)) {
            Ok(bytes) => bytes,
            Err(error) => return denied(vm, &name, &error),
        };
        shell.remember_place(&name);
        let typed = shell.typed.replace(false);
        let ran = vm.start(&shown(&name), script(&bytes), true);
        shell.typed.set(typed);
        Ok(match ran? {
            bu_js::Ran::Done(v) => v,
            bu_js::Ran::Waits(promise) => promise.into(),
        })
    });
}
/// The text of a script, whose first line can name the program that runs it.
pub fn script(bytes: &[u8]) -> JsStr {
    match bytes.starts_with(b"#!") {
        true => to_js(&[b"//", bytes].concat()),
        false => to_js(bytes),
    }
}

fn session(shell: &Rc<Shell>, vm: &mut Vm) {
    let global = vm.global();
    method(shell, vm, global, "env", 2, |shell, vm, c| {
        if c.argc == 0 {
            let own = vm.new_object();
            for (name, value) in shell.variables.borrow().iter() {
                let value = text(vm, value);
                vm.define_visible(own, &String::from_utf8_lossy(name), value);
            }
            return Ok(own.into());
        }
        let name = name_of(vm, c, "the name of the variable")?;
        if c.argc == 1 {
            let value = shell.variable(&name);
            return Ok(optional(vm, value));
        }
        if name.is_empty() || name.contains(&b'=') {
            return vm.type_error(format!("'{}' is no name of a variable", shown(&name)));
        }
        let v = c.arg(vm, 1);
        let value = match v {
            Value::Undefined | Value::Null => None,
            v => Some(system_text(vm, v, "the value")?),
        };
        shell.variables.borrow_mut().set(&name, value.as_deref());
        Ok(Value::Undefined)
    });
    method(shell, vm, global, "alias", 2, |shell, vm, c| {
        if c.argc == 0 {
            let own = vm.new_object();
            for (name, value) in &*shell.aliases.borrow() {
                let value = text(vm, value);
                vm.define_visible(own, &String::from_utf8_lossy(name), value);
            }
            return Ok(own.into());
        }
        let name = name_of(vm, c, "the name")?;
        if c.argc == 1 {
            let value = shell.aliases.borrow().get(&name).cloned();
            return Ok(optional(vm, value));
        }
        let v = c.arg(vm, 1);
        let value = system_text(vm, v, "the command")?;
        match shell.set_alias(&name, value) {
            Ok(()) => Ok(Value::Undefined),
            Err(message) => vm.type_error(message),
        }
    });
    method(shell, vm, global, "unalias", 1, |shell, vm, c| {
        let name = name_of(vm, c, "the name")?;
        let was = shell.aliases.borrow_mut().remove(&name);
        Ok(was.is_some().into())
    });
    for name in ["complete", "compgen", "compopt", "bind"] {
        method(shell, vm, global, name, 1, move |shell, vm, c| {
            let args = c.args(vm);
            rules::function(shell, vm, name, args)
        });
    }
    method(shell, vm, global, "umask", 1, |_, vm, c| {
        let v = c.arg(vm, 0);
        let mode = match v {
            Value::Undefined => {
                let mask = format!("{:04o}", umask::current());
                return Ok(vm.text(&*mask));
            }
            Value::Num(n) if n.fract() == 0.0 && (0.0..=511.0).contains(&n) => {
                format!("{:o}", n as u32).into()
            }
            Value::Num(_) => return vm.range_error("the mask has to be from 0 to 0o777"),
            v => system_text(vm, v, "the mask")?,
        };
        match umask::set(&mode) {
            Ok(()) => Ok(Value::Undefined),
            Err(message) => vm.type_error(format!("umask: {}", shown(&message))),
        }
    });
    method(shell, vm, global, "ulimit", 2, |_, vm, c| {
        let mut words = Vec::new();
        for v in c.args(vm) {
            words.push(match v {
                Value::Num(n) if n == f64::INFINITY => b"unlimited".to_vec(),
                v => system_text(vm, v, "argument")?,
            });
        }
        let told = match limits::ulimit(&words, lines::BLOCK, &lines::Own) {
            Ok(told) => told,
            Err(refused) => return fault(vm, format!("ulimit: {}", lines::why_refused(&refused))),
        };
        Ok(match told.trim_end() {
            "" => Value::Undefined,
            "unlimited" => f64::INFINITY.into(),
            told => match told.parse::<f64>() {
                Ok(n) => n.into(),
                Err(_) => vm.text(told),
            },
        })
    });
    method(shell, vm, global, "trap", 2, |shell, vm, c| {
        let value = |vm: &mut Vm, action: Option<Rc<Action>>| match action.as_deref() {
            None => Value::Undefined,
            Some(Action::Call(handle)) => vm.kept(handle),
            Some(action) => {
                let line = shell.action_text(vm, action);
                text(vm, &line)
            }
        };
        if c.argc == 0 {
            let own = vm.new_object();
            for number in shell.trapped() {
                let v = value(vm, shell.trap(number));
                vm.define_visible(own, trap_name(number), v);
            }
            return Ok(own.into());
        }
        let v = c.arg(vm, 0);
        let name = vm.to_text(v)?;
        let Some(number) = trap_number(&name) else {
            return vm.type_error(format!("there is no signal {name}"));
        };
        if c.argc == 1 {
            return Ok(value(vm, shell.trap(number)));
        }
        let action = match c.arg(vm, 1) {
            Value::Undefined | Value::Null => None,
            v if vm.is_callable(v) => Some(Action::Call(vm.keep(v))),
            v => {
                let line = system_text(vm, v, "the action")?;
                Some(match line.is_empty() {
                    true => Action::Ignore,
                    false => Action::Line(line),
                })
            }
        };
        match shell.set_trap(vm, number, action) {
            Ok(()) => Ok(Value::Undefined),
            Err(message) => fault(vm, format!("trap: {message}")),
        }
    });
    let past = vm.new_object();
    vm.define(global, "history", past.into());
    let own = shell.clone();
    vm.define_getter(past, "length", move |_, _| {
        Ok(own.history.borrow().len().into())
    });
    method(shell, vm, past, "get", 1, |shell, vm, c| {
        let v = c.arg(vm, 0);
        let at = vm.to_number(v)?.trunc();
        let past = shell.history.borrow();
        let at = if at < 0.0 { at + past.len() as f64 } else { at };
        let found = (at >= 0.0).then(|| past.text(at as usize)).flatten();
        Ok(optional(vm, found.map(<[u8]>::to_vec)))
    });
    method(shell, vm, past, "entries", 0, |shell, vm, _| {
        let all: Vec<_> = shell
            .history
            .borrow()
            .iter()
            .map(|own| own.text.clone())
            .collect();
        Ok(list(vm, &all))
    });
    method(shell, vm, past, "search", 1, |shell, vm, c| {
        let part = name_of(vm, c, "the text")?;
        let past = shell.history.borrow();
        let has = |own: &[u8]| part.is_empty() || own.windows(part.len()).any(|w| w == part);
        let all = past.iter().rev().filter(|own| has(&own.text));
        let all: Vec<_> = all.map(|own| own.text.clone()).collect();
        Ok(list(vm, &all))
    });
    method(shell, vm, past, "clear", 0, |shell, vm, _| {
        match shell.clear_history() {
            Ok(()) => Ok(Value::Undefined),
            Err(message) => fault(vm, message),
        }
    });
    for (name, again) in [("setTimeout", false), ("setInterval", true)] {
        method(shell, vm, global, name, 2, move |shell, vm, c| {
            shell.set_timer(vm, c, again)
        });
    }
    for name in ["clearTimeout", "clearInterval"] {
        method(shell, vm, global, name, 1, |shell, vm, c| {
            shell.clear_timer(vm, c)
        });
    }
}

fn console(shell: &Rc<Shell>, vm: &mut Vm) {
    let global = vm.global();
    method(shell, vm, global, "print", 0, |shell, vm, c| {
        let mut out = Vec::new();
        for v in c.args(vm) {
            out.push(printed(shell, vm, v)?);
        }
        let mut line = out.join(&b' ');
        line.push(b'\n');
        shell.write(&line);
        Ok(Value::Undefined)
    });
    let own = vm.new_object();
    vm.define(global, "console", own.into());
    for (name, errors) in [
        ("log", false),
        ("info", false),
        ("debug", false),
        ("error", true),
        ("warn", true),
        ("trace", true),
    ] {
        method(shell, vm, own, name, 0, move |shell, vm, c| {
            let args = c.args(vm);
            let mut line = formatted(shell, vm, &args)?;
            if name == "trace" {
                let error = vm.error(ErrorKind::Error, "");
                let calls = vm.describe(error);
                let calls = calls.split_once('\n').map_or("", |(_, calls)| calls);
                line = [b"Trace: ", &line[..], b"\n", calls.as_bytes()].concat();
            }
            write_line(shell, line, errors);
            Ok(Value::Undefined)
        });
    }
    method(shell, vm, own, "dir", 1, |shell, vm, c| {
        let v = c.arg(vm, 0);
        write_line(shell, from_js(&JsStr::from(&*vm.show(v))), false);
        Ok(Value::Undefined)
    });
    method(shell, vm, own, "assert", 1, |shell, vm, c| {
        let args = c.args(vm);
        if !args.first().is_some_and(|v| vm.truthy(*v)) {
            let rest = formatted(shell, vm, args.get(1..).unwrap_or_default())?;
            let sign: &[u8] = if rest.is_empty() { b"" } else { b": " };
            write_line(shell, [b"Assertion failed", sign, &rest].concat(), true);
        }
        Ok(Value::Undefined)
    });
    method(shell, vm, own, "group", 0, |shell, vm, c| {
        let args = c.args(vm);
        if !args.is_empty() {
            write_line(shell, formatted(shell, vm, &args)?, false);
        }
        shell.indent.set(shell.indent.get() + 2);
        Ok(Value::Undefined)
    });
    method(shell, vm, own, "groupEnd", 0, |shell, _, _| {
        shell.indent.set(shell.indent.get().saturating_sub(2));
        Ok(Value::Undefined)
    });
    let label = |vm: &mut Vm, c: &Call| -> Res<String> {
        let v = c.arg(vm, 0);
        if v.is_undefined() {
            return Ok("default".into());
        }
        vm.to_text(v)
    };
    method(shell, vm, own, "count", 0, move |shell, vm, c| {
        let name = label(vm, c)?;
        let mut counts = shell.counts.borrow_mut();
        let count = counts.entry(name.clone()).or_default();
        *count += 1;
        write_line(shell, format!("{name}: {count}").into(), false);
        Ok(Value::Undefined)
    });
    method(shell, vm, own, "countReset", 0, move |shell, vm, c| {
        let name = label(vm, c)?;
        shell.counts.borrow_mut().remove(&name);
        Ok(Value::Undefined)
    });
    method(shell, vm, own, "time", 0, move |shell, vm, c| {
        let name = label(vm, c)?;
        shell
            .clocks
            .borrow_mut()
            .insert(name, std::time::Instant::now());
        Ok(Value::Undefined)
    });
    for (name, ends) in [("timeLog", false), ("timeEnd", true)] {
        method(shell, vm, own, name, 0, move |shell, vm, c| {
            let name = label(vm, c)?;
            let begun = shell.clocks.borrow().get(&name).copied();
            let Some(begun) = begun else {
                write_line(shell, format!("there is no timer {name}").into(), true);
                return Ok(Value::Undefined);
            };
            let time = begun.elapsed().as_secs_f64() * 1000.0;
            write_line(shell, format!("{name}: {time:.3}ms").into(), false);
            if ends {
                shell.clocks.borrow_mut().remove(&name);
            }
            Ok(Value::Undefined)
        });
    }
}

/// Give a script its arguments.
pub fn give_arguments(vm: &mut Vm, args: &[Bytes]) {
    let all = list(vm, args);
    let global = vm.global();
    vm.define(global, "args", all);
}

impl Shell {
    /// Say what is wrong, with the place, for an error that no code took.
    pub fn report(&self, vm: &mut Vm, error: Value) {
        self.complain(&lines::message(vm, error));
    }
    /// Go to a directory by the argument of `cd`. The result is whether the user has to be told
    /// where that is.
    pub fn go_to(&self, to: Option<&[u8]>) -> Result<bool, String> {
        let (to, told) = match to {
            None => (self.home(b"").ok_or("there is no home directory")?, false),
            Some(b"-") => {
                let before = self.before.borrow().clone();
                (before.ok_or("there is no directory before this one")?, true)
            }
            Some(to) => (to.to_vec(), false),
        };
        // A script can say it as at the prompt.
        let full = match to.strip_prefix(b"~") {
            Some(rest) if rest.is_empty() || rest.starts_with(b"/") => {
                let home = self.home(b"").unwrap_or_default();
                [&home[..], rest].concat()
            }
            _ => to.clone(),
        };
        match self.change_directory(&full) {
            Ok(()) => Ok(told),
            Err(error) => Err(format!("{}: {}", shown(&to), file_error(&error))),
        }
    }
    pub fn set_alias(&self, name: &[u8], value: Bytes) -> Result<(), String> {
        let known = |b: &u8| b.is_ascii_alphanumeric() || b"_-+".contains(b);
        let starts = name.first().is_some_and(u8::is_ascii_alphabetic);
        if !starts || !name.iter().all(known) {
            return Err(format!("'{}' cannot be the name of an alias", shown(name)));
        }
        self.aliases.borrow_mut().insert(name.to_vec(), value);
        Ok(())
    }
    /// The status that goes with what a key did.
    pub fn broken_status(broken: Broken) -> i32 {
        match broken {
            Broken::Interrupted => 130,
            Broken::Stopped => 148,
        }
    }
    /// Send a signal to programs, and let stopped ones have it.
    pub fn signal(&self, run: &Run, number: i32) -> io::Result<()> {
        let sent = self.with_job(run, |job| {
            if job.ended() {
                // Its number, and that of its group, can be somebody else's.
                return Err(io::Error::from_raw_os_error(ESRCH));
            }
            job.signal(number)?;
            if number == SIGCONT {
                job.resumed(None);
            } else if matches!(job.state(), bu_jobs::State::Stopped(_))
                && [SIGTERM, SIGHUP].contains(&number)
            {
                // It cannot end while it is stopped.
                job.resume()?;
            }
            Ok(())
        });
        sent.unwrap_or(Ok(()))
    }
}
