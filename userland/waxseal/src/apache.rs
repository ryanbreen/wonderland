//! The plug-in for Apache: "Name-based Virtual Host Support", and the modules core, ssl,
//! rewrite, and headers in its documentation. The server itself says which files it reads,
//! and which modules it has.
mod words;

use crate::answer::{Wanted, PATH};
use crate::site::{self, covers, last, word, Edit, Extra, Files, Kind, Site, Texts};
use crate::Run;
use bu_bytes::Charset;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use words::Directive;

const DEEP: usize = 64;
const MOST: usize = 10_000;

/// The settings of the sites that get a certificate. Whoever changes the file keeps it.
const OPTIONS: &str = "\
# TLS for the virtual hosts that a certificate was installed in. These are the settings that
# Mozilla recommends for most servers (https://ssl-config.mozilla.org/guidelines/5.7.json,
# intermediate). This file is written once. Change it if you like: it stays as you leave it.
SSLEngine on
SSLProtocol -all +TLSv1.2 +TLSv1.3
SSLCipherSuite ECDHE-ECDSA-AES128-GCM-SHA256:ECDHE-RSA-AES128-GCM-SHA256:ECDHE-ECDSA-AES256-GCM-SHA384:ECDHE-RSA-AES256-GCM-SHA384:ECDHE-ECDSA-CHACHA20-POLY1305:ECDHE-RSA-CHACHA20-POLY1305
SSLHonorCipherOrder off
SSLSessionTickets off
";
/// Rules behind this one do not run. Those of files .htaccess still do.
const STOP: &str = "RewriteRule ^ - [L]";
const REDIRECT: &str = "RewriteRule ^ https://%{SERVER_NAME}%{REQUEST_URI} [END,NE,R=permanent]";

/// A virtual host.
#[derive(Clone, Debug)]
struct Host {
    file: PathBuf,
    /// The path by which the server reads it.
    shown: PathBuf,
    from: usize,
    to: usize,
    /// The lines between the two of its section.
    start: usize,
    end: usize,
    /// Where it listens.
    places: Vec<String>,
    /// Its directives that count, also those of the files that it includes.
    own: Vec<(PathBuf, Directive)>,
    names: Vec<String>,
}
impl Host {
    fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Directive> {
        let all = self.own.iter().map(|(_, own)| own);
        all.filter(move |own| own.name == name)
    }
    fn tls(&self) -> bool {
        let last = self.all("sslengine").last();
        last.is_some_and(|own| own.word(0).eq_ignore_ascii_case("on"))
    }
    /// Whether it has this word in a RewriteOptions of its own.
    fn has_option(&self, word: &str) -> bool {
        let mut all = self.all("rewriteoptions").flat_map(|own| &own.words);
        all.any(|own| own.eq_ignore_ascii_case(word))
    }
    /// Whether ours have to be ahead of its own, which do not run behind them.
    fn stops(&self) -> bool {
        let words = STOP.split(' ').skip(1);
        self.all("rewriterule")
            .any(|own| own.words.iter().eq(words.clone()))
    }
    /// The directive that sets Strict-Transport-Security, and its file.
    fn hsts(&self) -> Option<(&Path, &Directive)> {
        let own = self.own.iter().find(|(_, own)| {
            let mut words = own.words.iter();
            own.name == "header" && words.any(|word| word.eq_ignore_ascii_case(HSTS))
        });
        own.map(|(path, own)| (path.as_path(), own))
    }
    fn on(&self, port: u16) -> bool {
        self.places.iter().any(|place| {
            let own = split(place).1;
            own.is_none_or(|own| own == port)
        })
    }
    fn key(&self) -> Key {
        (self.file.clone(), self.from)
    }
}
type Key = (PathBuf, usize);
/// What stands ahead of the mark of a site with --auto-hsts. The original has the same.
const MARK: &str = "# DO NOT REMOVE - Managed by Certbot, VirtualHost id: ";
const HSTS: &str = "Strict-Transport-Security";

/// The address and the port of a place such as `*:80`. One without a port is for all.
fn split(place: &str) -> (&str, Option<u16>) {
    let end = place.rfind(']').map_or(0, |end| end + 1);
    match place[end..].rfind(':') {
        Some(at) => (&place[..end + at], place[end + at + 1..].parse().ok()),
        None => (place, None),
    }
}
fn fits(own: &str, name: &str) -> bool {
    if !own.contains(['*', '?']) {
        return own == name;
    }
    bu_glob::Pattern::plain(own.as_bytes(), Charset::default()).matches(name.as_bytes())
}

