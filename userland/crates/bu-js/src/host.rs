//! What the engine needs from the system. It asks for nothing else, and opens no file itself.
use std::{rc::Rc, time::Duration};

pub trait Host {
    /// Milliseconds since the start of 1970, UTC.
    fn now(&self) -> f64;
    /// Time since any fixed moment, by a clock that nobody sets.
    fn elapsed(&self) -> Duration;
    /// A number that nobody can foretell, from which `Math.random` starts.
    fn random(&self) -> u64;
    /// The milliseconds that local time is ahead of UTC, at a time of UTC.
    fn offset(&self, _utc: f64) -> f64 {
        0.0
    }
    /// The name of the time zone then, such as "EST".
    fn zone(&self, _utc: f64) -> String {
        "UTC".into()
    }
    /// Whether the person at the keyboard asked to end what runs now. The engine asks now and
    /// then, and ends the script with an error that it cannot catch.
    fn interrupted(&self) -> bool {
        false
    }
    /// Find a module: its specifier, the name of the module that asks, and the type that it
    /// has to have. The result is a name that is the same for the same module, and the text.
    fn module(&self, specifier: &str, _from: &str, _kind: Option<&str>) -> Result<Module, String> {
        Err(format!("there is no module {specifier}"))
    }
}
pub struct Module {
    pub name: String,
    pub text: Rc<[u8]>,
}
