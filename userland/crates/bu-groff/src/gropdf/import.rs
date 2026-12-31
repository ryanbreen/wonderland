//! The first page of another PDF, as a picture in ours.
use super::file::Objects;
use bu_flate::{Unpacker, Work};
use std::collections::HashMap;

/// A PDF's own kinds of values.
#[derive(Clone, Debug, PartialEq)]
enum Object {
    /// Numbers, `true`, `null`, strings, and names, as they are written.
    Plain(Vec<u8>),
    List(Vec<Object>),
    Book(Vec<(Vec<u8>, Object)>),
    Reference(usize),
    Stream(Vec<(Vec<u8>, Object)>, Vec<u8>),
}

/// The deepest values inside of values, and pages inside of groups of pages.
const DEEPEST: usize = 40;
/// The most bytes that a stream may unpack to.
const LARGEST: u64 = 1 << 28;

fn is_space(b: u8) -> bool {
    matches!(b, 0 | b'\t' | b'\n' | 0x0c | b'\r' | b' ')
}

fn is_plain(b: u8) -> bool {
    !is_space(b) && !b"()<>[]{}/%".contains(&b)
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn peek(&self) -> Option<u8> {
        self.data.get(self.at).copied()
    }

    fn skip(&mut self) {
        while let Some(b) = self.peek() {
            if b == b'%' {
                while self.peek().is_some_and(|b| b != b'\n' && b != b'\r') {
                    self.at += 1;
                }
            } else if is_space(b) {
                self.at += 1;
            } else {
                break;
            }
        }
    }

    fn word(&mut self) -> &'a [u8] {
        let start = self.at;
        while self.peek().is_some_and(is_plain) {
            self.at += 1;
        }
        &self.data[start..self.at]
    }

    fn starts(&self, text: &[u8]) -> bool {
        self.data[self.at..].starts_with(text)
    }

    fn number(&mut self) -> Option<usize> {
        self.skip();
        let word = self.word();
        let digits = !word.is_empty() && word.len() < 11 && word.iter().all(u8::is_ascii_digit);
        digits.then(|| word.iter().fold(0, |n, b| n * 10 + usize::from(b - b'0')))
    }

    fn string(&mut self) -> Option<Vec<u8>> {
        let start = self.at;
        let mut depth = 0;
        while let Some(b) = self.peek() {
            self.at += 1;
            match b {
                b'\\' => self.at += 1,
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => (),
            }
            if depth == 0 {
                return Some(self.data.get(start..self.at)?.to_vec());
            }
        }
        None
    }

    fn object(&mut self, depth: usize) -> Option<Object> {
        if depth > DEEPEST {
            return None;
        }
        self.skip();
        Some(match self.peek()? {
            b'(' => Object::Plain(self.string()?),
            b'<' if self.starts(b"<<") => {
                self.at += 2;
                let mut entries = Vec::new();
                loop {
                    self.skip();
                    if self.starts(b">>") {
                        self.at += 2;
                        break Object::Book(entries);
                    }
                    if self.peek()? != b'/' {
                        return None;
                    }
                    self.at += 1;
                    let key = self.word().to_vec();
                    entries.push((key, self.object(depth + 1)?));
                }
            }
            b'<' => {
                let end = self.data[self.at..].iter().position(|b| *b == b'>')?;
                self.at += end + 1;
                Object::Plain(self.data[self.at - end - 1..self.at].to_vec())
            }
            b'[' => {
                self.at += 1;
                let mut list = Vec::new();
                loop {
                    self.skip();
                    if self.peek()? == b']' {
                        self.at += 1;
                        break Object::List(list);
                    }
                    list.push(self.object(depth + 1)?);
                }
            }
            b'/' => {
                self.at += 1;
                Object::Plain([b"/", self.word()].concat())
            }
            _ => {
                let start = self.at;
                if let Some(number) = self.number() {
                    let after = self.at;
                    if self.number().is_some() {
                        self.skip();
                        if self.word() == b"R" {
                            return Some(Object::Reference(number));
                        }
                    }
                    self.at = after;
                } else {
                    self.at = start;
                    self.word();
                }
                if self.at == start {
                    return None;
                }
                Object::Plain(self.data[start..self.at].to_vec())
            }
        })
    }

    /// The value of a numbered object, which can be a stream.
    fn numbered(&mut self) -> Option<Object> {
        let object = self.object(0)?;
        let Object::Book(entries) = object else {
            return Some(object);
        };
        let after = self.at;
        self.skip();
        if !self.starts(b"stream") {
            self.at = after;
            return Some(Object::Book(entries));
        }
        self.at += 6;
        if self.peek() == Some(b'\r') {
            self.at += 1;
        }
        if self.peek() == Some(b'\n') {
            self.at += 1;
        }
        let start = self.at;
        let length = match find(&entries, b"Length") {
            Some(Object::Plain(n)) => std::str::from_utf8(n).ok().and_then(|n| n.parse().ok()),
            _ => None,
        };
        let ends = |end: &usize| {
            let rest = self.data.get(*end..).unwrap_or(&[]);
            let gap = rest.iter().position(|b| !is_space(*b)).unwrap_or(0);
            rest[gap..].starts_with(b"endstream")
        };
        let end = length
            .and_then(|n: usize| start.checked_add(n))
            .filter(ends)
            .or_else(|| {
                let mark = b"endstream";
                let end = self.data[start..]
                    .windows(mark.len())
                    .position(|w| w == mark)?;
                Some(start + end)
            })?;
        self.at = end;
        Some(Object::Stream(entries, self.data[start..end].to_vec()))
    }
}

