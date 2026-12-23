//! The text of an archive. The script is this package's own design. It uses
//! POSIX sh, sed, mkdir, chmod, touch, and wc, with uudecode and a compressor
//! for the files that need them, and md5sum where there is one.
use crate::member::{Form, Member};
use std::{collections::HashSet, mem::take};

/// What an unpacking archive does with a file that exists.
#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub enum Existing {
    #[default]
    Keep,
    Ask,
    Overwrite,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Limit {
    /// Each part unpacks by itself.
    Whole(usize),
    /// A file may continue in the next part.
    Split(usize),
}

#[derive(Default)]
pub struct Style {
    pub vanilla: bool,
    pub existing: Existing,
    pub no_pipes: bool,
    pub no_count: bool,
    pub no_digest: bool,
    pub no_times: bool,
    pub silent: bool,
    pub cut_mark: bool,
    pub name: Option<Vec<u8>>,
    /// Who sends the archive, for the mail headers.
    pub submitter: Option<Vec<u8>>,
}

/// A word for the shell.
fn quoted(word: &[u8]) -> Vec<u8> {
    let mut out = vec![b'\''];
    for &b in word {
        match b {
            b'\'' => out.extend(b"'\\''"),
            _ => out.push(b),
        }
    }
    out.push(b'\'');
    out
}

/// A file's name as an argument that no command takes for an option.
fn path(name: &[u8]) -> Vec<u8> {
    if name.starts_with(b"-") {
        quoted(&[b"./", name].concat())
    } else {
        quoted(name)
    }
}

/// A name for a message or a comment: one line, with nothing that echo or a
/// terminal would act on.
fn shown(name: &[u8]) -> Vec<u8> {
    name.iter()
        .map(|&b| {
            if b.is_ascii_control() || b == b'\\' {
                b'?'
            } else {
                b
            }
        })
        .collect()
}

/// The parts of a script, each a string, bytes, or a vector of them.
macro_rules! put {
    ($out:expr, $($piece:expr),+ $(,)?) => {
        $($out.extend_from_slice($piece.as_ref());)+
    };
}

/// A shell archive, or a numbered part of one, as it fills.
pub struct Archive<'a> {
    style: &'a Style,
    limit: Option<Limit>,
    number: usize,
    contents: Vec<u8>,
    body: Vec<u8>,
    directories: HashSet<Vec<u8>>,
    /// A file that began in the part before.
    continues: bool,
}

const TRAILER: &str = "test $shar_bad = no || exit 1\nexit 0\n";

// The files that hold a split or unpiped member, in the unpacking directory.
const DATA: &str = "shar_data.tmp";
const PACKED: &str = "shar_pack.tmp";
const PART: &str = "shar_part.tmp";

/// A finished script.
pub struct Part {
    pub number: usize,
    pub text: Vec<u8>,
}

pub enum Event {
    /// The file goes into the archive now.
    Saving,
    /// A part is complete. With true, the file goes on in the next.
    Part(Part, bool),
}

/// The commands that unpack a file, and the directories they make.
struct Block {
    text: Vec<u8>,
    directories: Vec<Vec<u8>>,
}

impl<'a> Archive<'a> {
    pub fn new(style: &'a Style, limit: Option<Limit>) -> Self {
        Self {
            style,
            limit,
            number: 1,
            contents: Vec::new(),
            body: Vec::new(),
            directories: HashSet::new(),
            continues: false,
        }
    }

    fn put(&mut self, entry: &[u8], block: Block) {
        self.contents.extend(entry);
        self.body.extend(block.text);
        self.directories.extend(block.directories);
    }

