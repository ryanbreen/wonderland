//! Which members are meant, and what happens to each: a test, a copy to
//! standard output, or a file.
use super::*;
use crate::zip::directory::OUTPUT_LIMIT;

/// The members that the patterns name.
pub(super) struct Chosen {
    /// Their places in the directory.
    pub places: Vec<usize>,
    /// The patterns, and then the excluded ones, that name no member.
    unmatched: [Vec<Vec<u8>>; 2],
}

impl Chosen {
    /// Name the patterns without a member.
    pub fn complain(&self, talk: &mut Talk) -> Result<()> {
        let heads = [
            &b"caution: filename not matched:  "[..],
            b"caution: excluded filename not matched:  ",
        ];
        for (head, left) in heads.into_iter().zip(&self.unmatched) {
            for pattern in left {
                let pattern = talk.shown(pattern);
                talk.warn(&[head, &pattern, b"\n"])?;
            }
        }
        Ok(())
    }
}

/// The first pattern that fits gets the member, so one given twice is left
/// over once, as in the reference.
pub(super) fn choose(o: &Options, entries: &[Found]) -> Chosen {
    let fits = if o.whole_paths {
        bu_walk::matches_components
    } else {
        bu_walk::matches_bytes
    };
    let mut used = [vec![false; o.patterns.len()], vec![false; o.excluded.len()]];
    let mut find = |which: usize, list: &[Vec<u8>], name: &[u8]| {
        let place = list.iter().position(|p| fits(p, name, o.fold));
        if let Some(i) = place {
            used[which][i] = true;
        }
        place.is_some()
    };
    let mut places = Vec::new();
    for (i, f) in entries.iter().enumerate() {
        let name = &f.entry.name;
        if (o.patterns.is_empty() || find(0, &o.patterns, name)) && !find(1, &o.excluded, name) {
            places.push(i);
        }
    }
    let left = |list: &[Vec<u8>], used: &[bool]| {
        let left = list.iter().zip(used).filter(|(_, used)| !**used);
        left.map(|(p, _)| p.clone()).collect()
    };
    Chosen {
        places,
        unmatched: [left(&o.patterns, &used[0]), left(&o.excluded, &used[1])],
    }
}

/// Why a member can't be decrypted.
#[derive(Clone, Copy)]
enum Locked {
    /// There is no password, and no terminal to ask on.
    Missing,
    Wrong,
}

/// The passwords of an archive's members can differ.
#[derive(Default)]
struct Passwords {
    /// The last answer.
    last: Option<Vec<u8>>,
    /// Why not to ask again.
    stopped: Option<Locked>,
}
impl Passwords {
    fn find(
        &mut self,
        given: Option<&[u8]>,
        talk: &mut Talk,
        r: &mut (impl Read + Seek),
        e: &Member,
        archive: &[u8],
    ) -> Result<std::result::Result<Vec<u8>, Locked>> {
        let mut fits = |password: &[u8]| -> Result<Option<Vec<u8>>> {
            // A program of MS-DOS had code page 850 where Latin-1 is typed.
            let other = survey::to_dos(password);
            for password in [Some(password), other.as_deref()].into_iter().flatten() {
                r.seek(io::SeekFrom::Start(e.offset))?;
                let input = (&mut *r).take(e.compressed);
                if crypt::Opened::new(input, e, Some(password)).is_ok() {
                    return Ok(Some(password.to_vec()));
                }
            }
            Ok(None)
        };
        if let Some(password) = given.or(self.last.as_deref()) {
            if let Some(good) = fits(password)? {
                return Ok(Ok(good));
            }
            if given.is_some() {
                return Ok(Err(Locked::Wrong));
            }
        }
        if let Some(reason) = self.stopped {
            return Ok(Err(reason));
        }
        talk.out.flush()?;
        let [archive, name] = [archive, &e.name].map(|n| shown(n, true));
        let mut prompt = [b"[", &archive[..], b"] ", &name, b" password: "].concat();
        for _ in 0..3 {
            let Ok(answer) = crypt::ask(&prompt) else {
                self.stopped = Some(Locked::Missing);
                return Ok(Err(Locked::Missing));
            };
            let good = fits(&answer)?;
            let empty = answer.is_empty();
            self.last = Some(answer);
            if let Some(good) = good {
                return Ok(Ok(good));
            }
            if empty {
                // It gives up on all that follow.
                self.stopped = Some(Locked::Wrong);
                return Ok(Err(Locked::Wrong));
            }
            prompt = b"password incorrect--reenter: ".to_vec();
        }
        Ok(Err(Locked::Wrong))
    }
}