pub struct Apache {
    root: PathBuf,
    texts: Texts,
    port: u16,
    tls: u16,
    options: PathBuf,
    /// Where the answers to challenges are.
    answers: PathBuf,
    /// Where new sites go, unless they go beside the old one.
    sites: Option<PathBuf>,
    suffix: String,
    links_modules: bool,
    links_sites: bool,
    /// The files that the server reads, in order.
    files: Vec<PathBuf>,
    modules: BTreeSet<String>,
    defined: BTreeMap<String, String>,
    hosts: Vec<Host>,
    /// The ports that it listens on, or will once it has TLS.
    listens: BTreeSet<u16>,
    /// The patterns by which it reads files.
    includes: Vec<PathBuf>,
    /// The first rule for requests outside of all virtual hosts, with its conditions.
    rule: Option<Key>,
    /// Whether the rules there run, and those of each virtual host that does not say it itself.
    engine: bool,
    /// The words of RewriteOptions there, in small letters.
    passes: BTreeSet<String>,
}
impl Apache {
    pub fn open(run: &Run, root: &Path) -> Result<Self, String> {
        let options = run.options;
        let port = |key: &str, usual: u16| {
            let own = options.number(key);
            own.and_then(|own| own.try_into().ok()).unwrap_or(usual)
        };
        let is_off = |key: &str| {
            let own = options.text(key).unwrap_or_default().to_ascii_lowercase();
            matches!(&*own, "false" | "no" | "off" | "0")
        };
        let ask = |what: &str| Kind::Apache.ask(run, &["-t", "-D", what]);
        let (settings, files, modules) = (
            ask("DUMP_RUN_CFG")?,
            ask("DUMP_INCLUDES")?,
            ask("DUMP_MODULES")?,
        );
        let defined = settings.lines().filter_map(|line| {
            let own = line.strip_prefix("Define: ")?;
            let (name, value) = own.split_once('=').unwrap_or((own, ""));
            Some((name.to_string(), value.to_string()))
        });
        let said = settings.lines().find_map(|line| {
            let own = line.strip_prefix("ServerRoot: ")?;
            Some(PathBuf::from(own.trim().trim_matches('"')))
        });
        // `(146) /etc/apache2/ports.conf`, and `(*)` for the first one.
        let files = files.lines().filter_map(|line| {
            let (number, path) = line.trim().split_once(") ")?;
            (number.starts_with('(') && path.starts_with('/')).then(|| PathBuf::from(path))
        });
        let modules = modules.lines().filter_map(|line| {
            let name = line.split_whitespace().next()?;
            name.ends_with("_module").then(|| name.to_string())
        });
        let mut own = Self {
            root: said.unwrap_or_else(|| root.into()),
            texts: Texts::default(),
            port: port("http01_port", 80),
            tls: port("https_port", 443),
            options: run.folders.config.join("options-ssl-apache.conf"),
            answers: run.folders.work.join("http_challenges"),
            sites: options.path("apache_vhost_root"),
            suffix: options
                .text("apache_le_vhost_ext")
                .unwrap_or("-le-ssl.conf")
                .into(),
            links_modules: !is_off("apache_handle_modules"),
            links_sites: !is_off("apache_handle_sites"),
            files: Vec::new(),
            modules: modules.collect(),
            defined: defined.collect(),
            hosts: Vec::new(),
            listens: BTreeSet::new(),
            includes: Vec::new(),
            rule: None,
            engine: false,
            passes: BTreeSet::new(),
        };
        for path in files {
            if !own.files.contains(&path) {
                own.files.push(path);
            }
        }
        if own.files.is_empty() {
            return Err("The server does not say which files it reads.".into());
        }
        own.read()?;
        Ok(own)
    }
    /// Look at all of the settings, as they are now.
    fn read(&mut self) -> Result<(), String> {
        self.hosts.clear();
        self.listens.clear();
        self.includes.clear();
        (self.rule, self.engine) = (None, false);
        self.passes.clear();
        let mut seen = BTreeSet::new();
        for path in self.files.clone() {
            let file = self.open_file(&path)?;
            if seen.insert(file.clone()) {
                let all = self.parse(&path, &file)?;
                self.walk((&path, &file), &all, false)?;
            }
        }
        Ok(())
    }
    /// A file that is there, or one that will be behind a link.
    fn open_file(&mut self, path: &Path) -> Result<PathBuf, String> {
        match self.texts.links().get(path) {
            Some(to) if to.is_absolute() => Ok(to.clone()),
            _ => self.texts.open(path),
        }
    }
    fn parse(&self, path: &Path, file: &Path) -> Result<Vec<Directive>, String> {
        let all = words::read(self.texts.text(file));
        all.map_err(|why| format!("{}: {why}", path.display()))
    }
    /// A word with its ${variables} in it.
    fn full(&self, word: &str) -> String {
        let mut out = String::new();
        let mut rest = word;
        while let Some((before, after)) = rest.split_once("${") {
            out.push_str(before);
            let Some((name, behind)) = after.split_once('}') else {
                break;
            };
            match self.defined.get(name) {
                Some(value) => out.push_str(value),
                None => out += &std::env::var(name).unwrap_or_default(),
            }
            rest = behind;
        }
        out + rest
    }
    /// Whether what is inside of a section with a condition counts. None is a section without
    /// one.
    fn counts(&self, own: &Directive) -> Option<bool> {
        let what = own.word(0);
        let (not, what) = match what.strip_prefix('!') {
            Some(what) => (true, what),
            None => (false, what),
        };
        let is = match &*own.name {
            "ifmodule" => {
                let name = match what
                    .strip_prefix("mod_")
                    .and_then(|own| own.strip_suffix(".c"))
                {
                    Some(name) => format!("{name}_module"),
                    None => what.to_string(),
                };
                self.modules.contains(&name)
            }
            "ifdefine" => self.defined.contains_key(what),
            "iffile" => self.root.join(self.full(what)).exists(),
            "ifversion" | "ifdirective" | "ifsection" => return Some(true),
            _ => return None,
        };
        Some(is != not)
    }
    fn walk(
        &mut self,
        (shown, file): (&Path, &Path),
        all: &[Directive],
        later: bool,
    ) -> Result<(), String> {
        for own in all {
            let Some(block) = &own.block else {
                match &*own.name {
                    "define" => {
                        let value = self.full(own.word(1));
                        self.defined.insert(own.word(0).into(), value);
                    }
                    "listen" => self.listens.extend(match own.word(0).parse() {
                        Ok(port) => Some(port),
                        Err(_) => split(own.word(0)).1,
                    }),
                    "include" | "includeoptional" => {
                        let path = self.root.join(self.full(own.word(0)));
                        self.includes.push(path);
                    }
                    "rewriteengine" => self.engine = own.word(0).eq_ignore_ascii_case("on"),
                    "rewriteoptions" => {
                        let words = own.words.iter().map(|word| word.to_ascii_lowercase());
                        self.passes.extend(words);
                    }
                    "rewriterule" | "rewritecond" if self.rule.is_none() => {
                        self.rule = Some((file.into(), own.from));
                    }
                    _ => {}
                }
                continue;
            };
            match self.counts(own) {
                Some(true) => self.walk((shown, file), &block.inner, later)?,
                // It listens for TLS as soon as it has the module.
                Some(false) if own.word(0).contains("ssl") => {
                    self.walk((shown, file), &block.inner, true)?;
                }
                None if own.name == "virtualhost" && !later => {
                    let mut host = Host {
                        file: file.into(),
                        shown: shown.into(),
                        from: own.from,
                        to: own.to,
                        start: block.from,
                        end: block.to,
                        places: own.words.iter().map(|word| self.full(word)).collect(),
                        own: Vec::new(),
                        names: Vec::new(),
                    };
                    self.inside(file, &block.inner, 0, &mut host)?;
                    let names = host.all("servername").last().into_iter();
                    let names = names.flat_map(|own| own.words.first());
                    let more = host.all("serveralias").flat_map(|own| &own.words);
                    let names: Vec<_> = names.chain(more).map(|own| self.name(own)).collect();
                    host.names = names;
                    self.hosts.push(host);
                }
                _ => {}
            }
        }
        Ok(())
    }
    /// A name as ServerName can have it: with a scheme, and with a port.
    fn name(&self, own: &str) -> String {
        let own = self.full(own).to_ascii_lowercase();
        let own = own.split_once("://").map_or(&*own, |(_, own)| own);
        split(own).0.trim_end_matches('.').into()
    }
    fn inside(
        &mut self,
        file: &Path,
        all: &[Directive],
        deep: usize,
        host: &mut Host,
    ) -> Result<(), String> {
        if deep > DEEP || host.own.len() > MOST {
            return Err("too many files include each other".into());
        }
        for own in all {
            match &own.block {
                Some(block) if self.counts(own) == Some(true) => {
                    self.inside(file, &block.inner, deep + 1, host)?;
                }
                None if own.name.starts_with("include") => {
                    let path = self.root.join(self.full(own.word(0)));
                    // One that this run makes is not on the disk yet.
                    let paths = match self.texts.has(&path) {
                        true => vec![path],
                        false => site::glob(&path),
                    };
                    for path in paths {
                        if path.is_dir() {
                            continue;
                        }
                        let file = self.texts.open(&path)?;
                        let all = self.parse(&path, &file)?;
                        self.inside(&file, &all, deep + 1, host)?;
                    }
                    host.own.push((file.into(), own.clone()));
                }
                _ => host.own.push((file.into(), own.clone())),
            }
        }
        Ok(())
    }

