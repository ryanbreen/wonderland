//! What sorts and fills arrays: `asort`, `csv`, `cut`, and `dsv`.
use super::{fail, failed, has, is_stop, options, stopped, value};
use bu_bytes::Unit;
use bu_num::Quad;
use bu_shell::loadable::{
    finish, loadable, open, put, put_list, take, usage, Bytes, Flow, Key, Loadable, Shell, Value,
};
use bu_sys::shell::O_RDONLY;
use std::{
    cmp::Ordering,
    os::fd::{AsRawFd, OwnedFd},
};

pub const ASORT: Loadable = loadable(
    "asort",
    asort,
    "asort [-nr] array ...  or  asort [-nr] -i dest source",
    "Sort the values of arrays.",
    "The values get the places from 0 on, in the order of the locale.\n\n\
     Options:\n\
    \x20 -i  Leave SOURCE as it is, and give the array DEST its keys in the order of\n\
    \x20     their values\n\
    \x20 -n  Sort by the number at the start of each value\n\
    \x20 -r  Turn the order around\n\n\
     Exit status:\n\
     0, or not 0 after a wrong option or name, or for an array that cannot change.\n",
);

fn asort(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const LINE: &str = "[-nr] array ...  or  asort [-nr] -i dest source";
    let (options, names) = options!(shell, args, b"inr", LINE);
    let keys = has(&options, b'i');
    if names.is_empty() || keys && names.len() != 2 {
        return Ok(usage(shell, "asort", LINE));
    }
    let (numeric, turned) = (has(&options, b'n'), has(&options, b'r'));
    if !shell.check_name("asort", &names[0]) {
        return Ok(1);
    }
    if keys {
        let Some(sorted) = sort(shell, &names[1], numeric, turned) else {
            return Ok(0);
        };
        let found = sorted.into_iter().map(|(key, _)| match key {
            Key::Index(index) => index.to_string().into(),
            Key::Name(name) => name,
        });
        let found = found.collect();
        return Ok((!put_list(shell, &names[0], found)?).into());
    }
    for name in names {
        let Some(sorted) = sort(shell, name, numeric, turned) else {
            continue;
        };
        let own = shell.follow(name).0;
        if !shell.can_change(&own) {
            shell.pass_error()?;
            return Ok(1);
        }
        let sorted = (0..).zip(sorted).map(|(place, (_, value))| (place, value));
        shell.variable(&own).value = Value::List(sorted.collect());
    }
    Ok(0)
}

/// The keys and the values of an array in their order.
fn sort(shell: &Shell, name: &[u8], numeric: bool, turned: bool) -> Option<Vec<(Key, Bytes)>> {
    if shell.with_variable(name, |own| own.is_array()) != Some(true) {
        fail(shell, &[b"asort: ", name, b": Not an array"]);
        return None;
    }
    let mut all = shell.elements(name);
    let order = |order: Ordering| if turned { order.reverse() } else { order };
    if numeric {
        let mut own: Vec<_> = all
            .into_iter()
            .map(|pair| (number(&pair.1), pair))
            .collect();
        own.sort_by(|(a, _), (b, _)| {
            // What is no number at all comes first.
            let found = a
                .partial_cmp(b)
                .unwrap_or_else(|| b.is_nan().cmp(&a.is_nan()));
            order(found)
        });
        all = own.into_iter().map(|(_, pair)| pair).collect();
    } else {
        let collation = shell.collation();
        all.sort_by(|(_, a), (_, b)| order(collation.compare(a, b)));
    }
    Some(all)
}

/// The number at the start of a text, as strtod(3) reads it, or 0.
fn number(text: &[u8]) -> f64 {
    let start = text.trim_ascii_start();
    let end = start
        .iter()
        .position(|b| !b.is_ascii())
        .unwrap_or(start.len());
    let start = std::str::from_utf8(&start[..end]).unwrap_or_default();
    Quad::read_double(start).map_or(0., |(value, ..)| value)
}

pub const CSV: Loadable = loadable(
    "csv",
    csv,
    "csv [-a ARRAY] string",
    "Take a line apart at its commas.",
    "The fields go to the indexed array CSV. In a field that starts with a double\n\
     quote, commas count for nothing up to the next one, and two of them stand for one.\n\n\
     Options:\n\
    \x20 -a NAME  Use the array NAME\n\n\
     Exit status:\n\
     0, or not 0 without a STRING, or if the array cannot change.\n",
);

