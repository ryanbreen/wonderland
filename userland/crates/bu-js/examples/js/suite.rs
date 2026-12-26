//! Running test262. Each test runs in a worker process, so that one that ends the process
//! costs only itself.
use super::{line, System};
use bu_js::{Limits, ObjId, Value, Vm};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fmt::Write as _,
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, ExitCode, Stdio},
    rc::Rc,
    sync::{mpsc, Mutex},
    time::Duration,
};

/// What is left out by choice, by the features that a test names.
const LEFT_OUT: &[(&str, &[&str])] = &[
    (
        "shared memory",
        &[
            "Atomics",
            "Atomics.pause",
            "Atomics.waitAsync",
            "SharedArrayBuffer",
        ],
    ),
    (
        "not in the edition of 2026",
        &[
            "Temporal",
            "ShadowRealm",
            "decorators",
            "source-phase-imports",
            "source-phase-imports-module-source",
            "import-defer",
            "export-defer",
            "import-text",
            "import-bytes",
            "immutable-arraybuffer",
            "nonextensible-applies-to-private",
            "await-dictionary",
            "error-stack-accessor",
            "Iterator.prototype.join",
            "iterator-chunking",
            "iterator-includes",
            "joint-iteration",
            "regexp-buffer-boundaries",
            "legacy-regexp",
            "explicit-resource-management",
            "canonical-tz",
        ],
    ),
    ("document.all of browsers", &["IsHTMLDDA"]),
    (
        "the caller of a sloppy function, which is not in the standard",
        &["caller"],
    ),
];

/// What the comment at the head of a test says.
#[derive(Default)]
struct Head {
    flags: Vec<String>,
    features: Vec<String>,
    includes: Vec<String>,
    /// The phase and the error that the test has to end with.
    negative: Option<(String, String)>,
}
impl Head {
    fn read(text: &str) -> Self {
        let mut head = Self::default();
        let Some((_, rest)) = text.split_once("/*---") else {
            return head;
        };
        let rest = rest.split_once("---*/").map_or(rest, |r| r.0);
        let (mut key, mut phase, mut kind) = ("", "", "");
        for line in rest.lines() {
            let word = line.trim();
            if !line.starts_with(' ') {
                key = line.split(':').next().unwrap_or("");
            }
            if key == "negative" {
                phase = word.strip_prefix("phase:").map_or(phase, str::trim);
                kind = word.strip_prefix("type:").map_or(kind, str::trim);
                continue;
            }
            let list = match key {
                "flags" => &mut head.flags,
                "features" => &mut head.features,
                "includes" => &mut head.includes,
                _ => continue,
            };
            let items = match word.strip_prefix("- ") {
                Some(item) => item,
                None => word.split_once('[').map_or("", |r| r.1),
            };
            let items = items.trim_end_matches(']').split(',').map(str::trim);
            list.extend(items.filter(|i| !i.is_empty()).map(str::to_owned));
        }
        if !phase.is_empty() {
            head.negative = Some((phase.into(), kind.into()));
        }
        head
    }
    fn is(&self, flag: &str) -> bool {
        self.flags.iter().any(|f| f == flag)
    }
}
/// The group that a test is left out with, if it is.
fn left_out(path: &str, head: &Head) -> Option<&'static str> {
    if path.starts_with("intl402/") {
        return Some("ECMA-402 beyond the core");
    }
    let names = |list: &[&str]| head.features.iter().any(|f| list.contains(&f.as_str()));
    LEFT_OUT.iter().find(|g| names(g.1)).map(|g| g.0)
}

// One test.

