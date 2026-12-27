//! Members become files. A name from an archive can name anything, so it is
//! taken apart here and only its safe parts are used.
use super::members::{damaged, is_text, progress, Data, Guard};
use super::*;
use crate::extract::zip::{in_the_way, trouble, Attributes, Destination, Place, Present};
use std::io::BufRead;

/// A symbolic link that waits for the last file, so that no file goes through it.
struct Link {
    name: Vec<u8>,
    target: Vec<u8>,
    replace: bool,
    owner: Option<(u32, u32)>,
}

/// The targets of all links wait in memory, and may take this many bytes.
const TARGETS_LIMIT: u64 = 64 << 20;

pub(super) struct Extraction {
    dest: Destination,
    links: Vec<Link>,
    /// What is left of `TARGETS_LIMIT`.
    room: u64,
    /// Their names, to look up.
    waiting: BTreeSet<Vec<u8>>,
    /// The user knows that the archive has backslashes for slashes.
    backslashes: bool,
}

/// What to do about a file that is there already.
enum Answer {
    Yes,
    No,
    Rename(Vec<u8>),
    /// There was no new name. Ask from the start.
    Again,
}

/// One line of standard input, without its end. None: there are no more.
fn answer() -> Option<Vec<u8>> {
    let mut line = Vec::new();
    let n = io::stdin().lock().read_until(b'\n', &mut line).ok()?;
    if line.ends_with(b"\n") {
        line.pop();
    }
    (n != 0).then_some(line)
}

/// Ask what to do about `name`, which is there. An answer for all files
/// changes the options.
fn ask(o: &mut Options, talk: &mut Talk, name: &[u8]) -> Result<Answer> {
    loop {
        let name = talk.shown(name);
        let choices = b"? [y]es, [n]o, [A]ll, [N]one, [r]ename: ";
        talk.warn(&[b"replace ", &name, choices])?;
        let Some(line) = answer() else {
            let text = b" NULL\n(EOF or read error, treating as \"[N]one\" ...)\n";
            talk.note(&Note(text.to_vec(), 1))?;
            o.existing = Existing::Keep;
            return Ok(Answer::No);
        };
        match line.first() {
            Some(b'y' | b'Y') => return Ok(Answer::Yes),
            Some(b'n') => return Ok(Answer::No),
            Some(b'A') => {
                o.existing = Existing::Replace;
                return Ok(Answer::Yes);
            }
            Some(b'N') => {
                o.existing = Existing::Keep;
                return Ok(Answer::No);
            }
            Some(b'r' | b'R') => loop {
                talk.warn(&[b"new name: "])?;
                match answer() {
                    None => return Ok(Answer::Again),
                    Some(name) if name.is_empty() => (),
                    // That would be a directory.
                    Some(name) if name.ends_with(b"/") => return Ok(Answer::Again),
                    Some(name) => return Ok(Answer::Rename(name)),
                }
            },
            first => {
                let line = match first {
                    None => b"{ENTER}".to_vec(),
                    _ => talk.shown(&line),
                };
                talk.warn(&[b"error:  invalid response [", &line, b"]\n"])?;
            }
        }
    }
}

/// Does a link's target stay in the extraction directory? It can start with
/// parents, as many as `name` has, and have none behind them. No other link
/// is on the way to its directory, so counting is enough.
fn stays(name: &[u8], target: &[u8]) -> bool {
    let depth = name.iter().filter(|&&b| b == b'/').count();
    let mut parts = target.split(|&b| b == b'/').filter(|p| *p != b"." && !p.is_empty());
    let parents = parts.by_ref().take_while(|p| *p == b"..").count();
    !target.is_empty() && !target.starts_with(b"/") && parents <= depth && parts.all(|p| p != b"..")
}

impl Extraction {
    pub fn new(o: &Options) -> std::result::Result<Self, Note> {
        Ok(Self {
            dest: Destination::new(o.dir.as_deref().unwrap_or_default())?,
            links: Vec::new(),
            room: TARGETS_LIMIT,
            waiting: BTreeSet::new(),
            backslashes: false,
        })
    }

