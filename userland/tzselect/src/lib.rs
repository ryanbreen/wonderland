//! Interactive time zone selection. Only the confirmed TZ value goes to stdout.
#![forbid(unsafe_code)]
mod coord;
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use bu_time::{Timestamp, Zone as Local};
use coord::Coord;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    fs,
    io::{self, BufRead, IsTerminal, Write},
    os::unix::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};

const OPTIONS: &[Spec] = &[
    Spec::new("c", Some('c'), Arg::Required),
    Spec::new("n", Some('n'), Arg::Required),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
const HELP: &str = "Usage: tzselect [-c LATITUDE+LONGITUDE] [-n COUNT]\n\
Choose a time zone from the installed tables. Supply two signed coordinates\n\
to list the nearest locations. COUNT limits that list (default 10).\n";

fn invalid(arg: &OsStr, message: &str) -> ExitCode {
    let mut err = io::stderr().lock();
    let _ = err
        .write_all(b"tzselect: ")
        .and_then(|_| err.write_all(arg.as_bytes()))
        .and_then(|_| writeln!(err, ": {message}"));
    ExitCode::FAILURE
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::restore_sigpipe();
    let diag = Diagnostics("tzselect");
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    let mut near = None;
    let mut limit = 10;
    for opt in parsed.options {
        let arg = opt.value.unwrap_or_default();
        match opt.name {
            "c" => match Near::parse(arg.as_bytes()) {
                Some(c) => near = Some(c),
                None => return invalid(arg, "invalid coordinates"),
            },
            "n" => match arg.to_str().and_then(|s| s.parse::<usize>().ok()) {
                Some(n) if n > 0 => limit = n,
                _ => return invalid(arg, "invalid limit"),
            },
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => return diag.help(HELP, 0),
        }
    }
    if let Some(arg) = parsed.operands.first() {
        return invalid(arg, "unknown argument");
    }
    let root = std::env::var_os("TZDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/share/zoneinfo"));
    let room = std::env::var("COLUMNS").ok().and_then(|c| c.parse().ok());
    let mut menu = Menu {
        input: io::stdin().lock(),
        output: io::stderr().lock(),
        room: room.filter(|&room| room > 0).unwrap_or(80),
    };
    let result = menu.select(&root, near, limit);
    drop(menu);
    let result = result.and_then(|mut name| {
        if io::stdout().is_terminal() {
            advise(&name)?;
        }
        name.push(b'\n');
        io::stdout().lock().write_all(&name)
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
            // The original ends the line of its prompt here.
            let _ = io::stdout().lock().write_all(b"\n");
            ExitCode::FAILURE
        }
        Err(e) => diag.error(e, 1),
    }
}

/// A table as the locale can show it. Outside UTF-8, the names have a question mark for each
/// letter that is not in ASCII, and are sorted as they are shown.
fn shown(table: Vec<u8>) -> Vec<u8> {
    // Messages have the plain mark there too.
    if bu_quote::marks("’") == "’" {
        return table;
    }
    match String::from_utf8(table) {
        Ok(text) => text
            .chars()
            .map(|c| match c {
                '‘' | '’' => b'\'',
                _ => u8::try_from(c).ok().filter(u8::is_ascii).unwrap_or(b'?'),
            })
            .collect(),
        Err(e) => e.into_bytes(),
    }
}

/// What a row of zone1970.tab or zonenow.tab says.
struct Zone<'a> {
    countries: Vec<&'a [u8]>,
    coord: Coord,
    name: &'a [u8],
    comment: &'a [u8],
}

fn fields(line: &[u8]) -> impl Iterator<Item = &[u8]> {
    line.split(|&b| b == b'\t')
}

fn records(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    data.split(|&b| b == b'\n')
        .filter(|line| !line.is_empty() && !line.starts_with(b"#"))
}

fn listed(list: &[u8]) -> Vec<&[u8]> {
    list.split(|&b| b == b',').collect()
}