    /// The virtual hosts that answer for a name. A client gets to the first with the name among
    /// those at the address that it came to.
    fn answering(&self, name: &str, takes: impl Fn(&Host) -> bool) -> Vec<Key> {
        let hosts: Vec<&Host> = self.hosts.iter().filter(|own| takes(own)).collect();
        let mut places: Vec<&String> = hosts.iter().flat_map(|own| &own.places).collect();
        places.sort();
        places.dedup();
        let mut found = Vec::new();
        for place in places {
            let mut here = hosts.iter().filter(|own| own.places.contains(place));
            if name.starts_with("*.") {
                let all = here.filter(|own| own.names.iter().any(|own| covers(name, own)));
                found.extend(all.map(|own| own.key()));
            } else {
                let best = here.find(|own| own.names.iter().any(|own| fits(own, name)));
                found.extend(best.map(|own| own.key()));
            }
        }
        // From the end, so that a change leaves the places of those before it.
        found.sort();
        found.dedup();
        found.reverse();
        found
    }
    /// The mark of a site whose HSTS goes in steps.
    fn mark(&self, host: &Host) -> Option<String> {
        let text = self.texts.text(&host.file).get(host.start..host.end)?;
        let text = String::from_utf8_lossy(text);
        let mut lines = text.lines();
        let mark = lines.find_map(|line| line.trim().strip_prefix(MARK).map(str::trim))?;
        let good = !mark.is_empty() && mark.len() <= 64;
        (good && mark.bytes().all(|byte| byte.is_ascii_alphanumeric())).then(|| mark.into())
    }
    /// Whether the rules of a virtual host run. The engine outside counts for one that does not
    /// say it, wherever in the files that is.
    fn rewrites(&self, host: &Host) -> bool {
        let last = host.all("rewriteengine").last();
        last.map_or(self.engine, |own| own.word(0).eq_ignore_ascii_case("on"))
    }
    /// Whether a virtual host has rules that do not run, its own or those from outside. They are
    /// not to begin with it when ours do.
    fn sleeps(&self, host: &Host) -> Result<bool, String> {
        if self.rewrites(host) {
            return Ok(false);
        }
        let outside = |own: &str, down: &str| {
            let down = self.passes.contains(down) && !host.has_option("ignoreinherit");
            self.rule.is_some() && (down || host.has_option(own))
        };
        // Those run ahead of whatever the virtual host has, so nothing there can stop them.
        if outside("inheritbefore", "inheritdownbefore") {
            return Err(format!(
                "The virtual host in {} would run the rewrite rules from outside of it, which are \
                 off there, as soon as it has one of waxseal. Take InheritBefore or \
                 InheritDownBefore out of RewriteOptions, or turn RewriteEngine on, and try again.",
                host.shown.display()
            ));
        }
        let own = host.all("rewriterule").next().is_some();
        Ok(own || outside("inherit", "inheritdown"))
    }
    fn at(&self, key: &Key) -> Result<Host, String> {
        let found = self.hosts.iter().find(|own| own.key() == *key);
        found
            .cloned()
            .ok_or_else(|| "a virtual host went away".into())
    }

