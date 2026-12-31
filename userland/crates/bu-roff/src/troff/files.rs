//! Files and commands that a document names: `.open` and `.write`, `.sy`, `.pi`,
//! `.pso`, and `.psbb` (groff(7), "I/O" and "Host system service access").
use super::{input::Item, request::plain, Fault, Troff};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read, Write},
    path::Path,
    process::{Command, Stdio},
};

/// The streams that `.open` made, and the commands that `.pi` named.
#[derive(Debug, Default)]
pub(crate) struct Streams {
    files: HashMap<String, File>,
    pipe: Vec<String>,
}

/// How much of a picture's file is searched for its size.
const COMMENTS: u64 = 1 << 20;

fn shell(command: &str) -> Command {
    let mut shell = Command::new("/bin/sh");
    shell.arg("-c").arg(command);
    shell
}

impl Troff<'_> {
    /// Requests that only a document with leave to do so may use.
    pub(crate) fn unsafe_request(&mut self, name: &str) {
        if !self.settings.unsafer {
            return self.say(&format!(
                "error: '{name}' request is not allowed in safer mode"
            ));
        }
        match name {
            "open" | "opena" => {
                let stream = self.word();
                let file = self.rest_text();
                if stream.is_empty() || file.is_empty() {
                    return;
                }
                let opened = if name == "open" {
                    File::create(&file)
                } else {
                    File::options().append(true).create(true).open(&file)
                };
                match opened {
                    Ok(opened) => {
                        self.streams.files.insert(stream, opened);
                    }
                    Err(e) => {
                        let reason = bu_diag::file_error(&e);
                        self.say(&format!("error: can't open '{file}' for writing: {reason}"));
                    }
                }
            }
            "sy" => {
                let command = self.rest_text();
                let _ = self.err.flush();
                let status = shell(&command)
                    .stdin(Stdio::null())
                    .stdout(io::stderr())
                    .status();
                let status = status.ok().map_or(-1, exit_number);
                self.set_register("systat", status);
            }
            "pi" => {
                let command = self.rest_text();
                if !command.is_empty() {
                    self.streams.pipe.push(command);
                }
            }
            "pso" => {
                let command = self.rest_text();
                let output = shell(&command)
                    .stdin(Stdio::null())
                    .stderr(Stdio::inherit())
                    .output();
                match output {
                    Ok(output) => {
                        let text: String = output.stdout.iter().map(|&b| char::from(b)).collect();
                        self.push_file(&text, &command);
                    }
                    Err(e) => {
                        let reason = bu_diag::file_error(&e);
                        self.say(&format!(
                            "error: can't open pipe to process '{command}': {reason}"
                        ));
                    }
                }
            }
            _ => (),
        }
    }

    /// `.write`, `.writec`, and `.writem`: text for a stream.
    pub(crate) fn write_request(&mut self, name: &str) {
        let stream = self.word();
        let mut text = if name == "writem" {
            let from = self.word();
            self.object(&from)
                .map_or(String::new(), |body| plain(&body))
        } else {
            self.rest_text()
        };
        if name == "write" {
            text.push('\n');
        }
        // The text is of characters that are bytes.
        let bytes: Vec<u8> = text
            .chars()
            .flat_map(|c| match u8::try_from(u32::from(c)) {
                Ok(byte) => vec![byte],
                Err(_) => c.to_string().into_bytes(),
            })
            .collect();
        let Some(file) = self.streams.files.get_mut(&stream) else {
            if !stream.is_empty() {
                self.say(&format!("error: no stream named '{stream}'"));
            }
            return;
        };
        if let Err(e) = file.write_all(&bytes) {
            let reason = bu_diag::file_error(&e);
            self.say(&format!(
                "error: can't write to stream '{stream}': {reason}"
            ));
        }
    }

    pub(crate) fn close_stream(&mut self) {
        let name = self.word();
        if !name.is_empty() && self.streams.files.remove(&name).is_none() {
            self.say(&format!("error: no stream named '{name}'"));
        }
    }

    /// Send the output through the commands of `.pi`.
    pub(crate) fn piped(&mut self) {
        if self.streams.pipe.is_empty() {
            return;
        }
        let command = std::mem::take(&mut self.streams.pipe).join(" | ");
        let output = std::mem::take(&mut self.out);
        let child = shell(&command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn();
        let Ok(mut child) = child else {
            self.fault = Some(Fault::Failed);
            return;
        };
        let input = child.stdin.take();
        let writer = std::thread::spawn(move || {
            if let Some(mut input) = input {
                let _ = input.write_all(&output);
            }
        });
        if let Some(mut out) = child.stdout.take() {
            let _ = out.read_to_end(&mut self.out);
        }
        let _ = writer.join();
        let _ = child.wait();
    }

    /// A file that a request names, in the folders of -I or the current one.
    pub(crate) fn found(&self, file: &str) -> std::path::PathBuf {
        let path = Path::new(file);
        let folders = self.settings.folders.iter();
        let found = folders
            .filter(|_| path.is_relative())
            .map(|folder| folder.join(path))
            .find(|path| path.exists());
        found.unwrap_or_else(|| path.to_owned())
    }

    /// `.psbb`: the corners of the picture in a PostScript file.
    pub(crate) fn bounding_box(&mut self) {
        let file = self.rest_text();
        let mut corners = [0; 4];
        match File::open(self.found(&file)) {
            Ok(open) => {
                let mut data = Vec::new();
                let _ = open.take(COMMENTS).read_to_end(&mut data);
                match corners_of(&data) {
                    Some(found) => corners = found,
                    None => self.say(&format!(
                        "error: '{file}' does not have a '%%BoundingBox' comment"
                    )),
                }
            }
            Err(e) => {
                let reason = bu_diag::file_error(&e);
                self.say(&format!("error: can't open '{file}': {reason}"));
            }
        }
        for (name, value) in ["llx", "lly", "urx", "ury"].into_iter().zip(corners) {
            self.set_register(name, value);
        }
    }

    /// Text that goes to the driver as it is.
    pub(crate) fn raw_output(&mut self, text: &str) {
        if self.settings.intermediate {
            self.start_page();
            if self.is_web() {
                // The driver leaves the space that is free above it.
                self.out_line(&format!("V{}", self.top.position));
            }
            self.out_line(text);
        }
    }

    /// `.asciify` and `.unformat`: make a diversion text again, or only its spaces.
    pub(crate) fn undo_format(&mut self, name: &str, whole: bool) {
        let Some(body) = self.object(name) else {
            return;
        };
        let mut items = Vec::with_capacity(body.len());
        for item in body.iter() {
            match item {
                Item::Node(node) => super::layout::unformatted(node, whole, &mut items),
                Item::Vertical(_) if whole => (),
                item => items.push(item.clone()),
            }
        }
        self.define(name, items);
    }
}

