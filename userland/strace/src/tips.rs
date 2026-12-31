//! What --tips shows at the end: a way to use strace that may be new to the reader.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    /// What it is about, and the options for it.
    Compact,
    /// A command to try besides.
    Full,
}

/// Which tip, or any without a number, and in what form.
pub type Chosen = Option<(Option<usize>, Format)>;

/// `[[id:]ID][,[format:]FORMAT]`
pub fn read(text: &[u8]) -> Option<Chosen> {
    let mut number = None;
    let mut format = Some(Format::Compact);
    for part in text.split(|&byte| byte == b',').filter(|part| !part.is_empty()) {
        match part.strip_prefix(b"format:").unwrap_or(part) {
            b"none" => format = None,
            b"compact" => format = Some(Format::Compact),
            b"full" => format = Some(Format::Full),
            _ => match part.strip_prefix(b"id:").unwrap_or(part) {
                b"random" => number = None,
                digits => number = Some(std::str::from_utf8(digits).ok()?.parse().ok()?),
            },
        }
    }
    Some(format.map(|format| (number, format)))
}

/// What a tip says, and a command that does it.
const TIPS: [(&str, &str); 12] = [
    ("-e trace=%file shows only the calls that take the name of a file.", "strace -f -e trace=%file make"),
    ("-Z shows only the calls that fail, and so where to look first.", "strace -f -Z ./configure"),
    ("-yy shows after each descriptor which file or connection it is.", "strace -yy -e trace=%network curl example.com"),
    ("-c counts the calls and shows a table in place of the trace.", "strace -c -f -w sort big.txt"),
    ("-p follows a program that runs already, and Ctrl-C lets it go.", "strace -f -p 4711"),
    ("-ff with -o writes the trace of each process to its own file.", "strace -ff -o trace make"),
    ("-r shows the time since the line before, and -T that in the call.", "strace -r -T ls"),
    ("-k shows the functions of the program that lead to each call.", "strace -k -e trace=openat ls"),
    ("-P shows only the calls that have to do with one file.", "strace -f -P /etc/passwd id"),
    ("-e fault lets calls fail, to see what a program does then.", "strace -e fault=write:error=ENOSPC:when=3 cp a b"),
    ("-s shows more of long strings than their first 32 characters.", "strace -s 1000 -e trace=write date"),
    ("--seccomp-bpf with -f lets calls that are not shown run at full speed.", "strace -f --seccomp-bpf -e trace=openat make"),
];

/// The text of the tip. After the last number the first follows again, and `any` chooses when none was given.
pub fn text((number, format): (Option<usize>, Format), any: usize) -> String {
    let number = number.unwrap_or(any) % TIPS.len();
    let (tip, command) = TIPS[number];
    let mut text = format!("Tip {number}: {tip}\n");
    if format == Format::Full {
        text.push_str(&format!("\n    {command}\n\nMore is in the manual page strace(1).\n"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_are_read() {
        assert_eq!(read(b""), Some(Some((None, Format::Compact))));
        assert_eq!(read(b"id:3,format:full"), Some(Some((Some(3), Format::Full))));
        assert_eq!(read(b"full,1,random"), Some(Some((None, Format::Full))));
        assert_eq!(read(b"2,none"), Some(None));
        for wrong in ["-1", "0x3", "x", "format:x", "id:x", "99999999999999999999999"] {
            assert_eq!(read(wrong.as_bytes()), None, "{wrong}");
        }
        assert_eq!(text((Some(12), Format::Full), 5), text((None, Format::Full), 0));
    }
}
