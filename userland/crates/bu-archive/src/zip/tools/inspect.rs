use super::*;

const END: &[u8] = b"@ (comment above this line)";
const ARCHIVE: &[u8] = b"@ (zip file comment below this line)";
fn print_note(out: &mut impl Write, note: &[u8]) -> Result<()> {
    if note.is_empty() {
        return Ok(());
    }
    for &b in note {
        if b == b'@' || b == b'\\' {
            out.write_all(b"\\")?
        }
        if b != b'\r' {
            out.write_all(&[b])?
        }
    }
    out.write_all(b"\n")
}
fn comment(lines: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.extend(b"\r\n")
        }
        let mut chars = line.iter().copied();
        while let Some(c) = chars.next() {
            out.push(if c == b'\\' {
                chars.next().unwrap_or(c)
            } else {
                c
            })
        }
    }
    out
}
/// What zipnote -w gets is not what zipnote writes.
fn unusable(why: &str) -> io::Error {
    let line = format!("zipnote error: Invalid comment format ({why})\n");
    fail(bu_sys::messages(), &[line.as_bytes()], 7)
}
impl Archive {
    pub(super) fn notes(&self) -> Result<()> {
        let mut out = bu_sys::stdout();
        for i in &self.items {
            out.write_all(b"@ ")?;
            line(&mut out, &i.entry.name)?;
            print_note(&mut out, &i.entry.comment)?;
            line(&mut out, END)?;
        }
        line(&mut out, ARCHIVE)?;
        print_note(&mut out, &self.comment)
    }
    /// zip's tools take back what notes() writes. A line with @ at its start ends a note,
    /// as the end of the input does.
    pub(super) fn edit(&mut self, data: &[u8]) -> Result<()> {
        let lines: Vec<_> = data
            .split_inclusive(|&b| b == b'\n')
            .map(|s| {
                let s = s.strip_suffix(b"\n").unwrap_or(s);
                s.strip_suffix(b"\r").unwrap_or(s)
            })
            .collect();
        let mut rest = &lines[..];
        let mut next = 0;
        while let Some((&head, tail)) = rest.split_first() {
            if head == ARCHIVE {
                self.comment = comment(tail);
                break;
            }
            let name = head
                .strip_prefix(b"@ ")
                .ok_or_else(|| unusable("unexpected input"))?;
            next += self.items[next..]
                .iter()
                .position(|i| i.entry.name == name)
                .ok_or_else(|| unusable("unknown entry name"))?;
            let e = &mut self.items[next].entry;
            next += 1;
            rest = tail;
            if let Some(new) = rest.first().and_then(|s| s.strip_prefix(b"@=")) {
                if new.is_empty() || new.contains(&0) || new.len() > PATH_LIMIT {
                    return Err(bad("invalid new name"));
                }
                e.name = new.to_vec();
                rest = &rest[1..];
            }
            let end = rest
                .iter()
                .position(|s| s.starts_with(b"@"))
                .unwrap_or(rest.len());
            e.comment = comment(&rest[..end]);
            rest = rest.get(end + 1..).unwrap_or_default();
        }
        Ok(())
    }
    pub(super) fn split(&mut self, dest: &Path, a: &Args) -> Result<()> {
        // As with the reference, no part repeats a program before the archive.
        self.stub = 0;
        let source = self
            .source
            .as_mut()
            .ok_or_else(|| bad("missing original archive"))?;
        let costs: Vec<record::Cost> = self
            .items
            .iter()
            .map(|item| item.cost(source))
            .collect::<Result<_>>()?;
        let overhead = 22 + self.comment.len() as u64;
        // The list of what is where goes next to the first part.
        let mut room = a.room;
        if a.has(b'i') {
            let lines = self.items.iter().map(|i| 7 + i.entry.name.len() as u64);
            room = room.saturating_add(lines.sum());
        }
        let comment = self.comment.len();
        for (i, item) in self.items.iter().enumerate() {
            if record::Part::default().take(i, &costs, comment, a.limit) {
                continue;
            }
            let most = a.limit.saturating_sub(overhead);
            let warning = format!(
                "zipsplit warning: Entry is larger than max split size of: {most}\n\
                 zipsplit warning: use -n to set split size\n\
                 zipsplit error: Entry too big to split, read, or write ("
            );
            let name = shown(&item.entry.name, io::stdout().is_terminal());
            let lines: &[&[u8]] = &[warning.as_bytes(), &name, b")\n"];
            return Err(fail(bu_sys::stdout(), lines, 6));
        }
        // An entry goes to the last part, or to the fullest one that has room for it.
        let fill = |order: &[usize], last_only: bool| {
            let mut parts = vec![record::Part::default(); usize::from(room != 0)];
            for &i in order {
                let start = if last_only {
                    parts.len().saturating_sub(1)
                } else {
                    0
                };
                let taken = |n| if n == 0 { room } else { 0 };
                let limit = |n| a.limit.saturating_sub(taken(n));
                let parts_left = parts.iter().enumerate().skip(start);
                let fullest = parts_left
                    .filter(|(n, part)| part.size() + costs[i].total() + overhead <= limit(*n))
                    .max_by_key(|(n, part)| part.size() + taken(*n));
                let found = fullest.map(|(n, _)| n);
                if !found.is_some_and(|n| parts[n].take(i, &costs, comment, limit(n))) {
                    let mut alone = record::Part::default();
                    alone.take(i, &costs, comment, a.limit);
                    parts.push(alone);
                }
            }
            parts
        };
        let mut order: Vec<_> = (0..self.items.len()).collect();
        let mut parts = fill(&order, true);
        if !a.has(b's') {
            order.sort_by_key(|&i| std::cmp::Reverse(costs[i].total()));
            // The order of the archive stays unless another one saves a part.
            let packed = fill(&order, false);
            if packed.len() < parts.len() {
                parts = packed;
            }
        }
        let used: u64 = costs.iter().map(record::Cost::total).sum();
        let count = parts.len();
        if self.items.is_empty() {
            return Err(bad("empty archive"));
        }
        let test = a.has(b't');
        let mut out = bu_sys::stdout();
        let (needed, made) = (used.div_ceil(a.limit - overhead), count as u64);
        let efficiency = (200 * needed + made) / (2 * made);
        writeln!(
            out,
            "{count} zip files {} be made ({efficiency}% efficiency)",
            if test { "would" } else { "will" }
        )?;
        if test {
            return Ok(());
        }
        let width = count.to_string().len();
        // The names have eight characters at most, and none is that of an archive whose own
        // name goes on with a digit: "reports2" gives "report_1".
        let stem = dest
            .file_stem()
            .ok_or_else(|| bad("invalid archive name"))?
            .as_bytes();
        let stem = stem.split(|&b| b == b'.').find(|part| !part.is_empty()).unwrap_or(stem);
        let length = stem.len().min(8usize.saturating_sub(width));
        let mut start = stem[..length].to_vec();
        if stem.get(length).is_some_and(u8::is_ascii_digit) {
            if let Some(last) = start.last_mut() {
                *last = if *last == b'_' { b'-' } else { b'_' };
            }
        }
        let mut index: Vec<_> = (parts.iter().zip(1..))
            .flat_map(|(part, n)| part.indices.iter().map(move |&i| (i, n)))
            .collect();
        index.sort_unstable();
        let failed = |out, file: &Path, cause: &io::Error| {
            let reason = bu_diag::file_error(cause);
            bu_sys::eprintln!("zipsplit error: {reason}");
            let lines: &[&[u8]] = &[
                b"zipsplit error: Could not create output file (",
                file.as_os_str().as_bytes(),
                b")\n",
            ];
            fail(out, lines, 15)
        };
        let list = a.dir.join("zipsplit.idx");
        let files: Vec<_> = (1..=count)
            .map(|n| {
                let end = format!("{n:0width$}.zip");
                a.dir.join(path(&[&start, end.as_bytes()].concat()))
            })
            .collect();
        // Nothing is written if one of them can't be, as those before it would be lost.
        for file in files.iter().chain(a.has(b'i').then_some(&list)) {
            self.yields(file).map_err(|cause| failed(bu_sys::stdout(), file, &cause))?;
        }
        for (k, (part, file)) in parts.into_iter().zip(files).enumerate() {
            if a.has(b'p') {
                let n = k + 1;
                write!(out, "Insert disk #{n} of {count} and hit return: ")?;
                out.flush()?;
                io::stdin().lock().skip_until(b'\n')?;
            }
            if k == 0 && a.has(b'i') {
                out.write_all(b"creating: ")?;
                line(&mut out, list.as_os_str().as_bytes())?;
                let mut text = Vec::new();
                for &(i, n) in &index {
                    write!(text, "{n:5} ")?;
                    line(&mut text, &self.items[i].entry.name)?;
                }
                // The new file takes the name. An older one can be a link to something else.
                let temp = a.dir.join(format!(".zip-{}", std::process::id()));
                let made = bu_sys::ScratchFile::create_with_mode(temp, 0o666);
                made.and_then(|(guard, mut to)| {
                    to.write_all(&text)?;
                    fs::rename(guard.path(), &list)
                })
                .map_err(|cause| failed(bu_sys::stdout(), &list, &cause))?;
            }
            out.write_all(b"creating: ")?;
            line(&mut out, file.as_os_str().as_bytes())?;
            // After a pause, another disk can be there.
            if let Err(cause) = self.yields(&file) {
                return Err(failed(out, &file, &cause));
            }
            if let Err(e) = self.save(&file, &part.indices, Onto::Another) {
                let Some(Create(cause)) = e.get_ref().and_then(|x| x.downcast_ref()) else {
                    return Err(e);
                };
                return Err(failed(out, &file, cause));
            }
        }
        if a.has(b'p') {
            out.write_all(b"Done.\n")?;
        }
        Ok(())
    }
    /// Whether a part may take the place of `file`. A part of an earlier split goes, but the
    /// archive stays, and so does what is no file or may not be written to.
    fn yields(&self, file: &Path) -> Result<()> {
        let old = match fs::metadata(file) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            old => old?,
        };
        // A pipe would wait for a reader.
        if !old.is_file() || self.source.as_ref().is_some_and(|archive| archive.is(&old)) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        fs::OpenOptions::new().write(true).open(file).map(drop)
    }
}