impl<'a> Zone<'a> {
    fn parse(row: &'a [u8]) -> Option<Self> {
        let mut fields = fields(row);
        let countries = listed(fields.next()?);
        let coord = Coord::parse(fields.next()?)?;
        let name = fields.next()?;
        if !Path::new(OsStr::from_bytes(name))
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        {
            return None;
        }
        Some(Self {
            countries,
            coord,
            name,
            comment: fields.next().unwrap_or_default(),
        })
    }

    fn area(&self) -> &'a [u8] {
        self.name.split(|&b| b == b'/').next().unwrap_or_default()
    }

    /// The comment tells the zones of a country apart.
    fn region(&self) -> &'a [u8] {
        if self.comment.is_empty() {
            self.name
        } else {
            self.comment
        }
    }

    /// The rules of the zone, from its file.
    fn load(&self, root: &Path) -> io::Result<Local> {
        let data = fs::read(root.join(OsStr::from_bytes(self.name)))?;
        bu_tzif::valid(&data)
            .then(|| Local::tzif(&data).ok())
            .flatten()
            .ok_or_else(|| io::Error::other("invalid zone file"))
    }
}

fn table(data: &[u8]) -> io::Result<Vec<Zone<'_>>> {
    let zones: Vec<_> = records(data).filter_map(Zone::parse).collect();
    if zones.is_empty() {
        return Err(io::Error::other("empty zone table"));
    }
    Ok(zones)
}

/// The tables of the C library's time zones.
struct Atlas<'a> {
    zones: Vec<Zone<'a>>,
    /// The names of the countries by their codes.
    countries: BTreeMap<&'a [u8], &'a [u8]>,
    /// The countries that are elsewhere than the names of their zones say. The lines of
    /// zone1970.tab that start with `#@` list them.
    elsewhere: BTreeMap<&'a [u8], Vec<&'a [u8]>>,
}

impl<'a> Atlas<'a> {
    fn new(zones: &'a [u8], countries: &'a [u8]) -> io::Result<Self> {
        let elsewhere = zones
            .split(|&b| b == b'\n')
            .filter_map(|line| {
                let mut fields = fields(line.strip_prefix(b"#@")?);
                Some((listed(fields.next()?), listed(fields.next()?)))
            })
            .flat_map(|(codes, areas)| {
                let areas = areas.into_iter().map(|a| a.strip_suffix(b"/").unwrap_or(a));
                let areas: Vec<_> = areas.collect();
                codes.into_iter().map(move |code| (code, areas.clone()))
            })
            .collect();
        Ok(Self {
            zones: table(zones)?,
            countries: records(countries)
                .filter_map(|line| {
                    let mut fields = fields(line);
                    Some((fields.next()?, fields.next()?))
                })
                .collect(),
            elsewhere,
        })
    }