    /// Add a file, telling `event` what happens in order.
    pub fn add<E>(
        &mut self,
        member: &Member,
        mut event: impl FnMut(Event) -> Result<(), E>,
    ) -> Result<(), E> {
        let mut entry = Vec::new();
        let kind = bu_sys::mode_string(0o100000 | member.mode);
        put!(
            entry,
            format!("# {:>8} {kind} ", member.size),
            shown(&member.name),
            "\n"
        );
        let (size, split) = match self.limit {
            None => (usize::MAX, false),
            Some(Limit::Whole(size)) => (size, false),
            Some(Limit::Split(size)) => (size, true),
        };
        let full = |part: &Self, more: usize| part.size() + entry.len() + more > size;
        let block = self.block(member, None);
        if !full(self, block.text.len()) {
            self.put(&entry, block);
            return event(Event::Saving);
        }
        if !split || member.line_count() < 2 {
            if !self.body.is_empty() {
                event(Event::Part(self.finish(false), false))?;
            }
            // A new part makes its own directories.
            let block = self.block(member, None);
            self.put(&entry, block);
            return event(Event::Saving);
        }

        // Room for the lines that go around a piece of the file.
        let around = 2 * (member.delimiter.len() + member.name.len()) + 200;
        if full(self, around) && !self.body.is_empty() {
            event(Event::Part(self.finish(false), false))?;
        }
        event(Event::Saving)?;
        let mut from = 0;
        loop {
            if from > 0 {
                let last = self.block(member, Some(from));
                if from == member.line_count() || !full(self, last.text.len()) {
                    self.put(&entry, last);
                    return Ok(());
                }
            }
            let room = size.saturating_sub(self.size() + entry.len() + around);
            let to = member.fit(from, room);
            let text = self.piece(member, from, to);
            self.put(
                &entry,
                Block {
                    text,
                    directories: Vec::new(),
                },
            );
            from = to;
            event(Event::Part(self.finish(true), true))?;
        }
    }

    fn size(&self) -> usize {
        self.head().len() + self.body.len() + TRAILER.len() + 32
    }

    /// End this part, and start the next.
    pub fn finish(&mut self, continues: bool) -> Part {
        let mut text = self.head();
        put!(text, take(&mut self.body));
        if continues {
            put!(text, format!("echo {} > {PART}\n", self.number + 1));
        }
        put!(text, TRAILER);
        self.contents.clear();
        self.directories.clear();
        self.continues = continues;
        self.number += 1;
        Part {
            number: self.number - 1,
            text,
        }
    }

    fn head(&self) -> Vec<u8> {
        let style = self.style;
        let mut out = Vec::new();
        let name = style.name.as_deref().unwrap_or_default();
        if let Some(submitter) = &style.submitter {
            // shar(1), --net-headers.
            let part = if name.contains(&b'/') { "" } else { "/part" };
            put!(
                out,
                "Submitted-by: ",
                shown(submitter),
                "\nArchive-name: ",
                shown(name)
            );
            put!(out, format!("{part}{:02}\n\n", self.number));
        }
        if style.cut_mark {
            put!(out, "---- Cut Here and feed the following to sh ----\n\n");
        }
        put!(out, "#!/bin/sh\n# A shell archive, made by ");
        put!(
            out,
            bu_diag::version_line("shar", env!("CARGO_PKG_VERSION")),
            ".\n"
        );
        if !name.is_empty() {
            put!(out, "# Archive name: ", shown(name), "\n");
        }
        if self.limit.is_some() {
            put!(out, format!("# This is part {}.\n", self.number));
        }
        put!(
            out,
            "# To unpack it, delete any lines above '#!/bin/sh', and run 'sh FILE'.\n"
        );
        if style.existing != Existing::Overwrite {
            put!(out, "# To overwrite files that exist, run 'sh FILE -c'.\n");
        }
        put!(out, "#\n#   length mode       name\n", self.contents, "#\n");
        put!(out, "LC_ALL=C\nexport LC_ALL\nshar_bad=no\n");
        put!(
            out,
            "shar_fail() {\n  echo \"shar: $1\" >&2\n  shar_bad=yes\n}\n"
        );
        if style.existing != Existing::Overwrite {
            put!(
                out,
                "shar_over=no\n\
                 test \"X$1\" = X-c && shar_over=yes\n\
                 shar_new() {\n  \
                   test $shar_over = yes && return 0\n  \
                   test -f \"$1\" || test -d \"$1\" || test -h \"$1\" || return 0\n"
            );
            if style.existing == Existing::Ask {
                put!(
                    out,
                    "  if (: < /dev/tty) 2> /dev/null; then\n    \
                       echo \"x - overwrite $2? (y or n)\"\n    \
                       read shar_answer < /dev/tty\n    \
                       case $shar_answer in y* | Y*) return 0 ;; esac\n  \
                     fi\n"
                );
            }
            put!(
                out,
                "  echo \"x - SKIPPING $2 (file already exists)\"\n  return 1\n}\n"
            );
        }
        if !style.vanilla && !style.no_digest {
            put!(
                out,
                "shar_md5=no\n(md5sum < /dev/null) > /dev/null 2>&1 && shar_md5=yes\n"
            );
        }
        if self.continues {
            put!(
                out,
                "shar_next=1\n\
                 test -f ",
                PART,
                " && read shar_next < ",
                PART,
                "\n",
                format!("if test $shar_next != {}; then\n", self.number),
                "  shar_fail \"unpack part $shar_next first\"\n  exit 1\nfi\n"
            );
        }
        out
    }

