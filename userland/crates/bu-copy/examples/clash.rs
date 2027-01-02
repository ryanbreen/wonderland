//! Random trees and random commands of cp, mv, ln, and install, with names that some disks take for
//! one. After each command, the contents say whether a file was lost.
//!
//!     clash PROGRAMS FROM TO COUNT SEED [same OTHERS | errors STRACE]
//!
//! PROGRAMS is the folder with the four, and FROM and TO are folders on the disks that sources and
//! destinations are on. `same` runs the programs of OTHERS too, and wants the same result from them,
//! which is right where the disk tells all names apart. `errors` runs each command with one call that
//! fails, by the option inject of STRACE. It prints each command that did something wrong.
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::Write,
    os::unix::fs::{symlink, MetadataExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, SystemTime},
};

/// A generator of Marsaglia's kind (xorshift).
struct Random(u64);
impl Random {
    fn below(&mut self, most: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % most
    }
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
    fn pick<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len())]
    }
}

/// The spellings of a row are one name on one disk or another.
const NAMES: &[&[&str]] = &[
    &["File", "file", "FILE"],
    &["Caf\u{e9}", "CAF\u{c9}", "Cafe\u{301}"],
    &["Stra\u{df}e", "STRASSE", "strasse"],
    &["Long name.text", "LONGNA~1.TEX", "long NAME.text"],
    &["x", "x.", "x.\u{200b}", "X\u{200b}.", "x.\u{ad}"],
];
fn name(r: &mut Random) -> String {
    let row = r.pick(NAMES);
    r.pick(row).to_owned() + r.pick(&["", "", "", "", "~", ".~1~", ".~2~"])
}
/// As in bu-copy, but for these names alone.
fn key(name: &str) -> String {
    let name = name.replace(['\u{200b}', '\u{ad}'], "").to_lowercase();
    let name = name.trim_end_matches('.');
    let name = name.replace('\u{df}', "ss").replace("e\u{301}", "\u{e9}");
    name.replace("longna~1.tex", "long name.text")
}
fn keys(path: &Path) -> String {
    let parts = path
        .components()
        .map(|c| key(&c.as_os_str().to_string_lossy()));
    parts.collect::<Vec<_>>().join("/")
}

#[derive(Clone, Debug)]
enum Item {
    Dir,
    File(String, u64),
    Hard(PathBuf),
    Link(PathBuf),
}
type Tree = Vec<(PathBuf, Item)>;

fn grow(r: &mut Random, at: &Path, depth: usize, count: &mut usize, tree: &mut Tree) {
    for _ in 0..r.below(6) + usize::from(depth == 0) {
        let path = at.join(name(r));
        *count += 1;
        let files: Vec<_> = tree
            .iter()
            .filter(|(_, item)| matches!(item, Item::File(..)))
            .collect();
        let item = match r.below(10) {
            0 | 1 if depth < 2 => Item::Dir,
            2 if !files.is_empty() => Item::Hard(files[r.below(files.len())].0.clone()),
            3 => Item::Link(format!("{}t/{}", "../".repeat(depth + 1), r.below(3)).into()),
            _ => Item::File(format!("text {count}"), 1 + r.below(3) as u64),
        };
        let inner = matches!(item, Item::Dir);
        tree.push((path.clone(), item));
        if inner {
            grow(r, &path, depth + 1, count, tree);
        }
    }
}
/// Make what the disk has room for: another spelling of an earlier name is left out.
fn plant(root: &Path, tree: &Tree) {
    for (path, item) in tree {
        let path = root.join(path);
        let _ = match item {
            Item::Dir => fs::create_dir(path),
            Item::File(text, time) => fs::File::create_new(path).and_then(|mut file| {
                file.write_all(text.as_bytes())?;
                file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(*time))
            }),
            Item::Hard(to) => fs::hard_link(root.join(to), path),
            Item::Link(to) => symlink(to, path),
        };
    }
}
/// What is below a folder: F and the text, L and the target, or D.
fn look(root: &Path) -> BTreeMap<PathBuf, String> {
    let mut found = BTreeMap::new();
    let mut rest = vec![root.to_owned()];
    while let Some(dir) = rest.pop() {
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            // The FAT driver of macOS can list a file that it does not find by that name.
            let Ok(meta) = path.symlink_metadata() else {
                let name = path.strip_prefix(root).unwrap().to_owned();
                found.insert(name, "?".to_owned());
                continue;
            };
            let what = if meta.is_dir() {
                rest.push(path.clone());
                "D".to_owned()
            } else if meta.is_symlink() {
                format!("L{}", fs::read_link(&path).unwrap().display())
            } else {
                format!("F{}", fs::read_to_string(&path).unwrap_or_default())
            };
            found.insert(path.strip_prefix(root).unwrap().to_owned(), what);
        }
    }
    found
}