    fn country(&self, code: &'a [u8]) -> &'a [u8] {
        self.countries.get(code).copied().unwrap_or(code)
    }

    /// Each continent or ocean with a country on it.
    fn places(&self) -> BTreeSet<(&'a [u8], &'a [u8])> {
        let mut places = BTreeSet::new();
        for zone in &self.zones {
            for &code in &zone.countries {
                match self.elsewhere.get(code) {
                    Some(areas) => places.extend(areas.iter().map(|&area| (area, code))),
                    None => _ = places.insert((zone.area(), code)),
                }
            }
        }
        places
    }

    /// The countries of a zone, for a list of zones from the whole world. The comment
    /// stands for the countries that have other zones too.
    fn location(&self, zone: &Zone<'a>) -> Vec<u8> {
        let mut names: Vec<&[u8]> = vec![];
        for &code in &zone.countries {
            let zones = self.zones.iter().filter(|z| z.countries.contains(&code));
            let name = match zones.count() {
                1 => self.country(code),
                _ => zone.comment,
            };
            if !name.is_empty() && !names.contains(&name) {
                names.push(name);
            }
        }
        if names.is_empty() {
            names.push(zone.name);
        }
        names.join(&b"; "[..])
    }
}

/// The name that the menu has for the first part of the names of zones.
fn area_title(area: &[u8]) -> Vec<u8> {
    match area {
        b"America" => b"Americas".to_vec(),
        b"Arctic" | b"Atlantic" | b"Indian" | b"Pacific" => [area, b" Ocean"].concat(),
        _ => area.to_vec(),
    }
}

/// Whether a value for TZ is complete in itself: a name, an offset, and rules if any.
fn string(value: &[u8]) -> Option<Local> {
    let text = std::str::from_utf8(value).ok()?;
    let offset = match text.strip_prefix('<') {
        Some(name) => name.split_once('>')?.1,
        None => text.trim_start_matches(|c: char| c.is_ascii_alphabetic()),
    };
    if offset.is_empty() {
        return None;
    }
    Local::posix(text).ok()
}

/// Put the choices with their numbers in columns, down and then across, as `select` of
/// Bash does.
fn columns(choices: &[&[u8]], room: usize) -> Vec<u8> {
    let width = |choice: &[u8]| String::from_utf8_lossy(choice).chars().count();
    let digits = choices.len().to_string().len();
    let widest = choices.iter().map(|c| width(c)).max().unwrap_or(0);
    let step = widest + digits + 4;
    let mut rows = choices.len().div_ceil((room / step).max(1));
    // A list that fits in one row is still a column.
    if rows == 1 {
        rows = choices.len();
    }
    let mut text = vec![];
    for row in 0..rows {
        let mut end = 0;
        for (i, choice) in choices.iter().enumerate().skip(row).step_by(rows) {
            let column = i / rows;
            // As far as the next column, in tabs where they fit.
            while end < column * step {
                let tab = (end / 8 + 1) * 8;
                let fits = tab <= column * step;
                text.push(if fits { b'\t' } else { b' ' });
                end = if fits { tab } else { end + 1 };
            }
            // The first column is only as wide as its own numbers.
            let digits = if column == 0 {
                rows.to_string().len()
            } else {
                digits
            };
            text.extend(format!("{:digits$}) ", i + 1).bytes());
            text.extend_from_slice(choice);
            end = column * step + digits + 2 + width(choice);
        }
        text.push(b'\n');
    }
    text
}

/// The time in a zone, in seconds since 1970.
fn tell(zone: &Local, now: i64, format: &str) -> io::Result<String> {
    Timestamp::new(now, 0)
        .and_then(|now| zone.format(now, format))
        .map_err(|_| io::Error::other("the time is out of range"))
}

fn now() -> i64 {
    let passed = SystemTime::now().duration_since(UNIX_EPOCH);
    passed.map_or(0, |passed| passed.as_secs().cast_signed())
}

struct Menu<R, W> {
    input: R,
    output: W,
    room: usize,
}

impl<R: BufRead, W: Write> Menu<R, W> {
    fn read(&mut self) -> io::Result<Vec<u8>> {
        self.output.flush()?;
        let mut value = vec![];
        if self.input.read_until(b'\n', &mut value)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(value.trim_ascii().to_vec())
    }

    fn ask(&mut self, title: &str, choices: &[impl AsRef<[u8]>]) -> io::Result<usize> {
        let choices: Vec<_> = choices.iter().map(AsRef::as_ref).collect();
        if choices.is_empty() {
            return Err(io::Error::other("no matching locations"));
        }
        writeln!(self.output, "{title}")?;
        let menu = columns(&choices, self.room);
        self.output.write_all(&menu)?;
        loop {
            write!(self.output, "#? ")?;
            let answer = self.read()?;
            if answer.is_empty() {
                self.output.write_all(&menu)?;
                continue;
            }
            let number = std::str::from_utf8(&answer).ok();
            let number = number.and_then(|s| s.parse::<usize>().ok());
            if let Some(i) = number.filter(|i| (1..=choices.len()).contains(i)) {
                return Ok(i - 1);
            }
            writeln!(self.output, "Please enter a number in range.")?;
        }
    }