    /// Have the server load a module. Debian's layout has a file for each one, which says what
    /// else it needs.
    fn enable(&mut self, name: &str) -> Result<(), String> {
        let module = format!("{name}_module");
        if self.modules.contains(&module) {
            return Ok(());
        }
        let (from, to) = (
            self.root.join("mods-available"),
            self.root.join("mods-enabled"),
        );
        let load = format!("{name}.load");
        if !self.links_modules || !from.join(&load).is_file() || !to.is_dir() {
            return Err(format!(
                "Apache does not have the module {module} loaded. Load it, and try again."
            ));
        }
        self.modules.insert(module);
        let file = self.texts.open(&from.join(&load))?;
        let text = String::from_utf8_lossy(self.texts.text(&file)).into_owned();
        let needs = text
            .lines()
            .find_map(|line| line.strip_prefix("# Depends:"));
        for need in needs.unwrap_or_default().split_whitespace() {
            self.enable(need)?;
        }
        for file in [load, format!("{name}.conf")] {
            let link = to.join(&file);
            if from.join(&file).is_file() && !self.texts.has(&link) {
                let target = Path::new("../mods-available").join(&file);
                self.texts.link(&link, &target);
            }
        }
        Ok(())
    }

    /// The lines that give a virtual host its certificate.
    fn lines(&self, files: &Files) -> Result<Vec<String>, String> {
        Ok(vec![
            format!("SSLCertificateFile {}", word(&files.whole)?),
            format!("SSLCertificateKeyFile {}", word(&files.key)?),
            format!("Include {}", word(&self.options)?),
        ])
    }
    fn write_options(&mut self) {
        if !self.texts.has(&self.options) {
            self.texts.write(&self.options.clone(), OPTIONS.into());
        }
    }
    /// Put another certificate in the place of the one that a virtual host has.
    fn exchange(&mut self, host: &Host, files: &Files) -> Result<(), String> {
        let mut edits: BTreeMap<PathBuf, Vec<Edit>> = BTreeMap::new();
        let mut more = Vec::new();
        for (name, path) in [
            ("SSLCertificateFile", &files.whole),
            ("SSLCertificateKeyFile", &files.key),
        ] {
            let line = format!("{name} {}", word(path)?);
            let lower = name.to_ascii_lowercase();
            let mut all = host.own.iter().filter(|(_, own)| own.name == lower);
            match all.next() {
                None => more.push(line),
                Some((file, _)) if *file != host.file => {
                    return Err(format!(
                        "The {name} of this virtual host is in {}, which other sites can have \
                         too. Move it into the virtual host, and try again.",
                        file.display()
                    ))
                }
                Some((file, own)) => edits.entry(file.clone()).or_default().push(Edit {
                    from: own.from,
                    to: own.to,
                    new: line.into(),
                }),
            }
            for (file, own) in all.filter(|(file, _)| *file == host.file) {
                let cut = Edit::cut(self.texts.text(file), own.from, own.to);
                edits.entry(file.clone()).or_default().push(cut);
            }
        }
        // The file with the certificate has its chain.
        for (file, own) in &host.own {
            if own.name == "sslcertificatechainfile" && *file == host.file {
                let cut = Edit::cut(self.texts.text(file), own.from, own.to);
                edits.entry(file.clone()).or_default().push(cut);
            }
        }
        if !more.is_empty() {
            let edit = append(host, &more);
            edits.entry(host.file.clone()).or_default().push(edit);
        }
        for (file, edits) in edits {
            self.texts.edit(&file, edits);
        }
        Ok(())
    }
    /// Make a virtual host for TLS out of one without. The file that gets it comes back.
    fn copy(&mut self, host: &Host, files: &Files) -> Result<PathBuf, String> {
        let text = self.texts.text(&host.file);
        let mut block = Vec::new();
        let places = host.places.iter().map(|place| match split(place) {
            ("", _) => format!("*:{}", self.tls),
            (address, _) => format!("{address}:{}", self.tls),
        });
        let mut places: Vec<_> = places.collect();
        places.dedup();
        block.extend_from_slice(format!("<VirtualHost {}>\n", places.join(" ")).as_bytes());
        let (mut edits, mut conditions) = (Vec::new(), Vec::new());
        let inner = words::read(&text[host.start..host.end])?;
        for own in &inner {
            // What sends everybody to HTTPS would do that for ever there.
            let to = own.words.iter().any(|word| word.starts_with("https://"));
            let sends = match &*own.name {
                "rewritecond" => {
                    conditions.push(own);
                    continue;
                }
                "rewriterule" => to,
                "redirect" => to && own.words.iter().any(|word| word == "/"),
                "redirectmatch" | "redirectpermanent" => to,
                _ => false,
            };
            let conditions = std::mem::take(&mut conditions);
            if sends {
                let conditions = conditions.into_iter().filter(|_| own.name == "rewriterule");
                for own in conditions.chain([own]) {
                    let text = &text[host.start..host.end];
                    edits.push(Edit::cut(text, own.from, own.to));
                }
            }
        }
        block.extend(Edit::all(&text[host.start..host.end], edits));
        for line in self.lines(files)? {
            block.extend_from_slice(format!("{line}\n").as_bytes());
        }
        block.extend_from_slice(b"</VirtualHost>\n");
        let listens = match self.listens.contains(&self.tls) {
            true => String::new(),
            false => format!("Listen {}\n", self.tls),
        };
        let new = [
            format!("<IfModule mod_ssl.c>\n{listens}").as_bytes(),
            &block,
            b"</IfModule>\n",
        ]
        .concat();
        self.write_options();
        // Beside the old one if the server will read it there, and else behind it.
        let name = last(&host.file).to_string_lossy();
        let name = name.strip_suffix(".conf").unwrap_or(&name);
        let name = format!("{name}{}", self.suffix);
        let folder = self.sites.clone();
        let path = match folder.as_deref().or(host.file.parent()) {
            Some(folder) => folder.join(&name),
            None => PathBuf::from(&name),
        };
        let linked = host.shown.parent() != host.file.parent();
        let reads = |path: &Path| {
            self.includes.iter().any(|own| {
                let same = own.parent() == path.parent();
                same && fits(&last(own).to_string_lossy(), &last(path).to_string_lossy())
            })
        };
        let link = host.shown.with_file_name(&name);
        let place = if linked { &link } else { &path };
        if !reads(place) || linked && !self.links_sites {
            let new = [b"\n", &new[..]].concat();
            let text = self.texts.text(&host.file);
            let rest = &text[host.to..];
            // Behind the sections that this one is in, which can depend on other things.
            let all = words::read(text)?;
            let outer = all
                .iter()
                .find(|own| own.from <= host.from && host.to <= own.to);
            let end = outer.map_or(host.to, |own| own.to);
            let new = if rest.is_empty() {
                new
            } else {
                [b"\n", &new[..]].concat()
            };
            let new = new.strip_suffix(b"\n").unwrap_or(&new).to_vec();
            self.texts.edit(&host.file, vec![Edit::add(end, new)]);
            return Ok(host.shown.clone());
        }
        let mut text = Vec::new();
        if self.texts.has(&path) {
            let file = self.texts.open(&path)?;
            text.extend_from_slice(self.texts.text(&file));
        }
        text.extend(new);
        self.texts.takes(&path, &host.file);
        self.texts.write(&path, text);
        if linked && !self.texts.has(&link) {
            self.texts.link(&link, &path);
        }
        if !self.files.contains(place) {
            self.files.push(place.clone());
        }
        Ok(path)
    }

