//! The start of a conversation: what both sides agree on, and what the client tells ahead of the list.
use crate::{
    debug::{self, tell},
    convert::{self, Convert},
    link::{In, Out},
    options::{Delete, Names, Options, Result},
    rules::{Rules, Side},
    say::{Quit, Say, Shown},
    time, trust,
};
use bu_rsync::{
    plan::{self, can, Agreed, Squeeze, Sum},
    wire::{number, Source},
};

/// The newest version, which this rsync speaks, and the oldest.
pub const NEWEST: i32 = 32;
const OLDEST: i32 = 27;
/// What the other side tells ahead of the lists, all rules or all names, takes no more than this.
const MOST: usize = 1 << 30;
pub const SUMS: &str = "xxh128 xxh3 xxh64 md5 md4 sha1";
pub const SQUEEZES: &str = "zstd lz4 zlibx zlib";

/// The options as they change what is sent. PULL means that the server has the files.
fn wire(o: &Options, pull: bool) -> plan::Options {
    plan::Options {
        server_sends: pull,
        recursive: o.recursive,
        links: o.links,
        devices: o.devices,
        specials: o.specials,
        owner: o.owner,
        group: o.group,
        hard_links: o.hard_links,
        checksum: o.checksum,
        atimes: o.atimes > 0,
        acls: o.acls,
        xattrs: o.xattrs > 0,
        dry: o.dry,
        compress: o.compress > 0,
        delete: o.delete != Delete::No,
        delete_excluded: o.delete_excluded,
        prune: o.prune,
        numeric: o.numeric,
        iconv: o.iconv.is_some(),
        append: o.append > 0,
        verify: o.append > 1,
        remove_source: o.remove_source,
        missing: o.delete_missing,
        ..plan::Options::default()
    }
}

/// Find the character set of --iconv. Without that option a client goes by the environment.
pub fn convert(o: &mut Options) -> Result<()> {
    if let Some(name) = &o.iconv {
        let ours = name.split(|b| *b == b',').next().unwrap_or_default();
        o.convert = Some(Convert::new(ours)?);
    }
    Ok(())
}

/// Say with -vv which character set the names of this side are in.
pub fn tell_charset(o: &Options, role: &str, say: &Say) {
    if let (Some(name), true) = (&o.iconv, o.debug.has(debug::ICONV, 1)) {
        let name = match name.split(|b| *b == b',').next().unwrap_or_default() {
            b"" | b"." => Shown(convert::locale_name().as_bytes()),
            name => Shown(name),
        };
        say.show(format!("[{role}] charset: {name}\n").as_bytes());
    }
}

/// Look at the names that the options have for sums and compressions, ahead of all else.
pub fn check(o: &Options) -> Result<()> {
    if o.acls && !cfg!(any(target_os = "linux", target_os = "breenix")) {
        let said = "rsync: this system has no access control lists of this kind (--acls)".to_owned();
        return Err(Quit::saying(4, "main.c(1886)", said));
    }
    for name in o.sum_choice.iter().flat_map(|names| names.split(',')) {
        if name != "auto" && Sum::named(name).is_none() {
            return Err(Quit::saying(4, "checksum.c(157)", format!("unknown checksum name: {}", Shown(name.as_bytes()))));
        }
    }
    if let Some(name) = o.compress_choice.as_ref().filter(|name| Squeeze::named(name).is_none()) {
        return Err(Quit::saying(4, "compat.c(190)", format!("unknown compress name: {}", Shown(name.as_bytes()))));
    }
    if let Some(protocol) = o.protocol {
        if protocol > NEWEST {
            let text = format!("--protocol must be no more than {NEWEST} on the Client.");
            return Err(Quit::saying(2, "compat.c(639)", text));
        }
        if protocol < OLDEST {
            let text = format!("--protocol must be at least {OLDEST} for this rsync.");
            return Err(Quit::saying(2, "compat.c(635)", text));
        }
    }
    Ok(())
}
/// The names of a kind that this side offers. A variable can choose among them, with `&` between a client's
/// and a server's.
fn offer(variable: &str, all: &str, server: bool) -> String {
    let every = format!("{all} none");
    let Some(wanted) = std::env::var(variable).ok().filter(|wanted| !wanted.trim().is_empty()) else {
        return if server { every } else { all.to_owned() };
    };
    let mut sides = wanted.split('&');
    let first = sides.next().unwrap_or_default();
    let mine = if server { sides.next().unwrap_or(first) } else { first };
    let names: Vec<&str> = mine.split_whitespace().filter(|name| every.split(' ').any(|one| one == *name)).collect();
    if names.is_empty() { "INVALID".into() } else { names.join(" ") }
}