struct Order {
    program: &'static str,
    options: Vec<String>,
    sources: Vec<PathBuf>,
    /// The sources are in the destination.
    inside: bool,
    absolute: bool,
    /// The name of the destination below `out`, with -T.
    only: Option<PathBuf>,
}
impl Order {
    fn has(&self, all: &[&str]) -> bool {
        self.options.iter().any(|o| all.contains(&o.as_str()))
    }
    fn backs_up(&self) -> bool {
        self.options
            .iter()
            .any(|o| o == "-b" || o.starts_with("--backup"))
    }
}
fn order(r: &mut Random, from: &Path, to: &Path) -> Order {
    let program = r.pick(&["cp", "cp", "mv", "ln", "install"]);
    let inside = r.one_in(5);
    let (root, tops) = match inside {
        true => (to, &["out"][..]),
        false => (from, &["a", "b"][..]),
    };
    let mut options: Vec<String> = Vec::new();
    let mut add = |r: &mut Random, one_in: usize, all: &[&str]| {
        if r.one_in(one_in) {
            options.push(r.pick(all).to_owned());
        }
    };
    add(
        r,
        2,
        &[
            "-b",
            "--backup=simple",
            "--backup=existing",
            "--backup=numbered",
        ],
    );
    match program {
        "cp" => {
            add(r, 1, &["-r", "-r", "-r", "-a", "-d", "-f"]);
            add(r, 6, &["-n", "-u", "--update=none"]);
            add(r, 6, &["-l", "-s", "--attributes-only"]);
            add(r, 5, &["-f", "--remove-destination"]);
            add(r, 5, &["--keep-directory-symlink"]);
            add(r, 8, &["--parents"]);
            add(r, 4, &["-v", "-p"]);
        }
        "mv" => {
            add(r, 6, &["-n", "-u", "-f"]);
            add(r, 4, &["-v"]);
        }
        "ln" => {
            add(r, 2, &["-s"]);
            add(r, 2, &["-f"]);
            add(r, 4, &["-n", "-d", "-L", "-P"]);
        }
        _ => add(r, 4, &["-C", "-p", "-D", "-v"]),
    }
    let all: Vec<PathBuf> = tops
        .iter()
        .flat_map(|top| {
            let found = look(&root.join(top));
            found.into_keys().map(move |path| Path::new(top).join(path))
        })
        .collect();
    let single = all.is_empty() || r.one_in(4);
    let mut sources = Vec::new();
    for _ in 0..if single { 1 } else { 1 + r.below(4) } {
        sources.push(
            match all.is_empty() || !inside && r.one_in(3) {
                true => r.pick(tops).to_owned() + if single { "" } else { "/." },
                false => all[r.below(all.len())].to_str().unwrap().to_owned(),
            }
            .into(),
        );
    }
    let only = single.then(|| match r.one_in(3) && !inside {
        true => PathBuf::new(),
        false => name(r).into(),
    });
    if single {
        options.push("-T".to_owned());
        options.retain(|o| o != "--parents");
    }
    let absolute = r.one_in(3) || options.iter().any(|o| o == "-s");
    Order {
        program,
        options,
        sources,
        inside,
        absolute,
        only,
    }
}

/// Where the command puts each file of the sources, below `out`, and its text.
fn places(order: &Order, root: &Path) -> Vec<(PathBuf, Option<String>)> {
    let mut places = Vec::new();
    for source in &order.sources {
        let bare = source.to_str().unwrap();
        let base = match (&order.only, bare.ends_with("/.")) {
            (Some(only), _) => only.clone(),
            _ if order.has(&["--parents"]) => match order.absolute {
                true => root.join(source).strip_prefix("/").unwrap().to_owned(),
                false => source.clone(),
            },
            (_, true) => PathBuf::new(),
            _ => source.file_name().unwrap().into(),
        };
        let at = root.join(source);
        let text = |what: String| what.strip_prefix('F').map(str::to_owned);
        let meta = at.symlink_metadata();
        if meta.is_ok_and(|meta| meta.is_dir()) {
            let all = look(&at).into_iter();
            places.extend(all.map(|(path, what)| (base.join(path), text(what))));
            places.push((base, None));
        } else {
            places.push((
                base,
                fs::read_to_string(&at).ok().filter(|_| !at.is_symlink()),
            ));
        }
    }
    places
}