fn find<'a>(entries: &'a [(Vec<u8>, Object)], key: &[u8]) -> Option<&'a Object> {
    entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// A PDF that was read.
pub(super) struct Source {
    objects: HashMap<usize, Object>,
    page: Vec<(Vec<u8>, Object)>,
    /// Left, low, right, and high.
    area: [f64; 4],
    turned: i64,
}

impl Source {
    pub(super) fn read(data: &[u8]) -> Result<Self, &'static str> {
        if !data[..data.len().min(1024)]
            .windows(5)
            .any(|w| w == b"%PDF-")
        {
            return Err("it is no PDF");
        }
        let mut objects = HashMap::new();
        let mut roots = Vec::new();
        let mut reader = Reader { data, at: 0 };
        while reader.at < data.len() {
            reader.skip();
            let start = reader.at;
            let number = reader.number();
            if let Some(number) = number.filter(|_| reader.number().is_some()) {
                reader.skip();
                if reader.word() == b"obj" {
                    let from = reader.at;
                    match reader.numbered() {
                        Some(object) => _ = objects.insert(number, object),
                        None => reader.at = from,
                    }
                    continue;
                }
            }
            reader.at = start;
            if reader.word() == b"trailer" {
                let from = reader.at;
                match reader.object(0) {
                    Some(Object::Book(entries)) => roots.push(entries),
                    _ => reader.at = from,
                }
            }
            // At least one byte is behind us.
            reader.at = reader.at.max(start + 1);
        }
        let mut source = Self {
            objects,
            page: vec![],
            area: [0.0; 4],
            turned: 0,
        };
        for object in source.objects.values() {
            if let Object::Stream(entries, _) = object {
                if find(entries, b"Type") == Some(&Object::Plain(b"/XRef".to_vec())) {
                    roots.push(entries.clone());
                }
            }
        }
        if roots
            .iter()
            .any(|entries| find(entries, b"Encrypt").is_some())
        {
            return Err("it is encrypted");
        }
        source.unpack_objects();
        let root = roots
            .iter()
            .find_map(|entries| source.book(find(entries, b"Root")?));
        let root = root.ok_or("it has no list of pages")?;
        source.first_page(&root).ok_or("it has no page")?;
        Ok(source)
    }

    /// Take the objects out of the streams that hold them.
    fn unpack_objects(&mut self) {
        let mut found = Vec::new();
        for object in self.objects.values() {
            let Object::Stream(entries, data) = object else {
                continue;
            };
            if find(entries, b"Type") != Some(&Object::Plain(b"/ObjStm".to_vec())) {
                continue;
            }
            let number = |key: &[u8]| self.number(find(entries, key)?);
            let (Some(count), Some(first)) = (number(b"N"), number(b"First")) else {
                continue;
            };
            let Some(data) = self.unpacked(entries, data) else {
                continue;
            };
            let mut head = Reader { data: &data, at: 0 };
            for _ in 0..count as usize {
                let (Some(number), Some(at)) = (head.number(), head.number()) else {
                    break;
                };
                let mut reader = Reader {
                    data: &data,
                    at: (first as usize).saturating_add(at).min(data.len()),
                };
                if let Some(object) = reader.object(0) {
                    found.push((number, object));
                }
            }
        }
        for (number, object) in found {
            self.objects.entry(number).or_insert(object);
        }
    }

    /// The value that an object stands for.
    fn resolved<'a>(&'a self, object: &'a Object) -> Option<&'a Object> {
        match object {
            Object::Reference(number) => match self.objects.get(number)? {
                Object::Reference(_) => None,
                object => Some(object),
            },
            object => Some(object),
        }
    }

    fn number(&self, object: &Object) -> Option<f64> {
        match self.resolved(object)? {
            Object::Plain(text) => {
                let n: f64 = std::str::from_utf8(text).ok()?.parse().ok()?;
                n.is_finite().then_some(n)
            }
            _ => None,
        }
    }

    fn book(&self, object: &Object) -> Option<Vec<(Vec<u8>, Object)>> {
        match self.resolved(object)? {
            Object::Book(entries) => Some(entries.clone()),
            _ => None,
        }
    }

    fn first_page(&mut self, root: &[(Vec<u8>, Object)]) -> Option<()> {
        let mut page = self.book(find(root, b"Pages")?)?;
        for _ in 0..DEEPEST {
            let Some(kids) = find(&page, b"Kids") else {
                break;
            };
            let Some(Object::List(kids)) = self.resolved(kids) else {
                return None;
            };
            let mut next = kids.iter().find_map(|kid| self.book(kid))?;
            // What a group says is for all of its pages.
            for key in [&b"MediaBox"[..], b"CropBox", b"Resources", b"Rotate"] {
                if let (None, Some(value)) = (find(&next, key), find(&page, key)) {
                    next.push((key.to_vec(), value.clone()));
                }
            }
            page = next;
        }
        let area = find(&page, b"CropBox").or(find(&page, b"MediaBox"))?;
        let Object::List(area) = self.resolved(area)? else {
            return None;
        };
        let area: Vec<f64> = area.iter().filter_map(|n| self.number(n)).collect();
        let [a, b, c, d] = area[..] else {
            return None;
        };
        self.area = [a.min(c), b.min(d), a.max(c), b.max(d)];
        if self.area[2] - self.area[0] <= 0.0 || self.area[3] - self.area[1] <= 0.0 {
            return None;
        }
        self.turned = find(&page, b"Rotate")
            .and_then(|n| self.number(n))
            .map_or(0, |n| (n as i64).rem_euclid(360) / 90);
        self.page = page;
        Some(())
    }

    /// Width and height in points.
    pub(super) fn size(&self) -> [f64; 2] {
        let [left, low, right, high] = self.area;
        if self.turned % 2 == 1 {
            [high - low, right - left]
        } else {
            [right - left, high - low]
        }
    }

    /// What a stream holds, when we know how it is packed.
    fn unpacked(&self, entries: &[(Vec<u8>, Object)], data: &[u8]) -> Option<Vec<u8>> {
        let filter = match find(entries, b"Filter").and_then(|f| self.resolved(f)) {
            Some(Object::List(list)) if list.len() > 1 => return None,
            Some(Object::List(list)) => match list.first() {
                Some(filter) => self.resolved(filter),
                None => None,
            },
            filter => filter,
        };
        match filter {
            None => Some(data.to_vec()),
            Some(Object::Plain(name)) if name == b"/FlateDecode" => {
                let mut out = Vec::new();
                let mut work = Work::limited(LARGEST);
                // A stream that is cut off has what came before.
                let done = Unpacker::new().unpack_to(data, &mut out, &mut work);
                (done.is_ok() || !out.is_empty()).then_some(out)
            }
            Some(_) => None,
        }
    }

    /// Put the page among `out`'s objects, with all that it needs, and give its number.
    pub(super) fn copy(&self, out: &mut Objects) -> Result<usize, &'static str> {
        let mut streams = Vec::new();
        let missing = "its page has no contents";
        let contents = find(&self.page, b"Contents").and_then(|c| self.resolved(c));
        match contents {
            Some(Object::List(list)) => {
                streams.extend(list.iter().filter_map(|part| self.resolved(part)));
            }
            Some(one) => streams.push(one),
            // An empty page.
            None => (),
        }
        let [left, low, right, high] = self.area;
        let [wide, tall] = [right - left, high - low];
        let matrix = match self.turned {
            1 => [0.0, -1.0, 1.0, 0.0, -low, wide + left],
            2 => [-1.0, 0.0, 0.0, -1.0, wide + left, tall + low],
            3 => [0.0, 1.0, -1.0, 0.0, tall + low, -left],
            _ => [1.0, 0.0, 0.0, 1.0, -left, -low],
        };
        let numbers = |list: &[f64]| {
            let words = list.iter().map(|n| crate::output::decimal(*n).into_bytes());
            Object::List(words.map(Object::Plain).collect())
        };
        let mut entries = Vec::new();
        let mut entry = |key: &str, value: Object| entries.push((key.as_bytes().to_vec(), value));
        entry("Type", Object::Plain(b"/XObject".to_vec()));
        entry("Subtype", Object::Plain(b"/Form".to_vec()));
        entry("BBox", numbers(&self.area));
        entry("Matrix", numbers(&matrix));
        if let Some(resources) = find(&self.page, b"Resources") {
            entry("Resources", resources.clone());
        }
        let data = match &streams[..] {
            [Object::Stream(own, data)] => {
                for key in [&b"Filter"[..], b"DecodeParms"] {
                    if let Some(value) = find(own, key) {
                        entries.push((key.to_vec(), value.clone()));
                    }
                }
                data.clone()
            }
            streams => {
                let mut whole = Vec::new();
                for stream in streams {
                    let Object::Stream(own, data) = stream else {
                        return Err(missing);
                    };
                    let part = self.unpacked(own, data);
                    whole.extend(part.ok_or("its contents are packed in an unknown way")?);
                    whole.push(b'\n');
                }
                whole
            }
        };
        let mut numbers = HashMap::new();
        let mut waiting = Vec::new();
        let own = out.reserve();
        let object = Object::Stream(entries, data);
        let body = written(&object, &mut |n| {
            self.new_number(n, out, &mut numbers, &mut waiting)
        });
        out.set(own, body);
        while let Some((old, new)) = waiting.pop() {
            let Some(object) = self.objects.get(&old) else {
                continue;
            };
            let body = written(object, &mut |n| {
                self.new_number(n, out, &mut numbers, &mut waiting)
            });
            out.set(new, body);
        }
        Ok(own)
    }

    /// The new number of an object, which is copied later. One that is missing is null.
    fn new_number(
        &self,
        old: usize,
        out: &mut Objects,
        numbers: &mut HashMap<usize, usize>,
        waiting: &mut Vec<(usize, usize)>,
    ) -> Option<usize> {
        if !self.objects.contains_key(&old) {
            return None;
        }
        Some(*numbers.entry(old).or_insert_with(|| {
            let new = out.reserve();
            waiting.push((old, new));
            new
        }))
    }
}