/// Whether this side can speak to one with the version THEIRS, in the version SHARED.
pub fn check_version(theirs: i32, shared: i32) -> Result<()> {
    if !(20..=40).contains(&theirs) {
        let text = "protocol version mismatch -- is your shell clean?\n(see the rsync manpage for an explanation)";
        return Err(Quit::saying(2, "compat.c(625)", text));
    }
    if shared < OLDEST {
        let text = format!("The other rsync speaks protocol {shared}, and this one needs {OLDEST} or later.");
        return Err(Quit::saying(2, "compat.c(635)", text));
    }
    Ok(())
}
/// What is agreed on if nothing more is said.
pub fn plain(o: &Options, protocol: i32, pull: bool) -> Agreed {
    let sum = if protocol >= 30 { Sum::Md5 } else { Sum::OldMd4 };
    let squeeze = if o.compress > 0 { Squeeze::Zlib } else { Squeeze::None };
    Agreed { protocol, can: 0, seed: 0, sum, list_sum: sum, seed_last: false, squeeze, options: wire(o, pull) }
}
/// What the options say themselves of sums and compressions.
pub fn choose(o: &Options, a: &mut Agreed) {
    if let Some(choice) = &o.sum_choice {
        let (first, second) = choice.split_once(',').unwrap_or((choice, choice));
        a.sum = Sum::named(first).unwrap_or(a.sum);
        a.list_sum = Sum::named(second).unwrap_or(a.list_sum);
    }
    if let Some(squeeze) = o.compress_choice.as_ref().and_then(|name| Squeeze::named(name)) {
        a.squeeze = squeeze;
    }
    if o.compress_level == Some(0) {
        a.squeeze = a.squeeze.at_zero();
    }
    a.seed_last = o.sum_choice.is_none() && a.can & (can::NAMES | can::SEED_FIRST) == 0;
}