struct Lab {
    programs: PathBuf,
    from: PathBuf,
    to: PathBuf,
}
impl Lab {
    fn fresh(&self, source: &Tree, dest: &Tree) {
        for (root, tops) in [
            (&self.from, &["a", "b", "t"][..]),
            (&self.to, &["out", "t"]),
        ] {
            let _ = fs::remove_dir_all(root);
            for top in tops {
                fs::create_dir_all(root.join(top)).unwrap();
            }
            for n in 0..3 {
                let text = format!("outer {n} {}", tops.len());
                fs::write(root.join("t").join(n.to_string()), text).unwrap();
            }
        }
        plant(&self.from, source);
        plant(&self.to, dest);
    }
    fn run(&self, programs: &Path, order: &Order, fails: Option<(&str, &str)>) -> (i32, String) {
        let root = if order.inside { &self.to } else { &self.from };
        let program = programs.join(order.program);
        let mut command = match fails {
            Some((strace, call)) => {
                let mut command = Command::new(strace);
                command
                    .args(["-o", "/dev/null", "-e", &format!("inject={call}")])
                    .arg(program);
                command
            }
            None => Command::new(program),
        };
        command.args(&order.options).arg("--");
        for source in &order.sources {
            match order.absolute {
                true => {
                    // A dot at the end stays, as the command looks at it.
                    command.arg(format!("{}/{}", root.display(), source.display()));
                }
                false => _ = command.arg(source),
            }
        }
        let mut out = self.to.join("out");
        if let Some(only) = order
            .only
            .as_ref()
            .filter(|only| !only.as_os_str().is_empty())
        {
            out.push(only);
        }
        let done = command
            .arg(out)
            .current_dir(root)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let text = [&done.stdout[..], &done.stderr].concat();
        (
            done.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&text).into_owned(),
        )
    }
    fn all(&self) -> [BTreeMap<PathBuf, String>; 2] {
        [look(&self.from), look(&self.to)]
    }
}

fn texts(found: &[BTreeMap<PathBuf, String>; 2]) -> BTreeSet<&str> {
    found
        .iter()
        .flat_map(BTreeMap::values)
        .filter_map(|what| what.strip_prefix('F'))
        .collect()
}

