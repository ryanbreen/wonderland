//! The files of rules of FreeBSD, as its pam.conf(5) describes them: four places in an order, the
//! control `binding`, and quotes as a shell has them. What the page leaves open, such as a mistake
//! in a file, lets nobody in.
use crate::{
    code::Code,
    rules::{bytes, Action, Control, Find, Kind, Refused, Rule, Stacks, Step, Target},
};
use std::{fs, io, path::Path};

/// Where rules can be, the first place first. A folder has a file for each service, and in a file
/// each line begins with its service.
const PLACES: [(&str, bool); 4] =
    [("etc/pam.d", true), ("etc/pam.conf", false), ("usr/local/etc/pam.d", true), ("usr/local/etc/pam.conf", false)];
/// The service that stands for each one without rules of its own.
const OTHER: &str = "other";
/// The folders of modules.
const FOLDERS: [&str; 2] = ["/usr/lib", "/usr/local/lib"];
const DEEPEST: usize = 15;
const MOST_RULES: usize = 10_000;

/// Whether this system has rules at all. A place that cannot be told is there.
pub fn governs(root: &Path) -> bool {
    let missing = |name: &str| fs::symlink_metadata(root.join(name)).is_err_and(|e| e.kind() == io::ErrorKind::NotFound);
    PLACES.iter().any(|(name, _)| !missing(name))
}

type Line = Vec<Vec<u8>>;
/// The lines of a file, each as its words. Nothing if a quote is open at the end, or a byte is
/// zero: the file is damaged.
fn lines(text: &[u8]) -> Option<Vec<Line>> {
    let (mut lines, mut line, mut word) = (Vec::new(), Line::new(), None::<Vec<u8>>);
    let mut quote = None;
    let mut bytes = text.iter().copied();
    while let Some(byte) = bytes.next() {
        match (byte, quote) {
            (0, _) => return None,
            (_, Some(own)) if own == byte => quote = None,
            (b'\\', None | Some(b'"')) => match bytes.next()? {
                0 => return None,
                b'\n' => {}
                next => {
                    let word = word.get_or_insert_default();
                    if quote.is_some() && !b"\\\"$`".contains(&next) {
                        word.push(b'\\');
                    }
                    word.push(next);
                }
            },
            (_, Some(_)) => word.get_or_insert_default().push(byte),
            (b'\'' | b'"', None) => {
                quote = Some(byte);
                word.get_or_insert_default();
            }
            (b'#', None) => {
                line.extend(word.take());
                if !bytes.any(|b| b == b'\n') {
                    break;
                }
                lines.push(std::mem::take(&mut line));
            }
            (b'\n', None) => {
                line.extend(word.take());
                lines.push(std::mem::take(&mut line));
            }
            (b' ' | b'\t' | b'\r', None) => line.extend(word.take()),
            _ => word.get_or_insert_default().push(byte),
        }
    }
    line.extend(word);
    lines.push(line);
    lines.retain(|line| !line.is_empty());
    quote.is_none().then_some(lines)
}

fn control(word: &[u8]) -> Option<Control> {
    match word.eq_ignore_ascii_case(b"binding") {
        true => Some(Control::new(
            &[(Code::Success, Action::Done), (Code::NewAuthtokReqd, Action::Done), (Code::Ignore, Action::Ignore)],
            Action::Bad,
        )),
        false => Control::word(word),
    }
}