/// Keeps the failure to write apart from damage to the data.
pub(super) struct Guard<W> {
    pub out: W,
    /// Convert the line ends, §4.4.10: CR LF and CR alone become LF. The end
    /// of file of MS-DOS, Control-Z, goes away.
    pub text: bool,
    /// The last byte was a CR.
    cr: bool,
    pub failed: Option<io::Error>,
}
impl<W> Guard<W> {
    pub fn new(out: W, text: bool) -> Self {
        Self {
            out,
            text,
            cr: false,
            failed: None,
        }
    }
}
impl<W: Write> Write for Guard<W> {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        let mut lines = Vec::new();
        let mut out = data;
        if self.text {
            lines.reserve(data.len());
            for &b in data {
                match b {
                    b'\n' if self.cr => (),
                    b'\r' => lines.push(b'\n'),
                    0x1a => (),
                    _ => lines.push(b),
                }
                self.cr = b == b'\r';
            }
            out = &lines;
        }
        if let Err(err) = self.out.write_all(out) {
            // The kind is enough for the decoder, which only has to stop.
            let kind = err.kind();
            self.failed = Some(err);
            return Err(kind.into());
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> Result<()> {
        self.out.flush()
    }
}

/// Is this member text, to be converted?
pub(super) fn is_text(o: &Options, e: &Member) -> bool {
    match o.text {
        Text::AsIs => false,
        Text::Marked => e.attr & 1 != 0,
        Text::All => true,
    }
}

/// The start of the line about a member that is unpacked: `name` padded, and
/// what -a makes of it.
pub(super) fn progress(o: &Options, e: &Member, name: Vec<u8>) -> Vec<u8> {
    let action = match (e.kind, e.packing()) {
        (SYM, _) if o.mode == Mode::Extract => "linking",
        (_, 0) => "extracting",
        (_, 8 | 9) => "inflating",
        (_, 12) => "bunzipping",
        _ => "unpacking",
    };
    let mut out = format!(" {action:>10}: ").into_bytes();
    out.extend(column(name));
    out.extend_from_slice(b"  ");
    if o.text == Text::Marked && !(o.mode == Mode::Extract && e.kind == SYM) {
        out.extend_from_slice(match (e.size, e.attr & 1) {
            (0, _) => b"[empty] ",
            (_, 0) => b"[binary]",
            _ => b"[text]  ",
        });
    }
    out
}

/// Say what is wrong with a member's data. `open`: the line that has its name
/// is still open.
pub(super) fn damaged(
    talk: &mut Talk,
    e: &Member,
    name: &[u8],
    open: bool,
    err: &io::Error,
) -> Result<()> {
    talk.status = talk.status.max(2);
    let name = talk.shown(name);
    let inner = err.get_ref().and_then(|e| e.downcast_ref());
    if let Some(mismatch) = inner.map(decode::Mismatch::message) {
        let mut start = Vec::new();
        if !open {
            start = column(name);
            start.push(b' ');
        }
        return talk.warn(&[&start, mismatch.as_bytes()]);
    }
    if err.get_ref().is_some_and(|e| e.is::<crypt::Forged>()) {
        // Only this program opens such members, so the words are its own.
        let text = b"  error:  the data do not match their authentication code";
        let start: &[u8] = if open { b"\n" } else { b"" };
        let colon: &[u8] = if open { b"" } else { b"  " };
        let name = if open { b"" } else { &name[..] };
        return talk.warn(&[start, text, colon, name, b"\n"]);
    }
    let verb = match e.packing() {
        0 => "extract",
        6 => "explode",
        8 | 9 => "inflate",
        12 => "bunzip",
        _ => "unpack",
    };
    let what = format!("  error:  invalid compressed data to {verb}");
    let mut end = String::from("\n");
    if err.get_ref().is_some_and(|e| e.is::<decode::WrongSize>()) {
        // The reference takes no notice if the checksum is right, so that a
        // small member of a listing can fill the disk.
        end = format!(": not {} bytes, as the archive says\n", e.size);
    }
    if e.flags & crypt::ENCRYPTED != 0 {
        end.push_str("    (may instead be incorrect password)\n");
    }
    if open {
        talk.warn(&[b"\n", what.as_bytes(), end.as_bytes()])
    } else {
        talk.warn(&[what.as_bytes(), b" ", &name, end.as_bytes()])
    }
}

/// A line about a member that is left out.
fn skipping(talk: &mut Talk, e: &Member, reason: &str) -> Result<()> {
    let name = column(talk.shown(&e.name));
    talk.warn(&[b"   skipping: ", &name, b"  ", reason.as_bytes(), b"\n"])
}

#[derive(Default)]
struct Count {
    done: usize,
    unsupported: usize,
    locked: usize,
}

/// Test, show, or extract the members. The result is the archive's status.
pub(super) fn process(
    o: &mut Options,
    talk: &mut Talk,
    survey: &mut Survey,
    chosen: &Chosen,
    r: &mut (impl Read + Seek),
    archive: &[u8],
    work: &mut Work,
) -> Result<u8> {
    // The archive's own warnings are not a member's.
    let before = std::mem::take(&mut talk.status);
    let mut extraction = None;
    if o.mode == Mode::Extract {
        match Extraction::new(o) {
            Ok(new) => extraction = Some(new),
            Err(note) => {
                talk.note(&note)?;
                return Ok(before.max(talk.status));
            }
        }
    }
    if !survey.locate(r, work, o, talk.terminal())? {
        let text = b"error: invalid zip file with overlapped components (possible zip bomb)\n";
        talk.note(&Note(text.to_vec(), 12))?;
        return Ok(talk.status);
    }
    // Each member keeps to the size that it says, so this is all of the output.
    let sizes = chosen.places.iter().map(|&i| &survey.entries[i]);
    let sizes = sizes.filter(|f| f.unsupported.is_none() && f.flaw.is_none());
    let total = sizes.fold(0, |sum: u64, f| sum.saturating_add(f.entry.size));
    if total > OUTPUT_LIMIT {
        let text = b"error:  the members to unpack have over 16 GiB in all\n";
        talk.note(&Note(text.to_vec(), 2))?;
        return Ok(before.max(talk.status));
    }
    let loud = o.quiet == 0 && o.mode != Mode::Pipe;
    let mut count = Count::default();
    let mut passwords = Passwords::default();
    let mut ready = Vec::new();
    for f in chosen.places.iter().map(|&i| &survey.entries[i]) {
        match &f.unsupported {
            Some(reason) => {
                count.unsupported += 1;
                if loud {
                    skipping(talk, &f.entry, reason)?;
                }
            }
            None => ready.push(f),
        }
    }
    let unpack = || {
        for f in ready {
            let e = &f.entry;
            if let Some(flaw) = &f.flaw {
                talk.note(flaw)?;
                continue;
            }
            for note in &f.notes {
                talk.note(note)?;
            }
            let mut password = None;
            if e.flags & crypt::ENCRYPTED != 0 {
                match passwords.find(o.password.as_deref(), talk, r, e, archive)? {
                    Ok(good) => password = Some(good),
                    Err(Locked::Missing) => {
                        skipping(talk, e, "unable to get password")?;
                        talk.status = talk.status.max(5);
                        continue;
                    }
                    Err(Locked::Wrong) => {
                        count.locked += 1;
                        if loud {
                            skipping(talk, e, "incorrect password")?;
                        }
                        continue;
                    }
                }
            }
            let data = &mut Data {
                entry: e,
                password: password.as_deref(),
                work,
            };
            match &mut extraction {
                Some(extraction) => extraction.member(o, talk, f, data, r, archive)?,
                None if o.mode == Mode::Test => test(o, talk, f, data, r)?,
                None => show(o, talk, data, r)?,
            }
            count.done += 1;
        }
        Ok(())
    };
    let result = unpack();
    if let Some(extraction) = extraction {
        // What is out already gets its links and modes, also after q at a prompt.
        extraction.finish(o, talk, result)?;
    } else {
        result?;
    }
    chosen.complain(talk)?;
    let missed = !chosen.unmatched[0].is_empty();
    let some = !o.patterns.is_empty() || !o.excluded.is_empty();
    let worst = before.max(talk.status);
    if o.mode == Mode::Test && o.quiet < 2 {
        verdict(talk, &count, archive, worst > 1 || missed, some)?;
    }
    Ok(match (worst, &count) {
        (2.., _) => worst,
        _ if missed => 11,
        (_, Count { unsupported: 1.., .. }) => 81,
        (_, Count { locked: 1.., done: 0, .. }) => 82,
        (_, Count { locked: 1.., .. }) => 1,
        _ if chosen.places.is_empty() => 11,
        _ => worst,
    })
}

/// A member's data, and what it takes to get at them.
pub(super) struct Data<'a> {
    entry: &'a Member,
    password: Option<&'a [u8]>,
    work: &'a mut Work,
}
impl Data<'_> {
    /// Copy the data to `out`. The inner result is about the data. The outer
    /// one fails when it makes no sense to go on.
    pub fn copy(
        &mut self,
        r: &mut (impl Read + Seek),
        out: impl Write,
    ) -> Result<std::result::Result<(), io::Error>> {
        let result = self.entry.decode(r, out, self.work, self.password);
        match result {
            Err(err) if self.work.steps > self.work.limit => Err(err),
            result => Ok(result),
        }
    }
}