fn csv(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (options, words) = options!(shell, args, b"a:", "[-a ARRAY] string");
    let array = value(&options, b'a').unwrap_or(b"CSV");
    let Some(text) = checked(shell, "csv", array, words) else {
        return Ok(if words.is_empty() { 2 } else { 1 });
    };
    let how = Fields {
        delimiters: b",".to_vec(),
        ..Default::default()
    };
    Ok((!put_list(shell, array, how.split(text))?).into())
}

/// The first operand, or none after a message.
fn checked<'a>(
    shell: &mut Shell,
    command: &str,
    array: &[u8],
    words: &'a [Bytes],
) -> Option<&'a Bytes> {
    if words.is_empty() {
        let text = format!("{command}: {command} string argument required");
        fail(shell, &[text.as_bytes()]);
        return None;
    }
    shell.check_name(command, array).then(|| &words[0])
}

pub const DSV: Loadable = loadable(
    "dsv",
    dsv,
    "dsv [-a ARRAYNAME] [-d DELIMS] [-Sgp] string",
    "Take a line apart at a character.",
    "The fields go to the indexed array DSV. In a field that starts with a double\n\
     quote, the character counts for nothing up to the next quote, and two quotes\n\
     stand for one.\n\n\
     Options:\n\
    \x20 -a NAME   Use the array NAME\n\
    \x20 -d CHAR   The character between the fields, instead of a comma\n\
    \x20 -g        Take several in a row for one, and leave out those at the ends\n\
    \x20 -p        Leave the quotes around a field\n\
    \x20 -S        Take quotes as the shell does, single ones too\n\n\
     Exit status:\n\
     0, or not 0 without a STRING, or if the array cannot change.\n",
);

fn dsv(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let line = "[-a ARRAYNAME] [-d DELIMS] [-Sgp] string";
    let (options, words) = options!(shell, args, b"a:d:Sgp", line);
    let array = value(&options, b'a').unwrap_or(b"DSV");
    let Some(text) = checked(shell, "dsv", array, words) else {
        return Ok(if words.is_empty() { 2 } else { 1 });
    };
    let delimiter = value(&options, b'd').unwrap_or(b",");
    if delimiter.is_empty() {
        return Ok(fail(shell, &[b"dsv: the delimiter must be a character"]));
    }
    let first = shell.charset().first(delimiter);
    let how = Fields {
        delimiters: delimiter[..first].to_vec(),
        shell: has(&options, b'S'),
        greedy: has(&options, b'g'),
        keeps: has(&options, b'p'),
    };
    Ok((!put_list(shell, array, how.split(text))?).into())
}

/// How a line is taken apart.
#[derive(Default)]
struct Fields {
    /// One character.
    delimiters: Bytes,
    shell: bool,
    greedy: bool,
    keeps: bool,
}

impl Fields {
    fn split(&self, text: &[u8]) -> Vec<Bytes> {
        let mut fields = Vec::new();
        if text.is_empty() {
            return fields;
        }
        let mut rest = text;
        if self.greedy {
            // The delimiter can be a quote. At the start it opens no field.
            while let Some(after) = rest.strip_prefix(&self.delimiters[..]) {
                rest = after;
            }
        }
        loop {
            let (field, after) = self.field(rest);
            if !self.greedy || !field.is_empty() {
                fields.push(field);
            }
            match after {
                Some(after) => rest = after,
                None => return fields,
            }
        }
    }

    /// One field, and what comes after the delimiter behind it.
    fn field<'a>(&self, text: &'a [u8]) -> (Bytes, Option<&'a [u8]>) {
        let mut field = Vec::new();
        let mut rest = text;
        let quote = match text.first() {
            Some(b'"') => Some(b'"'),
            Some(b'\'') if self.shell => Some(b'\''),
            _ => None,
        };
        if let Some(quote) = quote {
            field.extend(self.keeps.then_some(quote));
            rest = &rest[1..];
            while let Some((&byte, after)) = rest.split_first() {
                rest = after;
                if byte == quote {
                    if self.shell || rest.first() != Some(&quote) {
                        field.extend(self.keeps.then_some(quote));
                        break;
                    }
                    // Two of them are one.
                    rest = &rest[1..];
                } else if self.shell && quote == b'"' && byte == b'\\' {
                    match rest.first() {
                        Some(&next) if b"$`\"\\\n".contains(&next) => {
                            field.push(next);
                            rest = &rest[1..];
                        }
                        Some(_) => field.push(byte),
                        None => {}
                    }
                    continue;
                }
                field.push(byte);
            }
        }
        let size = self.delimiters.len();
        let mut places = 0..=rest.len().saturating_sub(size);
        match places.find(|&place| rest[place..].starts_with(&self.delimiters)) {
            Some(end) => {
                field.extend_from_slice(&rest[..end]);
                (field, Some(&rest[end + size..]))
            }
            None => {
                field.extend_from_slice(rest);
                (field, None)
            }
        }
    }
}