    /// Ask only where there is a choice.
    fn choose(&mut self, title: &str, choices: &[impl AsRef<[u8]>]) -> io::Result<Option<usize>> {
        if choices.len() == 1 {
            return Ok(None);
        }
        self.ask(title, choices).map(Some)
    }

    fn select(&mut self, root: &Path, near: Option<Near>, limit: usize) -> io::Result<Vec<u8>> {
        let zones = fs::read(root.join("zone1970.tab"));
        let zones = zones.or_else(|_| fs::read(root.join("zone.tab")))?;
        let zones = shown(zones);
        let countries = shown(fs::read(root.join("iso3166.tab"))?);
        let atlas = Atlas::new(&zones, &countries)?;
        let mut near = near;
        loop {
            writeln!(
                self.output,
                "Please identify a location so that time zone rules can be set correctly."
            )?;
            let choice = match near.take() {
                Some(near) => self.nearby(root, &atlas, near, limit)?,
                None => self.anywhere(root, &atlas, limit)?,
            };
            if self.confirm(&choice)? {
                return Ok(choice.name);
            }
        }
    }

    fn anywhere(&mut self, root: &Path, atlas: &Atlas, limit: usize) -> io::Result<Choice> {
        let places = atlas.places();
        let mut areas: Vec<_> = places.iter().map(|&(area, _)| area).collect();
        areas.dedup();
        let mut titles: Vec<_> = areas.iter().map(|area| area_title(area)).collect();
        titles.extend(
            [
                "coord - I want to use geographical coordinates.",
                "TZ - I want to specify the timezone using a proleptic TZ string.",
                "time - I know local time already.",
                "now - Like \"time\", but configure only for timestamps from now on.",
            ]
            .map(|title| title.as_bytes().to_vec()),
        );
        let title = "Please select a continent, ocean, \"coord\", \"TZ\", \"time\", or \"now\".";
        let index = self.ask(title, &titles)?;
        if let Some(&area) = areas.get(index) {
            let codes = places.iter().filter(|place| place.0 == area);
            let zones: Vec<_> = atlas.zones.iter().collect();
            return self.country(root, atlas, codes.map(|place| place.1), zones);
        }
        match index - areas.len() {
            0 => {
                let near = self.coordinates()?;
                self.nearby(root, atlas, near, limit)
            }
            1 => self.string(),
            2 => {
                let (time, zones) = self.time(root, &atlas.zones)?;
                let codes = zones.iter().flat_map(|zone| zone.countries.iter().copied());
                let codes: Vec<_> = codes.collect();
                let mut choice = self.country(root, atlas, codes.into_iter(), zones)?;
                choice.told.insert(0, time);
                Ok(choice)
            }
            _ => {
                let table_now = shown(fs::read(root.join("zonenow.tab"))?);
                let table_now = table(&table_now)?;
                let (time, zones) = self.time(root, &table_now)?;
                let mut choice = self.region(root, zones)?;
                choice.told.insert(0, time);
                Ok(choice)
            }
        }
    }

    fn country<'a>(
        &mut self,
        root: &Path,
        atlas: &Atlas<'a>,
        codes: impl Iterator<Item = &'a [u8]>,
        mut zones: Vec<&Zone<'a>>,
    ) -> io::Result<Choice> {
        let codes: BTreeSet<_> = codes.collect();
        let countries = codes.into_iter().map(|code| (atlas.country(code), code));
        let mut countries: Vec<_> = countries.collect();
        countries.sort_by_key(|country| country.0.to_ascii_uppercase());
        let names: Vec<_> = countries.iter().map(|country| country.0).collect();
        let asked = self.choose(
            "Please select a country whose clocks agree with yours.",
            &names,
        )?;
        let (country, code) = countries[asked.unwrap_or(0)];
        zones.retain(|zone| zone.countries.contains(&code));
        let mut choice = self.region(root, zones)?;
        // The name of the only country was not a choice.
        match asked {
            Some(_) => choice.told.insert(0, country.to_vec()),
            None => choice.told.clear(),
        }
        Ok(choice)
    }