fn test(
    o: &Options,
    talk: &mut Talk,
    f: &Found,
    data: &mut Data,
    r: &mut (impl Read + Seek),
) -> Result<()> {
    let e = &f.entry;
    let open = o.quiet == 0;
    let name = column(talk.shown(&e.name));
    if open {
        talk.say(&[b"    testing: ", &name, b"  "])?;
    }
    if let Some(damage) = &f.fields {
        if !open {
            talk.say(&[&name, b"  "])?;
        }
        talk.status = talk.status.max(2);
        let start = b"bad extra-field entry:\n      ";
        return talk.say(&[start, damage.as_bytes(), b"\n"]);
    }
    match data.copy(r, io::sink())? {
        Ok(()) if open => talk.say(&[b" OK\n"]),
        Ok(()) => Ok(()),
        Err(err) => damaged(talk, e, &e.name, open, &err),
    }
}

fn show(o: &Options, talk: &mut Talk, data: &mut Data, r: &mut (impl Read + Seek)) -> Result<()> {
    let e = data.entry;
    let open = o.mode == Mode::Show && o.quiet == 0;
    if open {
        let name = shown(&e.name, io::stdout().is_terminal());
        line(&mut talk.out, &progress(o, e, name))?;
    }
    let mut out = Guard::new(&mut talk.out, is_text(o, e));
    let result = data.copy(r, &mut out);
    if let Some(err) = out.failed {
        return Err(err);
    }
    match result? {
        Ok(()) if open => talk.say(&[b"\n"]),
        Ok(()) => Ok(()),
        Err(err) => damaged(talk, e, &e.name, open, &err),
    }
}