    fn redirect(&mut self, names: &[String]) -> Result<(), String> {
        let port = self.port;
        let mut hosts: BTreeMap<Key, Vec<&String>> = BTreeMap::new();
        for name in names {
            for key in self.answering(name, |own| !own.tls() && own.on(port)) {
                hosts.entry(key).or_default().push(name);
            }
        }
        for (key, names) in hosts.iter().rev() {
            let host = self.at(key)?;
            let sends = host.own.iter().any(|(_, own)| {
                let to = own.words.iter().any(|word| word.starts_with("https://"));
                own.name.starts_with("redirect") && to && own.words.iter().any(|word| word == "/")
            });
            let on = self.rewrites(&host);
            let known = |name: &&&String| {
                let own = condition(name);
                on && host.all("rewritecond").any(|there| there.word(1) == own)
            };
            let open: Vec<_> = names.iter().filter(|name| !known(name)).collect();
            if sends || open.is_empty() {
                continue;
            }
            self.enable("rewrite")?;
            let engine = "RewriteEngine on".to_string();
            let (sleeps, stops) = (self.sleeps(&host)?, host.stops());
            let is_first = sleeps || stops;
            let mut lines = Vec::new();
            if !on && !is_first {
                lines.push(engine.clone());
            }
            for (index, name) in open.iter().enumerate() {
                let or = if index + 1 < open.len() { " [OR]" } else { "" };
                lines.push(format!(
                    "RewriteCond %{{SERVER_NAME}} {}{or}",
                    condition(name)
                ));
            }
            lines.push(REDIRECT.into());
            let mut edits = Vec::new();
            if is_first {
                if !stops {
                    lines.push(STOP.into());
                }
                edits.push(Edit::add(host.start, lines.join("\n") + "\n"));
                // Behind the line that turns them off.
                lines = if on { Vec::new() } else { vec![engine] };
            }
            if !lines.is_empty() {
                edits.push(append(&host, &lines));
            }
            self.texts.edit(&key.0, edits);
        }
        self.read()
    }
}
/// What a redirect asks before it sends somebody on.
fn condition(name: &str) -> String {
    match name.strip_prefix("*.") {
        None => format!("={name}"),
        Some(rest) => format!("^[^.]+\\.{}$", rest.replace('.', "\\.")),
    }
}
/// Our first line, and the one that keeps those behind it from running, if there has to be one.
fn begin(first: &str, stop: &str) -> String {
    match stop {
        "" => first.into(),
        stop => format!("{first}{stop}\n"),
    }
}
/// Put lines at the end of a virtual host.
fn append(host: &Host, lines: &[String]) -> Edit {
    let all = lines.iter().map(|line| format!("{line}\n"));
    Edit::add(host.end, all.collect::<String>())
}