/// An object as text, with new numbers for those that it names.
fn written(object: &Object, number: &mut dyn FnMut(usize) -> Option<usize>) -> Vec<u8> {
    match object {
        Object::Plain(text) => text.clone(),
        Object::Reference(old) => match number(*old) {
            Some(new) => format!("{new} 0 R").into_bytes(),
            None => b"null".to_vec(),
        },
        Object::List(list) => {
            let mut out = b"[".to_vec();
            for (at, item) in list.iter().enumerate() {
                if at > 0 {
                    out.push(b' ');
                }
                out.extend(written(item, number));
            }
            out.push(b']');
            out
        }
        Object::Book(entries) => {
            let mut out = b"<<".to_vec();
            for (key, value) in entries {
                out.push(b'/');
                out.extend_from_slice(key);
                out.push(b' ');
                out.extend(written(value, number));
            }
            out.extend_from_slice(b">>");
            out
        }
        Object::Stream(entries, data) => {
            let mut entries: Vec<_> = entries
                .iter()
                .filter(|(key, _)| key != b"Length")
                .cloned()
                .collect();
            let length = data.len().to_string().into_bytes();
            entries.push((b"Length".to_vec(), Object::Plain(length)));
            let mut out = written(&Object::Book(entries), number);
            out.extend_from_slice(b"\nstream\n");
            out.extend_from_slice(data);
            out.extend_from_slice(b"\nendstream");
            out
        }
    }
}