/// What is wrong with the result, if something is.
fn judge(
    order: &Order,
    places: &[(PathBuf, Option<String>)],
    reach: &BTreeSet<String>,
    short: &BTreeSet<PathBuf>,
    before: &[BTreeMap<PathBuf, String>; 2],
    lab: &Lab,
    status: i32,
) -> Result<(), String> {
    let after = lab.all();
    let left = texts(&after);
    let sources: BTreeSet<&str> = places
        .iter()
        .filter_map(|(_, text)| text.as_deref())
        .collect();
    let own: BTreeSet<&PathBuf> = places.iter().map(|(path, _)| path).collect();
    let twice = own.len() < places.len();
    // A source that is at its destination already gives way to the next one, as any file there,
    // and so does one with another name that a source is written to.
    let stays = |text: &str| {
        let files = before[1]
            .iter()
            .filter(|(_, what)| what.strip_prefix('F') == Some(text));
        let written = files.map(|(path, _)| {
            let name = path.strip_prefix("out").map(keys).unwrap_or_default();
            places.iter().filter(|(path, _)| keys(path) == name).count()
        });
        written.sum::<usize>() > 1
    };
    for text in &sources {
        let gives_way = order.program == "ln" && twice || status != 0 && stays(text);
        if !left.contains(text) && !(order.inside && gives_way) {
            return Err(format!("the source with {text:?} is lost"));
        }
    }
    let empties = order.has(&["--attributes-only"]);
    let keeps = order.has(&["-n", "--update=none"]) && order.program != "ln";
    let came: BTreeSet<String> = places.iter().map(|(path, _)| keys(path)).collect();
    // A link that was there can lead a copy to another file. One that the command made does not.
    let through = before[1].iter().any(|(path, what)| {
        let below = path.strip_prefix("out").map(keys);
        what.starts_with('L') && below.is_ok_and(|path| came.contains(&path))
    });
    // A file with more than one name goes when one of them is written.
    let mut gone = BTreeMap::new();
    for (path, what) in before.iter().flatten() {
        let Some(text) = what.strip_prefix('F').filter(|text| !left.contains(text)) else {
            continue;
        };
        let may = gone.entry(text).or_insert(Err(path));
        let Ok(path) = path.strip_prefix("out") else {
            if through && !order.backs_up() && !keeps {
                *may = Ok(())
            }
            continue;
        };
        let name = keys(path);
        let numbered = order.has(&["--backup=numbered"]);
        // The earlier backup of a file that the command replaces.
        let old = name.strip_suffix('~').is_some_and(|of| {
            let of = key(of);
            let counts = order.has(&["-b", "--backup=existing"]) && reach.contains(&of);
            came.contains(&of) && !counts
        });
        let replaced = match order.backs_up() {
            true => old && !numbered,
            false => came.contains(&name) || short.contains(path),
        };
        if !keeps && replaced {
            *may = Ok(())
        }
    }
    for (text, may) in gone {
        may.map_err(|path| format!("{path:?} with {text:?} is lost"))?
    }
    // A link to itself has no text, and what has moved does not move again with its folder.
    let loops = order.inside && order.has(&["-s"]);
    let nested = order.sources.iter().any(|source| {
        order.program == "mv"
            && order
                .sources
                .iter()
                .any(|other| other != source && other.starts_with(source))
    });
    if status != 0 || keeps || empties || loops || nested || order.has(&["-u"]) {
        return Ok(());
    }
    let there = look(&lab.to);
    // Everything has come, unless another source has the very same name.
    for (path, text) in places {
        let Some(text) = text else { continue };
        let at = match path.as_os_str().is_empty() {
            true => lab.to.join("out"),
            false => lab.to.join("out").join(path),
        };
        let found = fs::read_to_string(at).unwrap_or_default();
        let mut same = places.iter().filter(|(other, _)| {
            // The later backup of another source can have the name.
            let backup = || format!("{}~", other.display()) == path.to_string_lossy();
            other == path || order.backs_up() && backup()
        });
        // With numbers, each has a name of its own.
        let saved = order.has(&["--backup=numbered"])
            && (order.has(&["-s"]) || there.values().any(|what| what[1..] == *text));
        // A file there with more than one name has what came last.
        let linked = before[1].iter().any(|(old, what)| {
            let at = old.strip_prefix("out").map(keys);
            at.is_ok_and(|at| at == keys(path))
                && before[1].values().filter(|other| *other == what).count() > 1
        });
        // The link to a second source of the very same name takes the place of one to a folder.
        let top = path.components().next().map(|c| Path::new(c.as_os_str()));
        let relinked = order.program == "ln"
            && places.iter().filter(|(other, _)| Some(other.as_path()) == top).count() > 1;
        if found != *text
            && !saved
            && !linked
            && !relinked
            && !same
                .any(|(at, other)| at != path || other.as_ref().is_none_or(|text| *text == found))
        {
            return Err(format!(
                "{path:?} has {found:?} and not {text:?}, and the status is 0"
            ));
        }
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let [programs, from, to, count, seed, more @ ..] = &args[..] else {
        panic!("clash PROGRAMS FROM TO COUNT SEED [same OTHERS | errors STRACE]");
    };
    let lab = Lab {
        programs: programs.into(),
        from: Path::new(from).join("clash-from"),
        to: Path::new(to).join("clash-to"),
    };
    let (count, seed): (u64, u64) = (count.parse().unwrap(), seed.parse().unwrap());
    let (mut wrong, mut refused, mut fine) = (0, 0, 0);
    let first = if count == 0 { seed } else { 1 };
    for run in first..=count.max(first) {
        let start = if count == 0 {
            seed
        } else {
            seed * 1_000_000 + run
        };
        let mut r = Random(start.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        r.below(1);
        let (mut source, mut dest, mut number) = (Tree::new(), Tree::new(), 0);
        for top in ["a", "b"] {
            grow(&mut r, Path::new(top), 0, &mut number, &mut source);
        }
        // A file of the second tree can have the name of a link of the first.
        let twins = source.iter().filter_map(|(path, item)| match item {
            Item::Link(_) => Some(Path::new("b").join(path.strip_prefix("a").ok()?)),
            _ => None,
        });
        for (n, path) in twins.collect::<Vec<_>>().into_iter().enumerate() {
            if r.one_in(2) {
                source.push((path, Item::File(format!("twin {n}"), 2)));
            }
        }
        grow(&mut r, Path::new("out"), 0, &mut number, &mut dest);
        lab.fresh(&source, &dest);
        let order = order(&mut r, &lab.from, &lab.to);
        let root = if order.inside { &lab.to } else { &lab.from };
        let places = places(&order, root);
        let before = lab.all();
        // Files with numbered backups, as this disk finds them by the names of all their sources.
        let has = |path: &Path| {
            let path = lab.to.join("out").join(path);
            (1..3).any(|n| PathBuf::from(format!("{}.~{n}~", path.display())).exists())
        };
        let (with, without): (Vec<_>, Vec<_>) = places.iter().partition(|(path, _)| has(path));
        let without: BTreeSet<_> = without.iter().map(|(path, _)| keys(path)).collect();
        let reach = with.iter().map(|(path, _)| keys(path));
        let reach = reach.filter(|name| !without.contains(name)).collect();
        // Files that FAT also finds by a short name that a source has.
        let id = |path: PathBuf| path.symlink_metadata().ok().map(|m| (m.dev(), m.ino()));
        let out = lab.to.join("out");
        let found: BTreeSet<_> = places
            .iter()
            .filter_map(|(path, _)| id(out.join(path)))
            .collect();
        let there = look(&out).into_keys();
        let short = there.filter(|path| id(out.join(path)).is_some_and(|id| found.contains(&id)));
        let short = short.collect();
        let call;
        let fails = match more {
            [what, strace] if what == "errors" => {
                let calls = [
                    "newfstatat",
                    "statx",
                    "openat",
                    "getdents64",
                    "readlinkat",
                    "fstat",
                ];
                call = format!(
                    "{}:error={}:when={}",
                    r.pick(&calls),
                    r.pick(&["EIO", "EACCES"]),
                    1 + r.below(25)
                );
                Some((&**strace, &*call))
            }
            _ => None,
        };
        let (status, said) = lab.run(&lab.programs, &order, fails);
        let mut result = judge(&order, &places, &reach, &short, &before, &lab, status);
        if let [what, others] = more {
            if what == "same" {
                let after = lab.all();
                lab.fresh(&source, &dest);
                let other = lab.run(Path::new(others), &order, None);
                // APFS takes the two forms of an accent for one name also where it goes by case.
                let accents = |tree: &Tree| {
                    tree.iter()
                        .any(|(path, _)| path.to_string_lossy().contains('\u{301}'))
                };
                let one = cfg!(target_os = "macos") && (accents(&source) || accents(&dest));
                // These refuse what the others do with a loss.
                let refused = said.contains("just-created");
                let one = one || refused && other.0 == 0;
                // For a link in the way they can have other words.
                let words = said == other.1 || refused && other.1.contains("just-created");
                if !one && (status != other.0 || !words || after != lab.all()) {
                    result = Err(format!("another result: {} {}", other.0, other.1));
                }
            }
        }
        match status {
            0 => fine += 1,
            _ if said.contains("just-created") => refused += 1,
            _ => {}
        }
        let why = match result {
            Err(why) => {
                wrong += 1;
                Some(why)
            }
            // The run that was asked for is shown in any case.
            Ok(()) => (count == 0).then(|| "nothing is wrong".to_owned()),
        };
        if let Some(why) = why {
            println!(
                "{start}: {} {:?} {:?} to {:?}{}{}{}\n  {why}\n  status {status} {said}",
                order.program,
                order.options,
                order.sources,
                order.only,
                if order.inside { ", inside" } else { "" },
                if order.absolute { ", absolute" } else { "" },
                fails
                    .map(|(_, call)| format!(", {call}"))
                    .unwrap_or_default()
            );
            if count == 0 {
                for (before, after) in before.iter().zip(lab.all()) {
                    println!("  before {before:?}");
                    let less = |a: &BTreeMap<PathBuf, String>, b: &BTreeMap<PathBuf, String>| {
                        a.iter()
                            .filter(|(path, what)| b.get(*path) != Some(what))
                            .map(|e| format!("{e:?}"))
                            .collect::<Vec<_>>()
                            .join(" ")
                    };
                    println!(
                        "  new {}\n  gone {}",
                        less(&after, before),
                        less(before, &after)
                    );
                }
            }
        }
    }
    let same = lab.from.metadata().unwrap().dev() == lab.to.metadata().unwrap().dev();
    println!(
        "{} runs{}: {fine} with status 0, {refused} refused as just-created, {wrong} wrong",
        count.max(1),
        if same {
            ""
        } else {
            " from one disk to another"
        }
    );
}