impl Site for Apache {
    fn names(&self) -> Result<Vec<String>, String> {
        let mut names: Vec<String> = Vec::new();
        for own in self.hosts.iter().flat_map(|own| &own.names) {
            let good = own.contains('.') && !own.contains(['*', '?']);
            match crate::options::domain(own) {
                Ok(name) if good && !names.contains(&name) => names.push(name),
                _ => {}
            }
        }
        Ok(names)
    }

    /// The files are for every name, so each virtual host on the port gets the same.
    fn answer(&mut self, wanted: &[Wanted]) -> Result<(), String> {
        self.enable("rewrite")?;
        let folder = word(&self.answers)?;
        let asks = PATH.replace('.', "\\.");
        let first = format!("RewriteRule ^/{asks}/([A-Za-z0-9_-]+)$ {folder}/$1 [END]\n");
        let last = format!(
            "RewriteEngine on\n<Directory {folder}>\n    Require all granted\n</Directory>\n\
             <Location /{PATH}>\n    Require all granted\n</Location>\n"
        );
        let mut edits: BTreeMap<PathBuf, Vec<Edit>> = BTreeMap::new();
        for host in self.hosts.iter().filter(|own| own.on(self.port)) {
            let own = edits.entry(host.file.clone()).or_default();
            let stop = if self.sleeps(host)? { STOP } else { "" };
            own.push(Edit::add(host.start, begin(&first, stop)));
            own.push(Edit::add(host.end, last.clone()));
        }
        if edits.is_empty() {
            // The server answers without a virtual host then.
            let listens = match self.listens.contains(&self.port) {
                true => String::new(),
                false => format!("Listen {}\n", self.port),
            };
            let main = self.files[0].clone();
            let file = self.texts.open(&main)?;
            let end = self.texts.text(&file).len();
            let mut new = format!("\n{listens}");
            match self.rule.clone() {
                None => new += &first,
                // The server asks the rules in their order.
                Some((file, at)) => {
                    let stop = if self.engine { "" } else { STOP };
                    let own = edits.entry(file).or_default();
                    own.push(Edit::add(at, begin(&first, stop)));
                }
            }
            new += &last;
            edits.entry(file).or_default().push(Edit::add(end, new));
        }
        for (file, edits) in edits {
            self.texts.edit(&file, edits);
        }
        for one in wanted {
            let path = self.answers.join(&one.token);
            self.texts.write(&path, one.text.clone().into());
        }
        Ok(())
    }