    /// The name of the file that a member called `name` becomes.
    fn mapped(
        &self,
        o: &Options,
        talk: &mut Talk,
        name: &[u8],
        directory: bool,
    ) -> Result<Option<Vec<u8>>> {
        // Without its control characters a part can turn into a parent, or
        // into nothing, so they go first.
        let keep = |b: &u8| o.controls || !b.is_ascii_control();
        let kept: Vec<u8> = name.iter().copied().filter(keep).collect();
        let told = |talk: &Talk| talk.shown(name);
        let nameless = !directory && (kept.is_empty() || kept.ends_with(b"/"));
        if name.starts_with(b"/") {
            let text = [b"warning:  stripped absolute path spec from ", &told(talk)[..], b"\n"];
            talk.note(&Note(text.concat(), 1))?;
        }
        let mut parts: Vec<&[u8]> = Vec::new();
        let mut parents = false;
        for part in kept.split(|&b| b == b'/') {
            match part {
                b"" | b"." => (),
                b".." => parents = true,
                _ => parts.push(part),
            }
        }
        if parents && o.quiet == 0 {
            talk.status = talk.status.max(1);
            let told = shown(name, io::stdout().is_terminal());
            let start = b"warning:  skipped \"../\" path component(s) in ";
            talk.say(&[start, &told, b"\n"])?;
        }
        if let Some(last) = parts.last_mut().filter(|_| !o.versions && !directory) {
            // The version of a VMS file.
            let digits = last.iter().rev().take_while(|b| b.is_ascii_digit()).count();
            if let Some(name) = last[..last.len() - digits].strip_suffix(b";") {
                *last = name;
            }
        }
        if o.junk {
            parts.drain(..parts.len().saturating_sub(1));
        }
        let mapped = parts.join(&b'/');
        if nameless || mapped.is_empty() || mapped.ends_with(b"/") {
            if !directory {
                let text = [b"mapname:  conversion of ", &told(talk)[..], b" failed\n"];
                talk.note(&Note(text.concat(), 2))?;
            }
            return Ok(None);
        }
        Ok(Some(mapped))
    }

    /// Is part of the path a link of this archive?
    fn through_link(&self, name: &[u8], whole: &[u8]) -> Option<Note> {
        let mut ends = (0..name.len()).filter(|&i| name[i] == b'/');
        let link = ends.find(|&i| self.waiting.contains(&name[..i]))?;
        Some(in_the_way(&self.dest.named(&name[..link]), whole))
    }

    pub fn member(
        &mut self,
        o: &mut Options,
        talk: &mut Talk,
        f: &Found,
        data: &mut Data,
        r: &mut (impl Read + Seek),
        archive: &[u8],
    ) -> Result<()> {
        let e = &f.entry;
        let mut raw = e.name.clone();
        if e.creator >> 8 == 0 && raw.contains(&b'\\') && !raw.contains(&b'/') {
            if !std::mem::replace(&mut self.backslashes, true) {
                let archive = talk.shown(archive);
                let end = b" appears to use backslashes as path separators\n";
                let text = [b"warning:  ", &archive[..], end].concat();
                talk.note(&Note(text, 1))?;
            }
            raw.iter_mut().filter(|b| **b == b'\\').for_each(|b| *b = b'/');
        }
        let directory = raw.ends_with(b"/");
        if directory && (o.junk || o.freshen) {
            return Ok(());
        }
        let Some(name) = self.mapped(o, talk, &raw, directory)? else {
            return Ok(());
        };
        if directory {
            return self.directory(o, talk, f, &name);
        }
        let Some((name, place, present)) = self.permitted(o, talk, e, name)? else {
            return Ok(());
        };
        let replace = present != Present::Nothing;
        if e.kind == SYM {
            return self.link(o, talk, data, r, f, name, replace);
        }
        self.file(o, talk, f, data, r, &name, &place, present)
    }

    fn directory(&mut self, o: &Options, talk: &mut Talk, f: &Found, name: &[u8]) -> Result<()> {
        let whole = [name, b"/"].concat();
        let made = match self.through_link(&whole, &whole) {
            Some(note) => Err(note),
            None => self.dest.directory(name, &whole, self.attributes(o, f, true)),
        };
        match made {
            Err(note) => talk.note(&note),
            Ok(true) if o.quiet == 0 => {
                let name = shown(&self.dest.named(&whole), io::stdout().is_terminal());
                talk.say(&[b"   creating: ", &name, b"\n"])
            }
            Ok(_) => Ok(()),
        }
    }