pub const CUT: Loadable = loadable(
    "cut",
    cut,
    "cut [-a ARRAY] [-b LIST] [-c LIST] [-f LIST] [-d CHAR] [-sn] [file ...]",
    "Print parts of lines.",
    "LIST has numbers from 1 on and ranges such as 2-4, 2-, and -4, with commas\n\
     between them. Without a FILE, and for one that is -, this reads standard input.\n\n\
     Options:\n\
    \x20 -a NAME  Print nothing, and put the parts in the indexed array NAME, those of a\n\
    \x20          line in place of those of the line before\n\
    \x20 -b LIST  Take these bytes\n\
    \x20 -c LIST  Take these characters\n\
    \x20 -d CHAR  The character between the fields, instead of a tab\n\
    \x20 -f LIST  Take these fields, and a line without that character as it is\n\
    \x20 -n       Accepted, and changes nothing\n\
    \x20 -s       With -f, leave out a line without that character\n\n\
     Exit status:\n\
     0, or not 0 if a FILE cannot be read or a LIST is wrong.\n",
);

fn cut(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const LINE: &str = "[-a ARRAY] [-b LIST] [-c LIST] [-f LIST] [-d CHAR] [-sn] [file ...]";
    let (options, files) = options!(shell, args, b"a:b:c:d:f:ns", LINE);
    let array = value(&options, b'a');
    let delimiter = value(&options, b'd').unwrap_or(b"\t");
    let &[delimiter] = delimiter else {
        fail(
            shell,
            &[b"cut: delimiter must be a single non-null character"],
        );
        return Ok(2);
    };
    if array.is_some_and(|name| !shell.check_name("cut", name)) {
        return Ok(1);
    }
    let mut kinds = [b'b', b'c', b'f']
        .into_iter()
        .filter(|&kind| has(&options, kind));
    let (Some(kind), None) = (kinds.next(), kinds.next()) else {
        return Ok(usage(shell, "cut", LINE));
    };
    let ranges = match ranges(value(&options, kind).unwrap_or_default()) {
        Ok(ranges) => ranges,
        Err(message) => return Ok(fail(shell, &[b"cut: ", &message])),
    };
    if let Some(name) = array {
        if shell.is_map(name) {
            return Ok(fail(shell, &[b"cut: ", name, b": not an indexed array"]));
        }
        let own = shell.follow(name).0;
        if !shell.can_change(&own) {
            shell.pass_error()?;
            return Ok(1);
        }
    }
    let mut cutter = Cutter {
        ranges,
        kind,
        delimiter,
        strict: has(&options, b's'),
        fields: array.map(|_| Vec::new()),
        text: Vec::new(),
    };
    let input = [b"-".to_vec()];
    let files = if files.is_empty() { &input } else { files };
    let mut status = 0;
    for file in files {
        let own: OwnedFd;
        let from = if file == b"-" {
            0
        } else {
            match open(shell, file, O_RDONLY)? {
                Ok(opened) => own = opened,
                Err(error) if is_stop(&error) => return Ok(stopped(shell)),
                Err(error) => {
                    // As in the original, those behind it are not read.
                    status = failed(shell, &[file], &error);
                    break;
                }
            }
            own.as_raw_fd()
        };
        if let Some(ended) = cutter.read(shell, from)? {
            return Ok(ended);
        }
    }
    if let (Some(name), Some(fields)) = (array, cutter.fields) {
        if !put_list(shell, name, fields)? {
            return Ok(1);
        }
    }
    Ok(status)
}

