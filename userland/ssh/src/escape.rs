//! The keys that a user has for ssh itself: at the start of a line, the escape character and a
//! letter.

/// The letters that mean something, in the order of the help. 26 is ^Z.
pub const LETTERS: &[u8] = b".BRVv\x1a#&?C";

/// What typed keys come to.
#[derive(Debug, PartialEq)]
pub enum Step {
    /// These go to the far side.
    Send(Vec<u8>),
    /// Do what this letter stands for.
    Do(u8),
}
/// How far the user is with an escape.
#[derive(Clone)]
pub struct Escape {
    /// The character. Without one, all keys go to the far side.
    key: Option<u8>,
    /// Nothing is typed in this line yet.
    fresh: bool,
    /// The character is typed, and has not gone out.
    held: bool,
}
impl Escape {
    pub fn new(key: Option<u8>) -> Self {
        Self {
            key,
            fresh: true,
            held: false,
        }
    }
    pub fn read(&mut self, keys: &[u8]) -> Vec<Step> {
        let mut steps = Vec::new();
        let mut send = Vec::new();
        for &key in keys {
            if self.held {
                self.held = false;
                if LETTERS.contains(&key) {
                    if !send.is_empty() {
                        steps.push(Step::Send(std::mem::take(&mut send)));
                    }
                    steps.push(Step::Do(key));
                    continue;
                }
                send.extend(self.key.filter(|own| *own != key));
            } else if self.fresh && Some(key) == self.key {
                self.held = true;
                continue;
            }
            send.push(key);
            self.fresh = matches!(key, b'\r' | b'\n');
        }
        if !send.is_empty() {
            steps.push(Step::Send(send));
        }
        steps
    }
}
pub fn help(key: u8, line: bool, shared: bool) -> String {
    let key = shown(key);
    let mut text = String::from("Supported escape sequences:\r\n");
    let mut row = |letter: &str, what: &str| {
        text += &format!(" {:<5}- {what}\r\n", format!("{key}{letter}"));
    };
    row(
        ".",
        match shared {
            true => "terminate session",
            false => "terminate connection (and any multiplexed sessions)",
        },
    );
    row("B", "send a BREAK to the remote system");
    if line && !shared {
        row("C", "open a command line");
    }
    row("R", "request rekey");
    if !shared {
        row("V/v", "decrease/increase verbosity (LogLevel)");
        row("^Z", "suspend ssh");
    }
    row("#", "list forwarded connections");
    if !shared {
        row(
            "&",
            "background ssh (when waiting for connections to terminate)",
        );
    }
    row("?", "this message");
    row(&key, "send the escape character by typing it twice");
    text += "(Note that escapes are only recognized immediately after newline.)\r\n";
    text
}
/// A key as a user knows it.
pub fn shown(key: u8) -> String {
    match key {
        0..=31 => format!("^{}", (key + 64) as char),
        127 => "^?".into(),
        _ => (key as char).to_string(),
    }
}
/// The commands of the line that C opens.
pub const COMMANDS: &str = "Commands:\r
      -L[bind_address:]port:host:hostport    Request local forward\r
      -R[bind_address:]port:host:hostport    Request remote forward\r
      -D[bind_address:]port                  Request dynamic forward\r
      -KL[bind_address:]port                 Cancel local forward\r
      -KR[bind_address:]port                 Cancel remote forward\r
      -KD[bind_address:]port                 Cancel dynamic forward\r
";

#[test]
fn only_the_start_of_a_line_has_escapes() {
    let send = |text: &str| Step::Send(text.as_bytes().to_vec());
    let read = |parts: &[&str]| {
        let mut escape = Escape::new(Some(b'~'));
        let steps = parts.iter().flat_map(|part| escape.read(part.as_bytes()));
        steps.collect::<Vec<_>>()
    };
    assert_eq!(read(&["~."]), [Step::Do(b'.')]);
    assert_eq!(
        read(&["a~.\r~", "?~#"]),
        [send("a~.\r"), Step::Do(b'?'), Step::Do(b'#')]
    );
    assert_eq!(read(&["~~.", "\n~x~."]), [send("~."), send("\n~x~.")]);
    let mut none = Escape::new(None);
    assert_eq!(none.read(b"~."), [send("~.")]);
}