    /// Find the place for a file, and settle what happens to one that is
    /// there. None: the member is left out.
    fn permitted(
        &mut self,
        o: &mut Options,
        talk: &mut Talk,
        e: &Member,
        mut name: Vec<u8>,
    ) -> Result<Option<(Vec<u8>, Place, Present)>> {
        // -f makes no file, except under a name that the user gives.
        let mut create = !o.freshen;
        loop {
            let place = match self.through_link(&name, &name) {
                Some(note) => Err(note),
                None => self.dest.place(&name, &name, create),
            };
            let place = match place {
                Ok(Some(place)) => place,
                Ok(None) => return Ok(None),
                Err(note) => {
                    talk.note(&note)?;
                    return Ok(None);
                }
            };
            let waiting = self.waiting.contains(&name);
            let present = if waiting { Present::Link(false) } else { place.look() };
            if present == Present::Nothing {
                return Ok(create.then_some((name, place, present)));
            }
            if let (true, Present::File(time)) = (o.update, present) {
                // §4.4.6 has times in steps of two seconds.
                let time = if e.modified.is_none() { time + (time & 1) } else { time };
                if time >= e.time(zone()).unwrap_or_default() {
                    return Ok(None);
                }
            }
            let told = self.dest.named(&name);
            if let Present::Link(whole) = present {
                if o.existing != Existing::Replace && o.quiet == 0 && !o.backup {
                    let told = shown(&told, io::stdout().is_terminal());
                    let end: &[u8] = if whole { b".\n" } else { b" with no real file.\n" };
                    talk.say(&[&told, b" exists and is a symbolic link", end])?;
                }
            }
            let answer = match o.existing {
                _ if o.backup => Answer::Yes,
                Existing::Replace => Answer::Yes,
                Existing::Keep => Answer::No,
                Existing::Ask => ask(o, talk, &told)?,
            };
            match answer {
                Answer::Again => (),
                Answer::No => return Ok(None),
                Answer::Rename(new) => match self.mapped(o, talk, &new, false)? {
                    Some(new) => (name, create) = (new, true),
                    None => return Ok(None),
                },
                Answer::Yes => {
                    if present == Present::Directory && !o.backup {
                        let err = io::ErrorKind::IsADirectory.into();
                        talk.note(&trouble("cannot delete old", &told, &err))?;
                        return Ok(None);
                    }
                    if waiting {
                        // The later one of two members with a name counts.
                        self.waiting.remove(&name);
                        self.links.retain(|link| link.name != name);
                        return Ok(Some((name, place, Present::Nothing)));
                    }
                    return Ok(Some((name, place, present)));
                }
            }
        }
    }