/// The status of a process as a shell shows it.
fn exit_number(status: std::process::ExitStatus) -> i64 {
    use std::os::unix::process::ExitStatusExt;
    let signal = status.signal().map(|n| 128 + i64::from(n));
    status.code().map(i64::from).or(signal).unwrap_or(-1)
}

/// The numbers of `%%BoundingBox`. A comment that says `(atend)` stands for one
/// further on. In a PDF, it is the page that has the numbers.
pub(crate) fn corners_of(data: &[u8]) -> Option<[i64; 4]> {
    if data.starts_with(b"%PDF-") {
        let mark = b"/MediaBox";
        let at = data.windows(mark.len()).position(|w| w == mark)? + mark.len();
        let rest = data[at..].trim_ascii_start().strip_prefix(b"[")?;
        let end = rest.iter().position(|b| *b == b']')?;
        let list = String::from_utf8_lossy(&rest[..end]);
        let mut numbers = list.split_whitespace().map(|w| w.parse::<f64>().ok());
        let mut next = || numbers.next()?.map(|n| n as i64);
        return Some([next()?, next()?, next()?, next()?]);
    }
    data.split(|b| matches!(b, b'\n' | b'\r'))
        .filter_map(|line| line.strip_prefix(b"%%BoundingBox:"))
        .find_map(|rest| {
            let rest = String::from_utf8_lossy(rest);
            let mut numbers = rest.split_whitespace().map(|w| w.parse::<f64>().ok());
            let mut next = || numbers.next()?.map(|n| n as i64);
            Some([next()?, next()?, next()?, next()?])
        })
}