struct Reader<'a> {
    root: &'a Path,
    find: Find,
    count: usize,
}
impl Reader<'_> {
    /// The lines for a service in the first place that has some.
    fn policy(&self, service: &str) -> Result<Option<(String, Vec<Line>)>, Refused> {
        if service.is_empty() || service.starts_with('.') || service.contains('/') {
            return Ok(None);
        }
        for (name, is_folder) in PLACES {
            let mut path = self.root.join(name);
            if is_folder {
                path.push(service);
            }
            let shown = path.display().to_string();
            let refused = |why: &str| Refused(format!("{shown}: {why}"));
            let Some(text) = bytes(&path).map_err(|error| refused(&bu_diag::file_error(&error)))? else {
                continue;
            };
            let mut all = lines(&text).ok_or_else(|| refused("the file is damaged or cut"))?;
            if !is_folder {
                all.retain(|line| line[0].eq_ignore_ascii_case(service.as_bytes()));
                all.iter_mut().for_each(|line| drop(line.remove(0)));
                if all.is_empty() {
                    continue;
                }
            }
            return Ok(Some((shown, all)));
        }
        Ok(None)
    }
    /// The rules of a service, of one kind or of all. The answer is whether it has a file.
    fn read(&mut self, service: &str, only: Option<Kind>, into: &mut Stacks, depth: usize) -> Result<bool, Refused> {
        let Some((path, lines)) = self.policy(service)? else {
            return Ok(false);
        };
        for line in lines {
            let shown = line.iter().map(|word| word.escape_ascii().to_string()).collect::<Vec<_>>().join(" ");
            let wrong = |what: &str| Refused(format!("{path}: {what}: {shown}"));
            self.count += 1;
            if self.count > MOST_RULES {
                return Err(wrong("too many rules"));
            }
            // "failure to load the specified module (or policy [...]) should not be considered a fatal error".
            let (dash, word) = match line.first().and_then(|word| word.strip_prefix(b"-")) {
                Some(word) => (true, Some(word)),
                None => (false, line.first().map(|word| &word[..])),
            };
            let known = |word: &[u8]| Kind::ALL.into_iter().find(|kind| word.eq_ignore_ascii_case(kind.word().as_bytes()));
            let kind = word.and_then(known).ok_or_else(|| wrong("a type that pam.conf(5) does not have"))?;
            if only.is_some_and(|only| only != kind) {
                continue;
            }
            let [_, flag, name, args @ ..] = &line[..] else {
                return Err(wrong("a rule without a module"));
            };
            let name = String::from_utf8_lossy(name).into_owned();
            if flag.eq_ignore_ascii_case(b"include") {
                if depth >= DEEPEST || !self.read(&name, Some(kind), into, depth + 1)? && !dash {
                    return Err(wrong("cannot include it"));
                }
                continue;
            }
            let control = control(flag).ok_or_else(|| wrong("no control that pam.conf(5) has"))?;
            let bare = match name.rsplit_once('/') {
                None => Some(&name[..]),
                Some((folder, bare)) => FOLDERS.contains(&folder).then_some(bare),
            };
            let target = bare.and_then(self.find).map_or(Target::Unknown, Target::Module);
            // A module that the system has, and we do not, could refuse somebody.
            let there = || match name.contains('/') {
                true => Path::new(&name).symlink_metadata().is_ok(),
                false => FOLDERS.iter().any(|folder| self.root.join(&folder[1..]).join(&name).symlink_metadata().is_ok()),
            };
            if dash && matches!(target, Target::Unknown) && !there() {
                continue;
            }
            let rule = Rule { control, target, name, args: args.to_vec(), quiet: false, chosen: None };
            into.0[kind as usize].push(Step::Rule(rule));
        }
        Ok(true)
    }
}

/// The rules of a service and those of `other`.
pub(crate) fn read(root: &Path, find: Find, service: &str) -> Result<[Stacks; 2], Refused> {
    let mut reader = Reader { root, find, count: 0 };
    let mut both = [Stacks::default(), Stacks::default()];
    let own = service != OTHER && reader.read(service, None, &mut both[0], 0)?;
    if !reader.read(OTHER, None, &mut both[1], 0)? && !own {
        return Err(Refused(format!("no rules for {} and none for {OTHER}", service.escape_debug())));
    }
    Ok(both)
}

#[test]
fn words() {
    let read = |text: &str| {
        let lines = lines(text.as_bytes())?;
        Some(lines.iter().map(|line| line.iter().map(|word| String::from_utf8_lossy(word)).collect::<Vec<_>>().join("|")).collect::<Vec<_>>().join("\n"))
    };
    let is = |text: &str, expected: &str| assert_eq!(read(text).as_deref(), Some(expected), "{text}");
    is("a b\tc # d\n\n  # e\nf", "a|b|c\nf");
    is("a 'b # c' \"d \\\" \\e\" f\\ g h''i ''", "a|b # c|d \" \\e|f g|hi|");
    is("a \\\n b\n", "a|b");
    for damaged in ["a 'b\n", "a \"b", "a \\", "a\0", "\"\\\0\"", "\\\0"] {
        assert_eq!(read(damaged), None, "{damaged:?}");
    }
}
