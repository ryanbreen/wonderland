//! Signals by name, as timeout(1) and env(1) read and print them.
use bu_sys::{real_time, signal::*};
use std::{borrow::Cow, ffi::OsStr};

/// The number of a signal, from its name in any case, with or without SIG, or from its
/// number, alone or as the status 128+N that the signal gives. EXIT is 0.
pub fn number(text: &OsStr) -> Option<i32> {
    let text = text.to_str()?.to_ascii_uppercase();
    let name = text.strip_prefix("SIG").unwrap_or(&text);
    match name {
        "EXIT" => return Some(0),
        "IOT" => return Some(SIGABRT),
        "CLD" => return Some(SIGCHLD),
        "POLL" => return Some(SIGIO),
        _ => {}
    }
    if name.bytes().all(|b| b.is_ascii_digit()) {
        let number = name.parse::<i32>().ok()?;
        let number = if number >= 128 { number - 128 } else { number };
        return (0..=64).contains(&number).then_some(number);
    }
    let named = |&n: &i32| signame(n).strip_prefix("SIG") == Some(name);
    (SIGHUP..=LAST_NAMED).find(named).or_else(|| real_time::number(name))
}

/// The name of a signal without SIG, or its number if it has none.
pub fn name(number: i32) -> Cow<'static, str> {
    if number == 0 {
        return "EXIT".into();
    }
    if number == SIGIO && cfg!(target_os = "linux") {
        return "POLL".into();
    }
    match signame(number).strip_prefix("SIG") {
        Some(name) if name != "UNKNOWN" => name.into(),
        _ => real_time::name(number).unwrap_or_else(|| number.to_string()).into(),
    }
}
