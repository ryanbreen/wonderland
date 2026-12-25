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
                .ok_or_else(|| bad("invalid note"))?;
            next += self.items[next..]
                .iter()
                .position(|i| i.entry.name == name)
                .ok_or_else(|| bad("unknown member"))?;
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
                .position(|s| *s == END)
                .ok_or_else(|| bad("unterminated note"))?;
            e.comment = comment(&rest[..end]);
            rest = &rest[end + 1..];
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
        let mut parts: Vec<record::Part> = Vec::new();
        let mut order: Vec<_> = (0..self.items.len()).collect();
        if !a.has(b's') {
            order.sort_by_key(|&i| std::cmp::Reverse(costs[i].total()))
        }
        let mut used = 0;
        for i in order {
            let take = |part: &mut record::Part| part.take(i, &costs, self.comment.len(), a.limit);
            let mut alone = record::Part::default();
            if !take(&mut alone) {
                return Err(bad("member too large to split"));
            }
            used += costs[i].total();
            let taken = if a.has(b's') {
                parts.last_mut().is_some_and(take)
            } else {
                parts.iter_mut().any(take)
            };
            if !taken {
                parts.push(alone)
            }
        }
        let count = parts.len();
        if count == 0 {
            return Err(bad("empty archive"));
        }
        let test = a.has(b't');
        let mut out = bu_sys::stdout();
        if !a.has(b'q') {
            let overhead = 22 + self.comment.len() as u64;
            let efficiency = used.div_ceil(a.limit - overhead) * 100 / count as u64;
            writeln!(
                out,
                "{count} zip files {} be made ({efficiency}% efficiency)",
                if test { "would" } else { "will" }
            )?
        }
        if test {
            return Ok(());
        }
        let width = count.to_string().len();
        let stem = dest
            .file_stem()
            .ok_or_else(|| bad("invalid archive name"))?
            .as_bytes();
        for (k, part) in parts.into_iter().enumerate() {
            let mut name = stem[..stem.len().min(8usize.saturating_sub(width))].to_vec();
            name.extend(format!("{:0width$}.zip", k + 1).bytes());
            let file = a.dir.join(path(&name));
            if !a.has(b'q') {
                out.write_all(b"creating: ")?;
                line(&mut out, file.as_os_str().as_bytes())?
            }
            if let Err(e) = self.save(&file, &part.indices, false) {
                let Some(Create(cause)) = e.get_ref().and_then(|x| x.downcast_ref()) else {
                    return Err(e);
                };
                let reason = bu_diag::file_error(cause);
                bu_sys::eprintln!("zipsplit error: {reason}");
                let lines: &[&[u8]] = &[
                    b"zipsplit error: Could not create output file (",
                    file.as_os_str().as_bytes(),
                    b")\n",
                ];
                return Err(fail(out, lines, 15));
            }
        }
        Ok(())
    }
}