/// The last lines of a test.
fn verdict(talk: &mut Talk, count: &Count, archive: &[u8], bad: bool, some: bool) -> Result<()> {
    let files = |n: usize| if n == 1 { "file" } else { "files" };
    let skipped = count.unsupported + count.locked != 0;
    let done = count.done;
    let (start, end) = if bad {
        ("At least one error was detected in ", ".".into())
    } else if done == 0 {
        ("Caution:  zero files tested in ", ".".into())
    } else if talk.status != 0 {
        ("At least one warning-error was detected in ", ".".into())
    } else if some || skipped {
        let end = format!(" for the {done} {} tested.", files(done));
        ("No errors detected in ", end)
    } else {
        ("No errors detected in compressed data of ", ".".into())
    };
    let archive = talk.shown(archive);
    talk.say(&[start.as_bytes(), &archive, end.as_bytes(), b"\n"])?;
    for (n, reason) in [
        (count.unsupported, "unsupported compression or encoding"),
        (count.locked, "incorrect password"),
    ] {
        if n != 0 {
            writeln!(talk.out, "{n} {} skipped because of {reason}.", files(n))?;
        }
    }
    Ok(())
}

#[test]
fn text_gets_unix_line_ends_across_pieces() {
    let mut out = Guard::new(Vec::new(), true);
    for piece in [&b"a\r"[..], b"\nb\rc\r\r", b"\nd\x1ae", b"\x1a\n"] {
        out.write_all(piece).unwrap();
    }
    assert_eq!(out.out, b"a\nb\nc\n\nde\n");
}
