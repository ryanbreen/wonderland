//! The lock of a terminal, if `LOCKPRG` names no program for it: a key that is made up now opens it again.
use bu_mux::text;
use std::io::{self, Read, Write};

fn say(text: &str) {
    let _ = io::stdout()
        .write_all(text.as_bytes())
        .and_then(|()| io::stdout().flush());
}

/// A line that is not shown. Nothing is there to read once the terminal is gone.
fn secret() -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut byte = [0];
    loop {
        match io::stdin().read(&mut byte) {
            Ok(1) => match byte[0] {
                b'\r' | b'\n' => return Some(out),
                8 | 127 => {
                    out.pop();
                }
                byte => out.push(byte),
            },
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            _ => return None,
        }
    }
}

/// Lock the terminal until someone knows the key. It reads single bytes, and nothing it reads is shown or a signal.
pub fn wait() {
    say("\r\nKey:   ");
    let Some(key) = secret() else { return };
    say("\r\nAgain: ");
    let Some(again) = secret() else { return };
    if key != again {
        say("\r\nPasswords don't match.\x07\r\n");
        std::thread::sleep(std::time::Duration::from_secs(2));
        return;
    }
    let user = bu_sys::accounts::user_by_id(bu_sys::user_ids().0);
    let name = user
        .as_ref()
        .map(|user| text::from_bytes(&user.name))
        .unwrap_or_default();
    let host = bu_sys::system_fields()
        .map(|fields| fields[1].to_string_lossy().into_owned())
        .unwrap_or_default();
    loop {
        say(&format!(
            "\r\nScreen used by {name} <{name}> on {host}.\r\nPassword:\x07"
        ));
        match secret() {
            Some(given) if given != key => {}
            _ => return,
        }
    }
}