    fn region(&mut self, root: &Path, zones: Vec<&Zone>) -> io::Result<Choice> {
        let regions: Vec<_> = zones.iter().map(|zone| zone.region()).collect();
        let asked = self.choose("Please select one of the following timezones.", &regions)?;
        let told = asked.map(|i| regions[i].to_vec());
        Choice::of(root, zones[asked.unwrap_or(0)], told.into_iter().collect())
    }

    fn coordinates(&mut self) -> io::Result<Near> {
        loop {
            writeln!(
                self.output,
                "Please enter coordinates in ISO 6709 notation.\n\
                 For example, +4042-07403 stands for\n\
                 40 degrees 42 minutes north, 74 degrees 3 minutes west."
            )?;
            let text = self.read()?;
            if let Some(near) = Near::parse(&text) {
                return Ok(near);
            }
            self.output.write_all(&text)?;
            writeln!(self.output, ": invalid coordinates")?;
        }
    }

    fn nearby(
        &mut self,
        root: &Path,
        atlas: &Atlas,
        near: Near,
        limit: usize,
    ) -> io::Result<Choice> {
        let mut zones: Vec<_> = atlas.zones.iter().collect();
        let distance = |zone: &Zone| near.point.distance(zone.coord);
        zones.sort_by(|a, b| distance(a).total_cmp(&distance(b)));
        zones.truncate(limit);
        let locations: Vec<_> = zones.iter().map(|zone| atlas.location(zone)).collect();
        let title = format!(
            "Please select one of the following timezones,\n\
             listed roughly in increasing order of distance from {}.",
            near.text
        );
        let index = self.ask(&title, &locations)?;
        let told = vec![
            format!("coord {}", near.text).into_bytes(),
            locations[index].clone(),
        ];
        Choice::of(root, zones[index], told)
    }

    fn string(&mut self) -> io::Result<Choice> {
        loop {
            writeln!(
                self.output,
                "Please enter the desired value of the TZ environment variable.\n\
                 For example, AEST-10 is abbreviated AEST and is 10 hours\n\
                 ahead (east) of Greenwich, with no daylight saving time."
            )?;
            let name = self.read()?;
            if let Some(zone) = string(&name) {
                let told = vec![];
                return Ok(Choice { name, zone, told });
            }
            write!(self.output, "'")?;
            self.output.write_all(&name)?;
            writeln!(
                self.output,
                "' is not a conforming POSIX proleptic TZ string."
            )?;
        }
    }

