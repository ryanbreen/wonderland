//! A small host for the engine, for tests: it runs a file, or test262, the test suite of the
//! standard. The README of the engine says how.
#[path = "js/suite.rs"]
mod suite;

use bu_js::{Host, Limits, Module, Value, Vm};
use std::{
    hash::{BuildHasher, Hasher},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    rc::Rc,
    time::{Duration, Instant, SystemTime},
};

/// The system, with UTC for the local time.
pub struct System(Instant);

impl System {
    pub fn new() -> Rc<Self> {
        Rc::new(Self(Instant::now()))
    }
}
impl Host for System {
    fn now(&self) -> f64 {
        let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        since.unwrap_or_default().as_millis() as f64
    }
    fn elapsed(&self) -> Duration {
        self.0.elapsed()
    }
    fn random(&self) -> u64 {
        // Each hasher of the standard library has keys of its own.
        std::hash::RandomState::new().build_hasher().finish()
    }
    fn module(&self, specifier: &str, from: &str, _kind: Option<&str>) -> Result<Module, String> {
        let mut path = PathBuf::new();
        for part in Path::new(from).with_file_name(specifier).components() {
            match part {
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir if path.file_name().is_some() => {
                    path.pop();
                }
                part => path.push(part),
            }
        }
        let text = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Module {
            name: path.to_string_lossy().into_owned(),
            text: text.into(),
        })
    }
}

/// `print`, which writes its arguments as a line.
pub fn line(vm: &mut Vm, c: &bu_js::Call) -> bu_js::Res<String> {
    let mut parts = vec![];
    for v in c.args(vm) {
        let s = vm.to_string(v)?;
        parts.push(vm.string(s));
    }
    Ok(parts.join(" "))
}
fn run(name: &str, text: &[u8], module: bool, limits: Limits) -> Result<(), String> {
    let mut vm = Vm::new(System::new(), limits);
    vm.global_function("print", 1, |vm, c| {
        let text = line(vm, c)?;
        let _ = writeln!(io::stdout(), "{text}");
        Ok(Value::Undefined)
    });
    let start = Instant::now();
    vm.global_function("clock", 0, move |_, _| {
        Ok(Value::Num(start.elapsed().as_secs_f64() * 1000.0))
    });
    vm.global_function("collect", 0, |vm, _| {
        vm.collect_always();
        Ok(Value::Undefined)
    });
    let text = String::from_utf8_lossy(text);
    let r = if module {
        vm.run_module(name, &*text).map(|_| ())
    } else {
        vm.run_script(name, &*text).map(|_| ())
    };
    let r = r.and_then(|()| vm.run_jobs());
    if let Err(e) = r {
        return Err(vm.describe(e));
    }
    match vm.unhandled_rejections().first() {
        Some(e) => Err(vm.describe(*e)),
        None => Ok(()),
    }
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1).collect::<Vec<_>>();
    let mut limits = Limits::default();
    if let Some(at) = args.iter().position(|a| a == "--time") {
        limits.time = args
            .get(at + 1)
            .and_then(|n| n.parse().ok())
            .map(Duration::from_millis);
        args.drain(at..(at + 2).min(args.len()));
    }
    let first = args.first().map_or("", String::as_str);
    let r = match first {
        "--test262" => return suite::main(&args[1..]),
        "--worker" => return suite::worker(&args[1..]),
        "" => {
            let mut text = vec![];
            let _ = io::stdin().read_to_end(&mut text);
            run("input", &text, false, limits)
        }
        "-e" => run(
            "line",
            args.get(1).map_or(&[], |a| a.as_bytes()),
            false,
            limits,
        ),
        file => match std::fs::read(file) {
            Ok(text) => run(file, &text, file.ends_with(".mjs"), limits),
            Err(e) => Err(format!("{file}: {e}")),
        },
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            let _ = writeln!(io::stderr(), "{why}");
            ExitCode::FAILURE
        }
    }
}