    /// Lines `from` up to `to` of a file that later parts go on with.
    fn piece(&self, member: &Member, from: usize, to: usize) -> Vec<u8> {
        let mut out = Vec::new();
        put!(out, "# ===== ", shown(&member.name), " =====\n");
        if from == 0 && !self.style.silent {
            put!(
                out,
                "echo ",
                quoted(&[b"x - reading ", &shown(&member.name)[..]].concat::<u8>()),
                "\n"
            );
        }
        put!(out, "sed 's/^X//' << ", quoted(&member.delimiter));
        put!(out, if from == 0 { " > " } else { " >> " }, DATA);
        put!(out, " || shar_fail 'cannot write ", DATA, "'\n");
        put!(out, member.lines(from, to), member.delimiter, "\n");
        out
    }

    /// The commands that unpack a file. With `from`, the lines before that
    /// are in DATA already.
    fn block(&self, member: &Member, from: Option<usize>) -> Block {
        let style = self.style;
        let file = path(&member.name);
        let name = shown(&member.name);
        let say = |out: &mut Vec<u8>, words: &[u8], rest: &str| {
            if !style.silent {
                let message = [b"x - ", words, b" ", &name[..], rest.as_bytes()].concat();
                put!(out, "  echo ", quoted(&message), "\n");
            }
        };
        let fail = |out: &mut Vec<u8>, reason: &str| {
            let message = [&name[..], b": ", reason.as_bytes()].concat();
            put!(out, " || shar_fail ", quoted(&message), "\n");
        };
        let mut out = Vec::new();
        let mut directories: Vec<Vec<u8>> = Vec::new();
        let rest = from
            .map(|n| n..member.line_count())
            .filter(|r| !r.is_empty());
        if let Some(rest) = rest {
            put!(out, self.piece(member, rest.start, rest.end));
        } else {
            put!(out, "# ===== ", name, " =====\n");
        }
        let slashes = member
            .name
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(_, &b)| b == b'/');
        for (end, _) in slashes {
            let directory = &member.name[..end];
            if directory.ends_with(b"/") || self.directories.contains(directory) {
                continue;
            }
            directories.push(directory.to_vec());
            let quoted_directory = path(directory);
            put!(
                out,
                "if test ! -d ",
                quoted_directory,
                "; then\n  mkdir ",
                quoted_directory
            );
            if style.silent {
                put!(out, "\n");
            } else {
                let made = [b"x - created directory ", &shown(directory)[..], b"."].concat();
                put!(out, " && echo ", quoted(&made), "\n");
            }
            put!(out, "fi\n");
        }
        let asks = style.existing != Existing::Overwrite;
        if asks {
            put!(out, "if shar_new ", file, " ", quoted(&name), "; then\n");
        } else {
            put!(out, "if :; then\n");
        }
        let kind = match member.form {
            Form::Empty => " (empty)".to_string(),
            Form::Text => " (text)".to_string(),
            Form::Binary => " (binary)".to_string(),
            Form::Packed(compactor) => format!(" ({})", compactor.stored()),
        };
        say(&mut out, b"extracting", &kind);