/// Agree on all that the conversation needs. O are this side's options. THEIRS is the version of a daemon, which has
/// told it in its greeting.
/// SAY is there on the side that the user started.
pub fn agree(o: &Options, say: Option<&Say>, pull: bool, theirs: Option<i32>, out: &Out, from: &mut In) -> Result<Agreed> {
    let server = say.is_none();
    let mine = o.protocol.unwrap_or(NEWEST);
    let other = match theirs {
        Some(theirs) => theirs,
        None => {
            out.put(|w| w.int(mine));
            from.get(|r| r.int())?
        }
    };
    let shared = mine.min(other);
    if let Some(say) = say {
        tell!(o, say, PROTO 1, "(Client) Protocol versions: remote={other}, negotiated={shared}");
    }
    check_version(other, shared)?;
    let too_old = |least: i32, name: &str, place: &'static str| {
        let text = format!("{name} requires protocol {least} or higher (negotiated {shared}).");
        Err(Quit::saying(2, place, text))
    };
    let kind = match o.other {
        Some(crate::options::Other::Copy) => "copy",
        Some(crate::options::Other::Link) => "link",
        _ => "compare",
    };
    match () {
        () if shared < 30 && o.acls => return too_old(30, "--acls", "compat.c(672)"),
        () if shared < 30 && o.xattrs > 0 => return too_old(30, "--xattrs", "compat.c(679)"),
        () if shared < 29 && o.fuzzy > 0 => return too_old(29, "--fuzzy", "compat.c(696)"),
        () if shared < 29 && o.prune => return too_old(29, "--prune-empty-dirs", "compat.c(720)"),
        () if shared < 29 && o.inplace && !o.others.is_empty() => return too_old(29, &format!("--{kind}-dest with --inplace"), "compat.c(704)"),
        () if shared < 29 && o.others.len() > 1 => {
            return too_old(29, &format!("Using more than one --{kind}-dest option"), "compat.c(712)");
        }
        () => {}
    }
    let mut a = plain(o, shared, pull);
    if shared >= 30 {
        if server {
            a.can = crate::far::answers(o);
            out.put(|w| w.varint(a.can.cast_signed()));
        } else {
            a.can = from.get(|r| r.varint())?.cast_unsigned();
            if a.can & can::PARTS != 0 && !crate::far::wants_parts(o, pull) {
                return Err(Quit::usage("Incompatible options specified for inc-recursive connection.", "compat.c(785)"));
            }
        }
    }
    let by_itself = a.sum;
    if a.has(can::NAMES) {
        // A batch does not say which one was chosen, so it has the one that needs no word.
        let offer = |variable, all, one: &str| if o.write_batch.is_some() || o.batched { one.to_owned() } else { offer(variable, all, server) };
        let sums = o.sum_choice.is_none().then(|| offer("RSYNC_CHECKSUM_LIST", SUMS, "md5"));
        let squeezes = (o.compress > 0 && o.compress_choice.is_none())
            .then(|| offer("RSYNC_COMPRESS_LIST", SQUEEZES, "zlib"));
        out.put(|w| [&sums, &squeezes].into_iter().flatten().for_each(|names| w.string(names.as_bytes())));
        let mut common = |mine: &str, what: &str| -> Result<String> {
            let other = from.get(|r| Ok(String::from_utf8_lossy(r.string()?).into_owned()))?;
            let found = mine.split(' ').find(|name| other.split(' ').any(|one| one == *name));
            found.filter(|name| *name != "INVALID").map(str::to_owned).ok_or_else(|| {
                let text = match server {
                    true => String::new(),
                    false => {
                        let other = String::from_utf8_lossy(&crate::say::tame(other.as_bytes())).into_owned();
                        format!("Failed to negotiate a {what} choice.\nServer list: {other}\nClient list: {mine}")
                    }
                };
                Quit::saying(4, "compat.c(406)", text)
            })
        };
        let told = say.filter(|_| o.debug.has(debug::NSTR, 1));
        if let Some(names) = &sums {
            let name = common(names, "checksum")?;
            told.iter().for_each(|say| say.line(format_args!("Client negotiated checksum: {name}")));
            a.sum = Sum::named(&name).unwrap_or(by_itself);
            a.list_sum = a.sum;
        }
        if let Some(names) = &squeezes {
            let name = common(names, "compress")?;
            a.squeeze = Squeeze::named(&name).unwrap_or(Squeeze::Zlib);
            let own = match a.squeeze {
                Squeeze::Zstd => 3,
                Squeeze::Lz4 => 0,
                _ => 6,
            };
            let level = o.compress_level.unwrap_or(own);
            told.iter().for_each(|say| say.line(format_args!("Client negotiated compress: {name} (level {level})")));
        }
    }
    choose(o, &mut a);
    if server {
        // Any number will do, so the low half of the time is enough.
        a.seed = o.seed.filter(|seed| *seed != 0).unwrap_or_else(|| (time::now() & 0x7fff_ffff).try_into().unwrap_or(1));
        out.put(|w| w.int(a.seed));
    } else {
        a.seed = from.get(|r| r.int())?;
    }
    // A client without frames cannot tell what went well, so there are frames for that.
    let framed = |server: bool| server || shared >= 30 || pull && o.remove_source;
    out.frames(framed(server));
    if shared < 31 && names_cross(o, server, pull) && server != pull {
        out.names_follow();
    }
    from.frames(framed(!server));
    from.tells = from.daemon && a.protocol >= 31;
    out.live(from.daemon);
    out.count();
    from.mark();
    Ok(a)
}