    /// Ask for the time on the user's clock, and keep the zones that have it.
    fn time<'z, 'a>(
        &mut self,
        root: &Path,
        zones: &'z [Zone<'a>],
    ) -> io::Result<(Vec<u8>, Vec<&'z Zone<'a>>)> {
        const TIME: &str = "%a %b %d %H:%M";
        let now = now();
        let mut times: BTreeMap<_, (String, Vec<_>)> = BTreeMap::new();
        for zone in zones {
            let local = zone.load(root)?;
            times
                .entry(tell(&local, now, "%Y%m%d%H%M")?)
                .or_insert((tell(&local, now, TIME)?, vec![]))
                .1
                .push(zone);
        }
        let title = format!(
            "The system says Universal Time is {}.\n\
             Assuming that's correct, what is the local time?",
            tell(&Local::utc(), now, TIME)?
        );
        let (names, mut zones): (Vec<_>, Vec<_>) = times.into_values().unzip();
        let index = self.ask(&title, &names)?;
        Ok((names[index].clone().into_bytes(), zones.swap_remove(index)))
    }

    fn confirm(&mut self, choice: &Choice) -> io::Result<bool> {
        const TIME: &str = "%a %b %e %H:%M:%S %Z %Y";
        let now = now();
        writeln!(self.output, "\nBased on the following information:\n")?;
        let value = [b"TZ='", &choice.name[..], b"'"].concat();
        let own = [value.clone()];
        let told = if choice.told.is_empty() {
            &own[..]
        } else {
            &choice.told
        };
        for line in told {
            self.output.write_all(&[b"\t", &line[..], b"\n"].concat())?;
        }
        self.output
            .write_all(&[b"\n", &value[..], b" will be used.\n"].concat())?;
        let selected = tell(&choice.zone, now, TIME)?;
        let universal = tell(&Local::utc(), now, TIME)?;
        writeln!(self.output, "Selected time is now:\t{selected}.")?;
        writeln!(self.output, "Universal Time is now:\t{universal}.")?;
        Ok(self.ask("Is the above information OK?", &["Yes", "No"])? == 0)
    }
}

/// A point, as the user wrote it.
struct Near {
    point: Coord,
    text: String,
}

impl Near {
    fn parse(text: &[u8]) -> Option<Self> {
        Some(Self {
            point: Coord::parse(text)?,
            text: std::str::from_utf8(text).ok()?.into(),
        })
    }
}

struct Choice {
    /// The value for TZ.
    name: Vec<u8>,
    zone: Local,
    /// The answers that led to it.
    told: Vec<Vec<u8>>,
}

impl Choice {
    fn of(root: &Path, zone: &Zone, told: Vec<Vec<u8>>) -> io::Result<Self> {
        Ok(Self {
            name: zone.name.to_vec(),
            zone: zone.load(root)?,
            told,
        })
    }
}

