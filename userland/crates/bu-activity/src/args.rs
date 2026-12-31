//! The options of sar and of the programs that keep and export its records.
use super::*;
use activity::{Choice, Items, ACTIVITIES};
use std::iter::Peekable;

type Words = Peekable<std::vec::IntoIter<OsString>>;

#[derive(Default)]
pub(super) struct Args {
    /// How many days ago the file of sar -N is.
    pub days: Option<u32>,
    pub format: Option<u8>,
    pub flags: Vec<u8>,
    pub values: BTreeMap<u8, Vec<u8>>,
    pub operands: Vec<OsString>,
    pub numbers: Vec<u32>,
    pub dec: usize,
    pub human: bool,
    pub pretty: bool,
    /// The times of day that -s and -e chose, in seconds, or the times since the epoch.
    pub from: Option<u64>,
    pub until: Option<u64>,
    pub choice: Choice,
    pub extra: Extra,
}
/// The words of sadf -O.
#[derive(Default)]
pub(super) struct Extra {
    pub autoscale: bool,
    /// The set of colors: bwcol or customcol.
    pub gray: bool,
    pub custom: bool,
    pub debug: bool,
    pub height: Option<u32>,
    pub oneday: bool,
    pub packed: bool,
    pub showidle: bool,
    pub showinfo: bool,
    pub showtoc: bool,
    pub skipempty: bool,
    pub hertz: Option<u32>,
}
impl Extra {
    fn parse(&mut self, list: &[u8]) -> Result<()> {
        for word in list.split(|&b| b == b',').filter(|word| !word.is_empty()) {
            let (word, value) = match word.iter().position(|&b| b == b'=') {
                Some(at) => (&word[..at], Some(&word[at + 1..])),
                None => (word, None),
            };
            let number = || -> Result<u32> { parse(value.unwrap_or_default()) };
            let flag = match word {
                b"height" => {
                    self.height = Some(number()?);
                    continue;
                }
                b"hz" => {
                    let hertz = Some(number()?).filter(|n| *n > 0);
                    self.hertz = Some(hertz.ok_or_else(bad)?);
                    continue;
                }
                b"autoscale" => &mut self.autoscale,
                b"bwcol" => &mut self.gray,
                b"customcol" => &mut self.custom,
                b"debug" => &mut self.debug,
                b"oneday" => &mut self.oneday,
                b"packed" => &mut self.packed,
                b"showidle" => &mut self.showidle,
                b"showinfo" => &mut self.showinfo,
                b"showtoc" => &mut self.showtoc,
                b"skipempty" => &mut self.skipempty,
                _ => return Err(bad()),
            };
            if value.is_some() {
                return Err(bad());
            }
            *flag = true;
        }
        Ok(())
    }
}
impl Args {
    pub fn has(&self, flag: u8) -> bool {
        self.flags.contains(&flag)
    }
    pub fn value(&self, flag: u8) -> Option<&[u8]> {
        self.values.get(&flag).map(Vec::as_slice)
    }
    pub fn interval(&self) -> u32 {
        self.numbers.first().copied().unwrap_or(0)
    }
    pub fn count(&self) -> u32 {
        let without = if self.interval() == 0 { 1 } else { u32::MAX };
        self.numbers.get(1).copied().unwrap_or(without)
    }
    pub fn parse(name: &str, args: Vec<OsString>) -> Result<Self> {
        let mut o = Self {
            dec: 2,
            ..Self::default()
        };
        let mut args = args.into_iter().peekable();
        // The options of sar follow -- in those of sadf.
        let mut reports = matches!(name, "sar" | "sa2");
        while let Some(arg) = args.next() {
            let word = arg.as_bytes();
            if word == b"--" && name == "sadf" && !reports {
                reports = true;
            } else if !word.is_empty() && word.iter().all(u8::is_ascii_digit) {
                o.numbers.push(parse(word)?);
            } else if word.len() < 2 || word[0] != b'-' {
                o.operands.push(arg);
            } else if name == "sadf" && word[1..].iter().all(u8::is_ascii_digit) {
                o.days = Some(parse(&word[1..])?);
            } else if reports {
                let end = word.iter().position(|&b| b == b'=').unwrap_or(word.len());
                // These choose how sar writes, or what it reads.
                let other = [
                    &b"--dec"[..],
                    b"--human",
                    b"--pretty",
                    b"-D",
                    b"-f",
                    b"-i",
                    b"-o",
                    b"-t",
                ];
                if name == "sadf"
                    && (other.contains(&&word[..end]) || word[1..].iter().all(u8::is_ascii_digit))
                {
                    return Err(bad());
                }
                o.report(word, &mut args)?;
            } else if name == "sadf" {
                o.export(word, &mut args)?;
            } else {
                o.collect(word, &mut args)?;
            }
        }
        if o.numbers.len() > 2
            || o.numbers.get(1) == Some(&0)
            || o.numbers.len() == 2 && o.interval() == 0
        {
            return Err(bad());
        }
        // The objects of -J have nothing that is about the file.
        if name == "sadf" && o.has(b'H') && o.format == Some(b'J') {
            return Err(io::Error::other("-H does not go with -J"));
        }
        let saved = o.has(b'f') || o.days.is_some() || o.numbers.is_empty();
        o.choice.live = name == "sar" && !saved;
        Ok(o)
    }
    /// An option of sadc.
    fn collect(&mut self, word: &[u8], args: &mut Words) -> Result<()> {
        for (i, &flag) in word[1..].iter().enumerate() {
            match flag {
                b'D' | b'F' | b'f' | b'L' => self.flags.push(flag),
                b'C' | b'S' => {
                    let rest = &word[i + 2..];
                    let value = match rest {
                        b"" => args.next().ok_or_else(bad)?.as_bytes().to_vec(),
                        _ => rest.to_vec(),
                    };
                    if value.is_empty() {
                        return Err(bad());
                    }
                    self.flags.push(flag);
                    // Each -S adds to those before it.
                    if let (b'S', Some(list)) = (flag, self.values.get_mut(&flag)) {
                        list.extend([b",", &value[..]].concat());
                        break;
                    }
                    self.values.insert(flag, value);
                    break;
                }
                _ => return Err(bad()),
            }
        }
        Ok(())
    }
    /// An option of sadf itself.
    fn export(&mut self, word: &[u8], args: &mut Words) -> Result<()> {
        match word {
            b"-P" => {
                let list = args.next().ok_or_else(bad)?;
                self.choice.cpus = Some(Items::processors(list.as_bytes())?);
            }
            b"-O" => {
                let list = args.next().ok_or_else(bad)?;
                self.extra.parse(list.as_bytes())?;
            }
            b"-s" | b"-e" => self.time(word[1], args)?,
            _ if word.starts_with(b"--") => self.list(word)?,
            _ => {
                for &flag in &word[1..] {
                    match flag {
                        b'c' | b'd' | b'g' | b'J' | b'j' | b'p' | b'r' | b'x'
                            if self.format.is_none() =>
                        {
                            self.format = Some(flag);
                        }
                        b'C' | b'H' | b'h' => self.flags.push(flag),
                        b'T' | b't' | b'U' if ![b'T', b't', b'U'].iter().any(|&f| self.has(f)) => {
                            self.flags.push(flag);
                        }
                        b'l' => {
                            let text = format!("-{}: not supported", char::from(flag));
                            return Err(io::Error::other(text));
                        }
                        _ => return Err(bad()),
                    }
                }
            }
        }
        Ok(())
    }
    /// An option that names the items of a report, such as --dev=sda.
    fn list(&mut self, word: &[u8]) -> Result<()> {
        let at = word.iter().position(|&b| b == b'=').ok_or_else(bad)?;
        let (option, value) = (&word[..at], &word[at + 1..]);
        let c = &mut self.choice;
        match option {
            _ if value.is_empty() => return Err(bad()),
            b"--dev" => c.devices = Some(Items::names(value)),
            b"--iface" => c.interfaces = Some(Items::names(value)),
            b"--fs" => c.filesystems = Some(Items::names(value)),
            b"--int" => c.interrupts = Some(Items::numbers(value)),
            _ => return Err(bad()),
        }
        Ok(())
    }
    /// An option of sar.
    fn report(&mut self, word: &[u8], args: &mut Words) -> Result<()> {
        if word[1..].iter().all(u8::is_ascii_digit) {
            self.days = Some(parse(&word[1..])?);
            return Ok(());
        }
        if let Some(value) = word.strip_prefix(b"--dec=") {
            self.dec = parse(value)?;
            return if self.dec > 2 { Err(bad()) } else { Ok(()) };
        }
        if word.starts_with(b"--") {
            match word {
                b"--human" => self.human = true,
                b"--pretty" => self.pretty = true,
                _ => return self.list(word),
            }
            return Ok(());
        }
        // Those with a value stand alone.
        let next_is = |args: &mut Words, list: &[&str]| {
            args.next_if(|arg| list.iter().any(|item| arg == *item))
        };
        match word {
            b"-u" => self.choice.all_cpu = next_is(args, &["ALL"]).is_some(),
            b"-r" => self.choice.all_memory |= next_is(args, &["ALL"]).is_some(),
            b"-F" => self.choice.mounts |= next_is(args, &["MOUNT"]).is_some(),
            b"-I" => {
                let sum = next_is(args, &["ALL", "SUM"]).is_some_and(|keyword| keyword == "SUM");
                self.choice.sum |= sum;
            }
            b"-n" | b"-m" => {
                let list = args.next().ok_or_else(bad)?;
                return self.keywords(word, list.as_bytes());
            }
            b"-q" => {
                let known = |arg: &OsString| {
                    let known = [&b"CPU"[..], b"IO", b"MEM", b"LOAD", b"PSI", b"ALL"];
                    arg.as_bytes()
                        .split(|&b| b == b',')
                        .all(|item| known.contains(&item))
                };
                let list = args.next_if(known).unwrap_or("LOAD".into());
                return self.keywords(word, list.as_bytes());
            }
            b"-P" => {
                let list = args.next().ok_or_else(bad)?;
                self.choice.cpus = Some(Items::processors(list.as_bytes())?);
                return Ok(());
            }
            b"-j" => {
                let kind = args.next().ok_or_else(bad)?;
                self.choice.persistent = Some(match kind.as_bytes() {
                    b"SID" => b"SID".to_vec(),
                    kind => disk::persistent_kind(kind)?,
                });
                self.pretty = true;
                return Ok(());
            }
            b"-i" => {
                let seconds: u32 = parse(args.next().ok_or_else(bad)?.as_bytes())?;
                if seconds == 0 {
                    return Err(bad());
                }
                self.flags.push(b'i');
                self.values.insert(b'i', seconds.to_string().into_bytes());
                return Ok(());
            }
            b"-s" | b"-e" => return self.time(word[1], args),
            b"-f" | b"-o" => {
                let file = |arg: &OsString| {
                    let name = arg.as_bytes();
                    !name.starts_with(b"-") && !name.iter().all(u8::is_ascii_digit)
                };
                self.flags.push(word[1]);
                if let Some(path) = args.next_if(file) {
                    self.values.insert(word[1], path.as_bytes().to_vec());
                }
                return Ok(());
            }
            _ => (),
        }
        for &flag in &word[1..] {
            match flag {
                b'A' => (self.choice.every, self.choice.all_cpu) = (true, true),
                b'C' | b'D' | b't' | b'x' => self.flags.push(flag),
                b'h' => (self.human, self.pretty) = (true, true),
                b'p' => self.pretty = true,
                b'z' => self.choice.busy = true,
                b'q' => {
                    self.choice.asked.insert("-q LOAD");
                }
                _ => {
                    if flag == b'u' && word.len() > 2 {
                        // The last -u decides, and ALL is no part of this one.
                        self.choice.all_cpu = false;
                    }
                    let option = ACTIVITIES.iter().map(|a| a.option);
                    let option = option
                        .into_iter()
                        .find(|name| name.as_bytes() == [b'-', flag]);
                    self.choice.asked.insert(option.ok_or_else(bad)?);
                }
            }
        }
        Ok(())
    }
    /// The keywords of -m, -n, or -q.
    fn keywords(&mut self, option: &[u8], list: &[u8]) -> Result<()> {
        let options = || ACTIVITIES.iter().map(|a| a.option);
        for item in list.split(|&b| b == b',') {
            if item == b"ALL" {
                let mut start = option.to_vec();
                start.push(b' ');
                let all = options().filter(|name| name.as_bytes().starts_with(&start));
                self.choice.added.extend(all);
            } else if (option, item) == (b"-q", b"PSI") {
                self.choice.asked.extend(["-q CPU", "-q IO", "-q MEM"]);
            } else {
                let name = [option, item].join(&b' ');
                let name = options().find(|option| option.as_bytes() == name);
                self.choice.asked.insert(name.ok_or_else(bad)?);
            }
        }
        Ok(())
    }
    /// The time of -s or -e: HH:MM, HH:MM:SS, or ten digits for the seconds since the epoch.
    fn time(&mut self, flag: u8, args: &mut Words) -> Result<()> {
        let seconds = |text: &[u8]| -> Option<u64> {
            if text.len() == 10 && text.iter().all(u8::is_ascii_digit) {
                return parse(text).ok();
            }
            let parts: Vec<u64> = text
                .split(|&b| b == b':')
                .map(|part| parse(part).ok().filter(|_| part.len() == 2))
                .collect::<Option<_>>()?;
            match parts[..] {
                [h, m] if h < 24 && m < 60 => Some(h * 3600 + m * 60),
                [h, m, s] if h < 24 && m < 60 && s < 60 => Some(h * 3600 + m * 60 + s),
                _ => None,
            }
        };
        let given = args.next_if(|arg| seconds(arg.as_bytes()).is_some());
        let given = given.and_then(|arg| seconds(arg.as_bytes()));
        let (place, without) = match flag {
            b's' => (&mut self.from, 8),
            _ => (&mut self.until, 18),
        };
        *place = Some(given.unwrap_or(without * 3600));
        self.flags.push(flag);
        Ok(())
    }
}