/// The ranges of a list in their order, without those that touch others.
fn ranges(list: &[u8]) -> Result<Vec<(usize, usize)>, Bytes> {
    if list.iter().all(|&b| b == b',') {
        return Err(b"missing list of positions".to_vec());
    }
    let mut ranges = Vec::new();
    for part in list.split(|&b| b == b',') {
        let wrong = |rest: &[u8]| Err([rest, b": invalid list value"].concat());
        let number = |text: &[u8]| -> Option<usize> {
            // Blanks can be around it.
            let text = std::str::from_utf8(text).ok()?.trim_matches([' ', '\t']);
            let digits = text.strip_prefix('+').unwrap_or(text);
            let whole = digits.bytes().all(|b| b.is_ascii_digit());
            let number: i32 = digits.parse().ok().filter(|_| whole)?;
            usize::try_from(number).ok().filter(|&number| number > 0)
        };
        let dash = part.iter().position(|&b| b == b'-');
        let (first, last) = match dash {
            None if part.is_empty() => continue,
            None => match number(part) {
                Some(only) => (only, only),
                None => return wrong(part),
            },
            Some(dash) => {
                let first = match part[..dash].trim_ascii() {
                    b"" => 1,
                    text => match number(text) {
                        Some(first) => first,
                        None => return wrong(part),
                    },
                };
                let last = match &part[dash + 1..] {
                    b"" => usize::MAX,
                    text => match number(text) {
                        Some(last) => last,
                        None => return wrong(text),
                    },
                };
                (first, last)
            }
        };
        if first <= last {
            ranges.push((first, last));
        }
    }
    ranges.sort_unstable();
    let mut joined: Vec<(usize, usize)> = Vec::new();
    for (first, last) in ranges {
        match joined.last_mut() {
            Some(before) if first <= before.1.saturating_add(1) => before.1 = before.1.max(last),
            _ => joined.push((first, last)),
        }
    }
    Ok(joined)
}

struct Cutter {
    ranges: Vec<(usize, usize)>,
    kind: u8,
    delimiter: u8,
    strict: bool,
    /// The elements of the array of -a.
    fields: Option<Vec<Bytes>>,
    text: Bytes,
}

const ROOM: usize = 1 << 16;

impl Cutter {
    /// Cut the lines of a file. Gives the status if the command ends with it.
    fn read(&mut self, shell: &mut Shell, from: i32) -> Flow<Option<i32>> {
        let mut room = vec![0; ROOM];
        let mut line = Vec::new();
        loop {
            let count = match take(shell, from, &mut room)? {
                Ok(count) => count,
                Err(error) if is_stop(&error) => return Ok(Some(stopped(shell))),
                // As in the original, a directory and a closed input have no lines.
                Err(_) => 0,
            };
            let mut rest = &room[..count];
            while let Some(end) = bu_bytes::find_byte(rest, b'\n') {
                if line.is_empty() {
                    self.line(shell, &rest[..end]);
                } else {
                    line.extend_from_slice(&rest[..end]);
                    self.line(shell, &line);
                    line.clear();
                }
                rest = &rest[end + 1..];
            }
            line.extend_from_slice(rest);
            if count == 0 && !line.is_empty() {
                self.line(shell, &line);
            }
            let text = std::mem::take(&mut self.text);
            let result = put(shell, &text, 1)?;
            if result.is_err() {
                return Ok(Some(finish(shell, b"cut", result)));
            }
            if count == 0 {
                return Ok(None);
            }
        }
    }

    fn line(&mut self, shell: &Shell, line: &[u8]) {
        let mut found: Vec<&[u8]> = Vec::new();
        let mut between: &[u8] = &[self.delimiter];
        match self.kind {
            b'f' if !line.contains(&self.delimiter) => {
                if self.strict {
                    return;
                }
                found.push(line);
            }
            b'f' => {
                let mut wanted = self.ranges.iter().peekable();
                for (place, field) in (1..).zip(line.split(|&b| b == self.delimiter)) {
                    while wanted.next_if(|(_, last)| *last < place).is_some() {}
                    match wanted.peek() {
                        Some((first, _)) if *first <= place => found.push(field),
                        Some(_) => {}
                        None => break,
                    }
                }
            }
            b'b' => {
                between = b"";
                for &(first, last) in &self.ranges {
                    let own = line.get(first - 1..last.min(line.len()));
                    found.extend(own);
                }
            }
            _ => {
                between = b"";
                let mut wanted = self.ranges.iter().peekable();
                for (place, (start, unit)) in (1..).zip(shell.charset().unit_indices(line)) {
                    while wanted.next_if(|(_, last)| *last < place).is_some() {}
                    match wanted.peek() {
                        Some((first, _)) if *first <= place => {
                            found.push(&line[start..start + Unit::width(unit)]);
                        }
                        Some(_) => {}
                        None => break,
                    }
                }
            }
        }
        let Some(fields) = &mut self.fields else {
            for (i, part) in found.iter().enumerate() {
                if i > 0 {
                    self.text.extend_from_slice(between);
                }
                self.text.extend_from_slice(part);
            }
            self.text.push(b'\n');
            return;
        };
        let parts = match self.kind {
            b'f' => found.into_iter().map(<[u8]>::to_vec).collect(),
            _ => vec![found.concat()],
        };
        for (place, part) in parts.into_iter().enumerate() {
            match fields.get_mut(place) {
                Some(own) => *own = part,
                None => fields.push(part),
            }
        }
    }
}