/// The client tells its rules, or the server reads them.
pub fn rules(a: &Agreed, rules: &mut Rules, client: bool, out: &Out, from: &mut In) -> Result<()> {
    if !a.options.filters(a.protocol) {
        return Ok(());
    }
    if client {
        let (to, excluded) = match a.options.server_sends {
            true => (Side::Sender, false),
            false => (Side::Receiver, a.options.delete_excluded),
        };
        rules.settle(a.protocol);
        let told = rules.told(a.protocol, to, excluded)?;
        out.put(|w| {
            for rule in &told {
                w.int(number(rule.len()));
                w.bytes(rule);
            }
            w.int(0);
        });
        return Ok(());
    }
    let mut all = 0;
    loop {
        let rule = from.get(|r| {
            let size = r.count()?;
            all += size + 1;
            if size > 1 << 16 || all > MOST {
                return r.fault("a filter rule that is too long");
            }
            Ok(r.take(size)?.to_vec())
        })?;
        if rule.is_empty() {
            return Ok(());
        }
        rules.learn(&rule, a.protocol)?;
    }
}

/// The names of a file for --files-from.
fn no_names(file: &[u8], e: &std::io::Error) -> Quit {
    let text = format!("rsync: failed to open files-from file {}: {}", Shown(file), bu_sys::errno::reason(e));
    Quit::usage(text, "main.c(1886)")
}
/// What is in the file of --files-from, before anything else is begun.
pub fn listing(file: &[u8]) -> Result<Vec<u8>> {
    let bytes = match file {
        b"" => Err(std::io::Error::from_raw_os_error(22)),
        b"-" if !crate::wall::stands() => {
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut std::io::stdin(), &mut bytes).map(|_| bytes)
        }
        file => trust::read(file, trust::Want::File).map(|(bytes, _)| bytes),
    };
    bytes.map_err(|e| no_names(file, &e))
}
/// The names of --files-from. If they are only told to the other side, a line that looks like a comment is one of them.
pub fn names(bytes: &[u8], nul: bool, told: bool) -> Vec<Vec<u8>> {
    let ends = |b: &u8| if nul { *b == 0 } else { matches!(b, b'\n' | b'\r') || *b == 0 && told };
    let name = |line: &[u8]| line.split(|b| *b == 0).next().unwrap_or_default().to_vec();
    let names = bytes.split(ends).map(name).filter(|name| !name.is_empty());
    names.filter(|name| told || !matches!(name[0], b'#' | b';')).collect()
}
/// What converts the names of --files-from on their way: they are as they are without --secluded-args.
pub fn named(o: &Options) -> Option<Convert> {
    o.convert.filter(|_| o.secluded == Some(true))
}
/// Say the names to the side that has the files.
pub fn tell_names(a: &Agreed, names: &[Vec<u8>], convert: Option<Convert>, out: &Out) {
    let framed = out.framed();
    if a.protocol < 31 {
        out.frames(false);
    }
    out.put(|w| {
        for name in names {
            w.bytes(&convert::out(convert, name.clone()));
            w.byte(0);
        }
        w.byte(0);
    });
    out.frames(framed);
}
pub fn hear_names(a: &Agreed, convert: Option<Convert>, from: &mut In) -> Result<Vec<Vec<u8>>> {
    let framed = from.framed();
    if a.protocol < 31 {
        from.frames(false);
    }
    let names = until_empty(from, 1 << 16, "a name that is too long")?;
    from.frames(framed);
    Ok(names.into_iter().map(|name| convert::here(convert, name)).collect())
}
/// Texts with a NUL behind each, up to an empty one. None is longer than LONGEST.
pub fn until_empty(from: &mut In, longest: usize, what: &str) -> Result<Vec<Vec<u8>>> {
    let (mut all, mut size) = (Vec::new(), 0);
    loop {
        let text = from.get(|r| {
            let mut text = Vec::new();
            loop {
                match r.byte()? {
                    0 => return Ok(text),
                    _ if text.len() > longest || size + text.len() > MOST => return r.fault(what),
                    b => text.push(b),
                }
            }
        })?;
        if text.is_empty() {
            return Ok(all);
        }
        // Each takes room of its own, too.
        size += text.len() + 32;
        all.push(text);
    }
}
/// Whether the names of --files-from come to this side, or go from it.
pub fn names_cross(o: &Options, server: bool, pull: bool) -> bool {
    match (&o.files_from, server) {
        (None, _) => false,
        // A server hears `-` for the client's file, and the name of its own.
        (Some(Names::Here(name)), true) => if pull { name == b"-" } else { true },
        (Some(Names::There(..)), true) => false,
        (Some(Names::Here(_)), false) => pull,
        (Some(Names::There(..)), false) => !pull,
    }
}
/// The rules that options make by themselves.
pub fn own_rules(o: &mut Options) -> Result<()> {
    if let Some(dir) = o.partial_dir.clone().filter(|dir| !dir.starts_with(b"/")) {
        o.rules.add_made(&[b"-p ", &dir[..], b"/"].concat())?;
    }
    if o.backup && o.backup_dir.is_none() && o.delete != Delete::No && !o.delete_excluded {
        let suffix = o.suffix().to_vec();
        o.rules.add_made(&[b"P *", &suffix[..]].concat())?;
    }
    Ok(())
}
/// With --secluded-args the arguments go ahead of all else, each with a NUL behind it.
pub fn seclude(out: &Out, args: Vec<Vec<u8>>, convert: Option<Convert>) {
    out.put(|w| {
        for arg in std::iter::once(b"rsync".to_vec()).chain(args.into_iter().map(|arg| convert::out(convert, arg))) {
            w.bytes(&arg);
            w.byte(0);
        }
        w.byte(0);
    });
}
/// The server's side of this. The letters that it was started with say nothing that does not come again.
pub fn secluded(from: &mut In, first: &[Vec<u8>]) -> Result<Options> {
    let mut args = until_empty(from, 1 << 20, "an argument that is too long")?;
    if !args.is_empty() {
        args.remove(0);
    }
    let mut o = Options::read(first.iter().cloned().chain(args.iter().cloned()))?;
    convert(&mut o)?;
    if o.convert.is_some() {
        let args = args.into_iter().map(|arg| convert::here(o.convert, arg));
        o = Options::read(first.iter().cloned().chain(args))?;
    }
    o.wild = true;
    Ok(o)
}
/// Find the names that the wildcards of the paths stand for, if no shell has done that.
pub fn expand(o: &Options, paths: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    if !o.wild {
        return paths;
    }
    let mut out = Vec::new();
    for path in paths {
        if !path.iter().any(|b| b"*?[".contains(b)) {
            out.push(path);
            continue;
        }
        let mut found: Vec<Vec<u8>> = vec![Vec::new()];
        for (n, part) in path.split(|b| *b == b'/').enumerate() {
            let mut next = Vec::new();
            for base in &found {
                let join = |name: &[u8]| if n == 0 { name.to_vec() } else { [base, &b"/"[..], name].concat() };
                if !part.iter().any(|b| b"*?[".contains(b)) {
                    next.push(join(part));
                    continue;
                }
                let dir = if n == 0 { &b"."[..] } else if base.is_empty() { b"/" } else { &base[..] };
                let mut names = trust::names(dir);
                names.retain(|name| crate::rules::matches(part, name));
                names.sort();
                next.extend(names.iter().map(|name| join(name)));
            }
            found = next;
        }
        found.retain(|name| trust::is_there(name));
        if found.is_empty() { out.push(path) } else { out.append(&mut found) }
    }
    out
}