    fn deploy(&mut self, name: &str, files: &Files) -> Result<Vec<PathBuf>, String> {
        self.enable("ssl")?;
        self.read()?;
        let mut placed = Vec::new();
        for key in self.answering(name, Host::tls) {
            let host = self.at(&key)?;
            self.exchange(&host, files)?;
            let new = self.texts.links().contains_key(&host.shown);
            placed.push(if new { host.file } else { host.shown });
            self.read()?;
        }
        if placed.is_empty() {
            let port = self.port;
            let mut found = self.answering(name, |own| own.on(port));
            if found.is_empty() {
                found = self.answering(name, |_| true);
            }
            for key in found {
                let host = self.at(&key)?;
                placed.push(self.copy(&host, files)?);
                self.read()?;
            }
        }
        if placed.is_empty() {
            return Err(format!(
                "Could not find a virtual host for {name}. Give the one that it belongs to a \
                 ServerName or ServerAlias directive with this name."
            ));
        }
        placed.sort();
        placed.dedup();
        Ok(placed)
    }

    fn enhance(&mut self, names: &[String], extra: Extra, _: &Files) -> Result<(), String> {
        let (module, line) = match extra {
            Extra::Redirect => return self.redirect(names),
            Extra::Hsts => (
                "headers",
                "Header always set Strict-Transport-Security \"max-age=31536000\"",
            ),
            Extra::Upgrade => (
                "headers",
                "Header always set Content-Security-Policy upgrade-insecure-requests",
            ),
            Extra::Staple => ("ssl", "SSLUseStapling on"),
            Extra::Steps => return Err(crate::steps::unknown()),
        };
        let all = names.iter();
        let hosts: BTreeSet<Key> = all
            .flat_map(|name| self.answering(name, Host::tls))
            .collect();
        if hosts.is_empty() {
            return Err(format!(
                "No virtual host with TLS has the name {}. Install a certificate first.",
                names.join(" or ")
            ));
        }
        for key in hosts.iter().rev() {
            let host = self.at(key)?;
            let mut line = line.to_string();
            let mut edits = Vec::new();
            if extra == Extra::Staple {
                if host.all("sslusestapling").next().is_some() {
                    continue;
                }
                let mut cached = false;
                for path in self.files.clone() {
                    let file = self.open_file(&path)?;
                    let text = String::from_utf8_lossy(self.texts.text(&file)).to_lowercase();
                    let mut lines = text.lines().map(str::trim_start);
                    cached |= lines.any(|line| line.starts_with("sslstaplingcache"));
                }
                if !cached {
                    // All virtual hosts share it, so it is outside of them.
                    let folder = match self.root.join("mods-available").is_dir() {
                        true => "${APACHE_RUN_DIR}",
                        false => "/run/httpd",
                    };
                    let cache = format!("SSLStaplingCache shmcb:{folder}/stapling_cache(128000)\n");
                    edits.push(Edit::add(host.from, cache));
                }
            } else {
                let name = line.split(' ').nth(3).unwrap_or_default().to_string();
                let same = |own: &&Directive| {
                    let mut words = own.words.iter();
                    words.any(|word| word.eq_ignore_ascii_case(&name))
                };
                let there: Vec<_> = host.all("header").filter(same).collect();
                let policy = |own: &&&Directive| {
                    let mut words = own.words.iter();
                    words.any(|word| word.contains("upgrade-insecure-requests"))
                };
                if extra == Extra::Hsts && !there.is_empty() || there.iter().any(|own| policy(&own))
                {
                    continue;
                }
                if !there.is_empty() {
                    // Each policy counts, and the one that is there stays.
                    line = line.replacen(" set ", " add ", 1);
                }
            }
            self.enable(module)?;
            edits.push(append(&host, &[line]));
            self.texts.edit(&key.0, edits);
            // One cache is enough, which the next one has to see.
            self.read()?;
        }
        Ok(())
    }