fn host_object(vm: &mut Vm) -> ObjId {
    let o = vm.new_object();
    let global = vm.global();
    vm.define(o, "global", Value::Obj(global));
    let f = vm.host_function("evalScript", 1, |vm, c| {
        let s = vm.to_string(c.arg(vm, 0))?;
        let text = vm.string(s);
        vm.run_script("script", text)
    });
    vm.define(o, "evalScript", Value::Obj(f));
    let f = vm.host_function("createRealm", 0, |vm, _| {
        let realm = vm.new_realm();
        let o = vm.in_realm(realm, host_object);
        Ok(Value::Obj(o))
    });
    vm.define(o, "createRealm", Value::Obj(f));
    let f = vm.host_function("detachArrayBuffer", 1, |vm, c| {
        if let Value::Obj(o) = c.arg(vm, 0) {
            vm.detach(o);
        }
        Ok(Value::Null)
    });
    vm.define(o, "detachArrayBuffer", Value::Obj(f));
    let f = vm.host_function("gc", 0, |vm, _| {
        vm.collect_soon();
        Ok(Value::Undefined)
    });
    vm.define(o, "gc", Value::Obj(f));
    vm.define(global, "$262", Value::Obj(o));
    o
}
/// The name of the constructor of what was thrown.
fn kind_of(vm: &mut Vm, e: Value) -> String {
    let Value::Obj(o) = e else {
        return String::new();
    };
    let name = vm.get_name(o, "constructor").and_then(|f| match f {
        Value::Obj(f) => vm.get_name(f, "name"),
        _ => Ok(Value::Undefined),
    });
    match name {
        Ok(Value::Str(s)) => vm.string(s),
        _ => String::new(),
    }
}
struct Harness {
    root: PathBuf,
    /// Collect at each safe point, to find a value that no root holds.
    collect: bool,
    files: RefCell<BTreeMap<String, Rc<str>>>,
}
impl Harness {
    fn file(&self, name: &str) -> Rc<str> {
        let mut files = self.files.borrow_mut();
        let text = files.entry(name.to_owned()).or_insert_with(|| {
            let path = self.root.join("harness").join(name);
            std::fs::read_to_string(path).unwrap_or_default().into()
        });
        text.clone()
    }
    fn run(&self, path: &str, text: &str, head: &Head, strict: bool) -> Result<(), String> {
        let limits = Limits {
            memory: 512 << 20,
            time: Some(Duration::from_secs(20)),
            ..Limits::default()
        };
        let mut vm = Vm::new(System::new(), limits);
        if self.collect {
            vm.collect_always();
        }
        let said = Rc::new(RefCell::new(String::new()));
        let out = said.clone();
        vm.global_function("print", 1, move |vm, c| {
            let text = line(vm, c)?;
            let _ = writeln!(out.borrow_mut(), "{text}");
            Ok(Value::Undefined)
        });
        host_object(&mut vm);
        let mut files = vec![];
        if !head.is("raw") {
            files.extend(["assert.js", "sta.js"]);
            if head.is("async") {
                files.push("doneprintHandle.js");
            }
            files.extend(head.includes.iter().map(String::as_str));
        }
        for name in files {
            if let Err(e) = vm.run_script(name, &*self.file(name)) {
                return Err(format!("{name}: {}", vm.describe(e)));
            }
        }
        let name = self.root.join("test").join(path);
        let name = name.to_string_lossy();
        let strict_text;
        let text = if strict {
            strict_text = format!("\"use strict\";\n{text}");
            &strict_text
        } else {
            text
        };
        let mut r = if head.is("module") {
            let r = vm.run_module(&name, text);
            r.and_then(|p| {
                vm.run_jobs()?;
                match vm.promise_result(p) {
                    Some(r) => r,
                    None => vm.type_error("the module never ends"),
                }
            })
        } else {
            vm.run_script(&name, text)
        };
        if r.is_ok() {
            r = vm.run_jobs().map(|()| Value::Undefined);
        }
        match (&head.negative, r) {
            (None, Err(e)) => return Err(vm.describe(e)),
            (Some((_, kind)), Err(e)) => {
                let found = kind_of(&mut vm, e);
                if found != *kind {
                    let what = vm.describe(e);
                    return Err(format!("expected {kind}, but not {found}: {what}"));
                }
            }
            (Some((phase, kind)), Ok(_)) => return Err(format!("no {kind} at {phase}")),
            (None, Ok(_)) => {}
        }
        if head.is("async") && !said.borrow().contains("Test262:AsyncTestComplete") {
            let said = said.borrow();
            return Err(match said.lines().next() {
                Some(line) => line.to_owned(),
                None => "the test never said that it is done".into(),
            });
        }
        Ok(())
    }
}

/// Run the tests whose names come in, and answer each with a line.
pub fn worker(args: &[String]) -> ExitCode {
    let root = PathBuf::from(args.first().map_or("", String::as_str));
    let harness = Harness {
        root,
        collect: args.get(1).is_some_and(|a| a == "--collect"),
        files: RefCell::default(),
    };
    for name in io::stdin().lines().map_while(Result::ok) {
        let (mode, path) = name.split_once(' ').unwrap_or(("", &name));
        let text = std::fs::read(harness.root.join("test").join(path)).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        let head = Head::read(&text);
        let r = harness.run(path, &text, &head, mode == "strict");
        let answer = match r {
            Ok(()) => "pass".into(),
            Err(why) => why.replace('\n', " | "),
        };
        if writeln!(io::stdout(), "{answer}").is_err() {
            break;
        }
    }
    ExitCode::SUCCESS
}

// All tests.

struct Worker {
    child: Child,
    input: ChildStdin,
    answers: mpsc::Receiver<String>,
}
impl Worker {
    fn new(root: &str, collect: bool) -> io::Result<Self> {
        let mut child = Command::new(std::env::current_exe()?)
            .args(["--worker", root])
            .args(collect.then_some("--collect"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(io::ErrorKind::BrokenPipe.into());
        };
        let (send, answers) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            input,
            answers,
        })
    }
    fn ask(&mut self, name: &str) -> Result<String, &'static str> {
        writeln!(self.input, "{name}").map_err(|_| "the worker is gone")?;
        match self.answers.recv_timeout(Duration::from_secs(60)) {
            Ok(answer) => Ok(answer),
            Err(mpsc::RecvTimeoutError::Timeout) => Err("the worker did not end"),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("the worker died"),
        }
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
/// The tests that one worker runs before a new one takes over.
const TURN: usize = 2000;