        let kept = from.is_some();
        // The command that gives the stored text, and what its here-document
        // needs after the line.
        let (source, document) = if kept {
            (format!("sed -n p < {DATA}").into_bytes(), Vec::new())
        } else {
            let mut source = b"sed 's/^X//' << ".to_vec();
            source.extend(quoted(&member.delimiter));
            let lines = member.lines(0, member.line_count());
            (source, [lines, &member.delimiter, b"\n"].concat())
        };
        let staged = kept || style.no_pipes;
        let restore = "not restored";
        match member.form {
            Form::Empty => {
                put!(out, "  sed -n p < /dev/null > ", file);
                fail(&mut out, restore);
            }
            Form::Text => {
                put!(out, "  ", source, " > ", file);
                fail(&mut out, restore);
                put!(out, document);
            }
            Form::Binary | Form::Packed(_) if staged => {
                if !kept {
                    put!(out, "  ", source, " > ", DATA);
                    fail(&mut out, restore);
                    put!(out, document);
                }
                if let Form::Packed(compactor) = member.form {
                    put!(out, "  uudecode -o ", PACKED, " ", DATA, " &&\n    ");
                    put!(out, compactor.name(), " -dc < ", PACKED, " > ", file);
                } else {
                    put!(out, "  uudecode -o ", file, " ", DATA);
                }
                fail(&mut out, restore);
            }
            Form::Binary => {
                put!(out, "  ", source, " | uudecode -o ", file);
                fail(&mut out, restore);
                put!(out, document);
            }
            Form::Packed(compactor) => {
                put!(out, "  ", source, " | uudecode -o /dev/stdout | ");
                put!(out, compactor.name(), " -dc > ", file);
                fail(&mut out, restore);
                put!(out, document);
            }
        }
        if !style.vanilla {
            if !style.no_times {
                if let Some(time) = touch_time(member.mtime) {
                    put!(out, "  TZ=UTC0 touch -m -t ", time, " ", file);
                    fail(&mut out, "time not restored");
                }
            }
            put!(out, format!("  chmod {:04o} ", member.mode), file);
            fail(&mut out, "mode not restored");
            if !style.no_count {
                // Backquotes would read a backquote in the name as their end.
                put!(
                    out,
                    "  test $(wc -c < ",
                    file,
                    format!(") -eq {}", member.size)
                );
                fail(&mut out, &format!("size is not {} bytes", member.size));
            }
            if !style.no_digest {
                put!(
                    out,
                    "  test $shar_md5 = no ||\n    test \"$(md5sum < ",
                    file
                );
                put!(out, ")\" = '", member.md5, "  -'");
                fail(&mut out, "MD5 check failed");
            }
        }
        put!(out, "fi\n");
        if kept {
            put!(out, "rm -f ", DATA, " ", PACKED, " ", PART, "\n");
        } else if staged && !matches!(member.form, Form::Empty | Form::Text) {
            put!(out, "rm -f ", DATA, " ", PACKED, "\n");
        }
        Block {
            text: out,
            directories,
        }
    }
}

/// touch(1)'s form of a time, in UTC. A year past its four digits has none.
fn touch_time(seconds: i64) -> Option<String> {
    let time = bu_time::Timestamp::new(seconds, 0).ok()?;
    let text = bu_time::Zone::utc().format(time, "%Y%m%d%H%M.%S").ok()?;
    (text.len() == "200001020304.05".len()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_one_word_to_the_shell() {
        assert_eq!(quoted(b"a b"), b"'a b'");
        assert_eq!(quoted(b"it's"), b"'it'\\''s'");
        assert_eq!(quoted(b"$(x)`y`\\"), b"'$(x)`y`\\'");
        assert_eq!(path(b"-rf"), b"'./-rf'");
        assert_eq!(shown(b"a\nb\\c\x1b"), b"a?b?c?");
    }

    #[test]
    fn times_are_utc() {
        assert_eq!(touch_time(0).unwrap(), "197001010000.00");
        assert_eq!(touch_time(1_577_934_245).unwrap(), "202001020304.05");
        assert_eq!(touch_time(i64::MAX / 4), None);
    }
}