    fn begin_steps(&mut self, names: &[String], time: u32) -> Result<Vec<String>, String> {
        let mut marks = Vec::new();
        let mut placed = BTreeSet::new();
        for name in names {
            for key in self.answering(name, Host::tls) {
                if !placed.insert(key.clone()) {
                    continue;
                }
                let host = self.at(&key)?;
                if host.hsts().is_some() {
                    return Err(format!(
                        "VirtualHost for domain {name} in file {} has a \
                         Strict-Transport-Security header present, exiting.",
                        host.shown.display()
                    ));
                }
            }
        }
        if placed.is_empty() {
            return Err(format!(
                "No virtual host with TLS has the name {}. Install a certificate first.",
                names.join(" or ")
            ));
        }
        for key in placed.iter().rev() {
            self.enable("headers")?;
            // The module can be a line ahead of the virtual host.
            let host = self.at(key)?;
            let mark = match self.mark(&host) {
                Some(mark) => mark,
                None => {
                    let random = bu_cipher::random::<16>().map_err(|why| why.to_string())?;
                    random.iter().map(|byte| format!("{byte:02x}")).collect()
                }
            };
            let mut lines = vec![format!("Header always set {HSTS} \"max-age={time}\"")];
            if self.mark(&host).is_none() {
                lines.insert(0, format!("{MARK}{mark}"));
            }
            self.texts.edit(&key.0, vec![append(&host, &lines)]);
            marks.push(mark);
            self.read()?;
        }
        Ok(marks)
    }
    fn marks(&self, names: &[String]) -> Vec<String> {
        let keys: BTreeSet<Key> = names
            .iter()
            .flat_map(|name| self.answering(name, Host::tls))
            .collect();
        let hosts = self.hosts.iter().filter(|own| keys.contains(&own.key()));
        hosts.filter_map(|own| self.mark(own)).collect()
    }
    fn set_step(&mut self, mark: &str, time: u32) -> Result<(), String> {
        let hosts: Vec<_> = self.hosts.iter().cloned().collect();
        for host in hosts.iter().rev() {
            if self.mark(host).as_deref() != Some(mark) {
                continue;
            }
            // Only the number changes, and what somebody wrote beside it stays.
            let place = host.hsts().and_then(|(path, own)| {
                let text = self.texts.text(path).get(own.from..own.to)?;
                let small = text.to_ascii_lowercase();
                let at = small.windows(8).position(|own| own == b"max-age=")? + 8;
                let digits = text[at..].iter().take_while(|c| c.is_ascii_digit());
                let from = own.from + at;
                Some((path, from, from + digits.count()))
            });
            let Some((path, from, to)) = place else {
                return Err(format!(
                    "{} was unable to find the existing HSTS header from the VirtualHost at path {}.",
                    crate::title(),
                    host.shown.display()
                ));
            };
            let new = time.to_string().into_bytes();
            self.texts.edit(path, vec![Edit { from, to, new }]);
            return self.read();
        }
        Ok(())
    }

    fn texts(&self) -> &Texts {
        &self.texts
    }
}

#[cfg(test)]
mod tests;