/// Say to somebody at a terminal how to keep the choice.
fn advise(name: &[u8]) -> io::Result<()> {
    let shell = std::env::var_os("SHELL").unwrap_or_default();
    let (file, set) = if shell.as_bytes().ends_with(b"csh") {
        (".login", "setenv TZ '")
    } else {
        (".profile", "export TZ='")
    };
    let mut err = io::stderr().lock();
    writeln!(
        err,
        "\nTo use this time zone each time you log in, add this line\n\
         to the file {file} in your home directory:"
    )?;
    err.write_all(&[b"\t", set.as_bytes(), name, b"'\n\n"].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZONES: &str = "#@CC\tIndian/\n\
        AA,BB\t+0100+00100\tAfrica/One\twest\n\
        BB\t+0200+00300\tAfrica/Two\teast\n\
        CC\t+0300+00500\tAfrica/Three\n";
    const NOW: &str = "XX\t+0100+00100\tAfrica/One\tone\n\
        XX\t+0200+00300\tAfrica/Two\ttwo\n\
        XX\t+0300+00500\tAfrica/Three\tthree\n";

    /// A zone without changes: version 1 and 2 data, each with one type, and a footer.
    fn zone(name: &[u8; 3], hours: i32) -> Vec<u8> {
        let mut data = vec![];
        for _ in 0..2 {
            data.extend_from_slice(b"TZif2");
            data.extend_from_slice(&[0; 15]);
            for count in [0u32, 0, 0, 0, 1, 4] {
                data.extend_from_slice(&count.to_be_bytes());
            }
            data.extend_from_slice(&(hours * 3600).to_be_bytes());
            data.extend_from_slice(&[0, 0]);
            data.extend_from_slice(name);
            data.push(0);
        }
        data.push(b'\n');
        data.extend_from_slice(name);
        data.extend_from_slice(format!("{}\n", -hours).as_bytes());
        data
    }

    fn answer(answers: &str) -> (io::Result<Vec<u8>>, String) {
        let root = std::env::temp_dir().join(format!(
            "tzselect-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir_all(root.join("Africa")).unwrap();
        fs::write(root.join("zone1970.tab"), ZONES).unwrap();
        fs::write(root.join("zonenow.tab"), NOW).unwrap();
        fs::write(
            root.join("iso3166.tab"),
            "AA\tAlder\nBB\tBirch\nCC\tCedar\n",
        )
        .unwrap();
        for (name, data) in [
            ("One", zone(b"ONE", 2)),
            ("Two", zone(b"TWO", 2)),
            ("Three", zone(b"THR", -9)),
        ] {
            fs::write(root.join("Africa").join(name), data).unwrap();
        }
        let mut output = vec![];
        let mut menu = Menu {
            input: answers.as_bytes(),
            output: &mut output,
            room: 80,
        };
        let result = menu.select(&root, None, 10);
        fs::remove_dir_all(root).unwrap();
        (result, String::from_utf8(output).unwrap())
    }

    /// The lines between the one that introduces them and the one with the value.
    fn told(output: &str) -> Vec<&str> {
        let start = output.rfind("information:\n\n").unwrap() + "information:\n\n".len();
        let lines = output[start..].lines().take_while(|line| !line.is_empty());
        lines.map(|line| line.trim_start_matches('\t')).collect()
    }

    #[test]
    fn a_confirmed_choice_is_told_with_its_answers() {
        let (name, output) = answer("1\n2\n2\n1\n");
        assert_eq!(name.unwrap(), b"Africa/Two");
        assert_eq!(told(&output), ["Birch", "east"]);
        assert!(output.contains(" TWO "), "{output}");

        // The only country of an ocean is no answer, so the value stands alone.
        let (name, output) = answer("2\n1\n");
        assert_eq!(name.unwrap(), b"Africa/Three");
        assert_eq!(told(&output), ["TZ='Africa/Three'"]);
    }

    #[test]
    fn no_starts_again() {
        let (name, output) = answer("2\n2\n3\n+0100+00100\n1\n1\n");
        assert_eq!(name.unwrap(), b"Africa/One");
        assert_eq!(told(&output), ["coord +0100+00100", "Alder; west"]);
        assert_eq!(output.matches("Please identify a location").count(), 2);
    }

    #[test]
    fn a_time_leaves_the_zones_that_have_it() {
        // Nine hours behind comes first, and two zones are two hours ahead.
        let (name, output) = answer("5\n1\n1\n");
        assert_eq!(name.unwrap(), b"Africa/Three");
        assert_eq!(told(&output).len(), 1);
        let (name, output) = answer("5\n2\n2\n1\n1\n");
        assert_eq!(name.unwrap(), b"Africa/One");
        assert_eq!(told(&output)[1..], ["Birch", "west"]);
        // Without a country, the comments of zonenow.tab tell the zones apart.
        let (name, output) = answer("6\n2\n2\n1\n");
        assert_eq!(name.unwrap(), b"Africa/Two");
        assert_eq!(told(&output)[1..], ["two"]);
    }

    #[test]
    fn a_string_is_complete_in_itself() {
        let (name, output) = answer("4\nAfrica/One\nfoo\n<+03>\nEST5EDT\n1\n");
        assert_eq!(name.unwrap(), b"EST5EDT");
        assert_eq!(output.matches("is not a conforming").count(), 3);
        for good in ["<+03>-3<+04>,M3.5.0,M10.5.0", "EST+5:30:15", "UTC0"] {
            assert!(string(good.as_bytes()).is_some(), "{good}");
        }
        for bad in ["", "EST25", "AB3", "EST5EDT,M3.2.0", "UTC", "E1T5"] {
            assert!(string(bad.as_bytes()).is_none(), "{bad}");
        }
        assert_eq!(
            answer("4\nfoo\n").0.unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }
}