fn find(folder: &Path, root: &Path, out: &mut Vec<String>) {
    let Ok(list) = std::fs::read_dir(folder) else {
        // It is a file, or nothing.
        if folder.is_file() {
            let name = folder.strip_prefix(root).unwrap_or(folder);
            out.push(name.to_string_lossy().into_owned());
        }
        return;
    };
    for entry in list.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if path.is_dir() || name.ends_with(".js") && !name.contains("_FIXTURE") {
            find(&path, root, out);
        }
    }
}
/// `built-ins/Array`, or the first folder alone for what is not of the language or library.
fn part(path: &str) -> String {
    let mut names = path.split('/');
    let first = names.next().unwrap_or("");
    match (first, names.next()) {
        ("built-ins" | "language", Some(second)) if !second.ends_with(".js") => {
            format!("{first}/{second}")
        }
        _ => first.to_owned(),
    }
}
#[derive(Default)]
struct Count {
    passed: usize,
    all: usize,
}

/// `--test262 FOLDER [--jobs N] [--failures FILE] [--collect] [PATH...]`: the paths are
/// below `test`.
pub fn main(args: &[String]) -> ExitCode {
    let mut args = args.iter();
    let root = args.next().map_or("", String::as_str);
    let (mut jobs, mut file, mut collect, mut wanted) = (4, None, false, vec![]);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--jobs" => jobs = args.next().and_then(|n| n.parse().ok()).unwrap_or(jobs),
            "--failures" => file = args.next(),
            "--collect" => collect = true,
            path => wanted.push(path),
        }
    }
    if wanted.is_empty() {
        wanted.push("");
    }
    let base = Path::new(root).join("test");
    let mut paths = vec![];
    for path in wanted {
        let path = if path.is_empty() {
            base.clone()
        } else {
            base.join(path)
        };
        find(&path, &base, &mut paths);
    }
    paths.sort();
    let (mut tests, mut out) = (vec![], BTreeMap::<&str, usize>::new());
    for path in paths {
        let text = std::fs::read(base.join(&path)).unwrap_or_default();
        let head = Head::read(&String::from_utf8_lossy(&text));
        if let Some(group) = left_out(&path, &head) {
            *out.entry(group).or_default() += 1;
            continue;
        }
        let mut modes = vec!["sloppy", "strict"];
        if head.is("module") || head.is("raw") || head.is("noStrict") {
            modes.truncate(1);
        } else if head.is("onlyStrict") {
            modes.remove(0);
        }
        tests.push((path, modes));
    }
    let next = Mutex::new((tests.iter(), BTreeMap::<String, Count>::new(), vec![]));
    std::thread::scope(|s| {
        for _ in 0..jobs {
            s.spawn(|| {
                let mut worker = None;
                let mut turns = 0;
                loop {
                    let Some((path, modes)) = next.lock().ok().and_then(|mut n| n.0.next()) else {
                        break;
                    };
                    let mut failure = None;
                    for mode in modes {
                        turns += 1;
                        if turns % TURN == 0 {
                            worker = None;
                        }
                        if worker.is_none() {
                            worker = Worker::new(root, collect).ok();
                        }
                        let Some(w) = &mut worker else { continue };
                        let answer = w.ask(&format!("{mode} {path}"));
                        let why = match answer {
                            Ok(answer) if answer == "pass" => continue,
                            Ok(answer) => answer,
                            Err(why) => {
                                worker = None;
                                why.into()
                            }
                        };
                        failure = Some(format!("{path} ({mode}): {why}"));
                        break;
                    }
                    if let Ok(mut n) = next.lock() {
                        let count = n.1.entry(part(path)).or_default();
                        count.all += 1;
                        match failure {
                            Some(why) => n.2.push(why),
                            None => count.passed += 1,
                        }
                    }
                }
            });
        }
    });
    let (_, counts, mut failures) = match next.into_inner() {
        Ok(found) => found,
        Err(e) => e.into_inner(),
    };
    failures.sort();
    if let Some(file) = file {
        if let Err(e) = std::fs::write(file, failures.join("\n") + "\n") {
            let _ = writeln!(io::stderr(), "{file}: {e}");
        }
    }
    let mut text = String::new();
    let mut sums = BTreeMap::<&str, Count>::new();
    let share = |c: &Count| 100.0 * c.passed as f64 / c.all.max(1) as f64;
    for (name, count) in &counts {
        let _ = writeln!(
            text,
            "{name:40} {:6} of {:6}  {:6.2}%",
            count.passed,
            count.all,
            share(count)
        );
        for name in [name.split('/').next().unwrap_or(""), "all"] {
            let sum = sums.entry(name).or_default();
            sum.passed += count.passed;
            sum.all += count.all;
        }
    }
    let _ = writeln!(text);
    for (name, count) in &sums {
        let _ = writeln!(
            text,
            "{name:40} {:6} of {:6}  {:6.2}%",
            count.passed,
            count.all,
            share(count)
        );
    }
    for (name, count) in out {
        let _ = writeln!(text, "left out: {name}: {count}");
    }
    let _ = write!(io::stdout(), "{text}");
    ExitCode::SUCCESS
}