    fn attributes(&self, o: &Options, f: &Found, directory: bool) -> Attributes {
        let e = &f.entry;
        let (mode, limited) = e.permissions();
        let level = if directory { 0 } else { 1 };
        let modified = e.time(zone()).filter(|_| o.no_times <= level);
        Attributes {
            mode: mode & if o.special_bits { 0o7777 } else { 0o777 },
            limited,
            owner: f.owner.filter(|_| o.owner),
            recorded: f.owner,
            times: modified.map(|t| (f.accessed.unwrap_or(t), t)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn file(
        &mut self,
        o: &Options,
        talk: &mut Talk,
        f: &Found,
        data: &mut Data,
        r: &mut (impl Read + Seek),
        name: &[u8],
        place: &Place,
        present: Present,
    ) -> Result<()> {
        let e = &f.entry;
        let told = self.dest.named(name);
        let new = match place.create() {
            Ok(new) => new,
            Err(err) => return talk.note(&trouble("cannot create", &told, &err)),
        };
        let open = o.quiet == 0;
        if open {
            let terminal = io::stdout().is_terminal();
            talk.say(&[&progress(o, e, shown(&told, terminal))])?;
            if terminal {
                // A large member takes a while.
                talk.out.flush()?;
            }
        }
        let mut out = Guard::new(new, is_text(o, e));
        let result = data.copy(r, &mut out)?;
        if let Some(err) = out.failed.take() {
            // The next file would not fit either.
            if open {
                talk.say(&[b"\n"])?;
            }
            talk.note(&trouble("cannot write", &told, &err))?;
            return Err(io::Error::other(Exit(50)));
        }
        if let Err(err) = result {
            return damaged(talk, e, &told, open, &err);
        }
        let mut replace = present != Present::Nothing;
        if o.backup && replace {
            if let Err(err) = place.back_up(o.existing == Existing::Replace) {
                return talk.note(&trouble("cannot rename old", &told, &err));
            }
            replace = false;
        }
        let attr = self.attributes(o, f, false);
        let notes = out.out.finish(&self.dest, &attr, &told, replace);
        // The file has its place now. A reader who has seen enough still gets the notes.
        let said = if open { talk.say(&[b"\n"]) } else { Ok(()) };
        let noted = match notes {
            Ok(notes) => notes.iter().try_for_each(|note| talk.note(note)),
            Err(note) => talk.note(&note),
        };
        said.and(noted)
    }

    #[allow(clippy::too_many_arguments)]
    fn link(
        &mut self,
        o: &Options,
        talk: &mut Talk,
        data: &mut Data,
        r: &mut (impl Read + Seek),
        f: &Found,
        name: Vec<u8>,
        replace: bool,
    ) -> Result<()> {
        let e = &f.entry;
        let told = self.dest.named(&name);
        let open = o.quiet == 0;
        let mut target = Vec::new();
        // No system has a longer target, and it stays in memory.
        let result = if e.size > PATH_LIMIT as u64 {
            Err(bad("the target of a symbolic link is too long"))
        } else if let Some(room) = self.room.checked_sub(e.size) {
            self.room = room;
            data.copy(r, &mut target)?
        } else {
            let start = b"error:  no symbolic link ";
            let end = b"\n        The targets of the links have over 64 MiB in all\n";
            let text = [start, &talk.shown(&told)[..], end].concat();
            return talk.note(&Note(text, 2));
        };
        let mismatch = |err: &io::Error| err.get_ref().is_some_and(|e| e.is::<decode::Mismatch>());
        let announce = |talk: &mut Talk| {
            let terminal = io::stdout().is_terminal();
            talk.say(&[&progress(o, e, shown(&told, terminal))])?;
            if result.as_ref().err().is_none_or(mismatch) {
                talk.say(&[b"-> ", &shown(&target, terminal), b" "])?;
            }
            if result.is_ok() {
                talk.say(&[b"\n"])?;
            }
            Ok(())
        };
        // A link that was announced is made, also if the reader has seen enough.
        let mut said = if open { announce(talk) } else { Ok(()) };
        if let Err(err) = &result {
            said = said.and_then(|()| damaged(talk, e, &told, open, err));
            // The reference makes a link with a wrong checksum, too.
            if !mismatch(err) {
                return said;
            }
        }
        if !stays(&name, &target) {
            let [told, target] = [&told, &target].map(|n| talk.shown(n));
            let start = b"error:  no symbolic link ";
            let end = b"\n        The target is outside the extraction directory\n";
            let text = [start, &told[..], b" -> ", &target, end].concat();
            return said.and(talk.note(&Note(text, 2)));
        }
        self.waiting.insert(name.clone());
        self.links.push(Link {
            name,
            target,
            replace,
            owner: f.owner.filter(|_| o.owner),
        });
        said
    }

    /// Make the links, and then complete the directories. Both are done to the end, also when
    /// nobody reads on: `said` is the failure that ended the members, or a line here fails.
    /// Only the notes go out then. The result is the first failure.
    pub fn finish(self, o: &Options, talk: &mut Talk, mut said: Result<()>) -> Result<()> {
        let say = |talk: &mut Talk, said: &mut Result<()>, parts: &[&[u8]]| {
            if o.quiet == 0 && said.is_ok() {
                *said = talk.say(parts);
            }
        };
        let note = |talk: &mut Talk, said: &mut Result<()>, note: &Note| {
            let noted = talk.note(note);
            let quit = |err: &io::Error| {
                let exit = err.get_ref().and_then(|err| err.downcast_ref::<Exit>());
                matches!(exit, Some(Exit(0)))
            };
            if said.is_ok() {
                *said = noted;
            } else if said.as_ref().is_err_and(quit) {
                // It is an answer at a prompt, and says nothing about what fails after it.
                *said = Err(io::Error::other(Exit(note.1)));
            }
        };
        if !self.links.is_empty() {
            say(talk, &mut said, &[b"finishing deferred symbolic links:\n"]);
        }
        for Link {
            name,
            target,
            replace,
            owner,
        } in &self.links
        {
            let told = self.dest.named(name);
            let place = match self.dest.place(name, name, true) {
                Ok(Some(place)) => place,
                Ok(None) => continue,
                Err(reason) => {
                    note(talk, &mut said, &reason);
                    continue;
                }
            };
            let mut result = Ok(());
            if o.backup && *replace {
                result = place.back_up(o.existing == Existing::Replace);
            }
            match result.and_then(|()| place.link(target, *replace, *owner, &told)) {
                Err(err) => note(talk, &mut said, &trouble("cannot create", &told, &err)),
                Ok(kept) => {
                    let terminal = io::stdout().is_terminal();
                    let name = column(shown(&told, terminal));
                    let parts = [b"  ", &name[..], b" -> ", &shown(target, terminal), b"\n"];
                    say(talk, &mut said, &parts);
                    if let Some(reason) = kept {
                        note(talk, &mut said, &reason);
                    }
                }
            }
        }
        for reason in self.dest.finish() {
            note(talk, &mut said, &reason);
        }
        said
    }
}

#[test]
fn only_targets_below_the_directory_stay() {
    for (name, target) in [
        (&b"l"[..], &b"x"[..]),
        (b"a/l", b"../x/y"),
        (b"a/b/l", b"../../x"),
        (b"l", b"./x//y/"),
        (b"a/l", b".."),
    ] {
        assert!(stays(name, target), "{name:?} {target:?}");
    }
    for (name, target) in [
        (&b"l"[..], &b""[..]),
        (b"l", b"/x"),
        (b"l", b".."),
        (b"a/l", b"../../x"),
        (b"a/l", b"x/../y"),
        (b"a/l", b"./.././../x"),
        (b"a/b/l", b"../x/.."),
    ] {
        assert!(!stays(name, target), "{name:?} {target:?}");
    }
}
