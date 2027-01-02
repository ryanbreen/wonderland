//! Breadth-first traversal of the site named by one input URL.
//!
//! No fixed count ends a walk. A queued link keeps the reference as the page
//! spelled it and shares the page's URL, and a visited URL keeps 16 bytes, so
//! memory grows in proportion to the pages read. The user bounds those with
//! --quota and --level.
use super::*;
use bu_walk::matches_bytes;
use links::Links;
use std::{
    collections::{hash_map::RandomState, HashSet, VecDeque},
    hash::BuildHasher,
    rc::Rc,
};

struct Link {
    base: Rc<Url>,
    /// The page with the link, which is not the base if that says so.
    page: Option<Rc<Url>>,
    reference: Box<[u8]>,
    depth: usize,
}

pub(super) struct Walk {
    root: Url,
    seen: HashSet<[u64; 2]>,
    keys: [RandomState; 2],
    pending: VecDeque<Link>,
    /// The user knows that lines are missing in the file of --rejected-log.
    told: bool,
}
impl Walk {
    pub fn new(root: Url) -> Self {
        let mut walk = Self {
            root: root.clone(),
            seen: HashSet::new(),
            keys: Default::default(),
            pending: VecDeque::new(),
            told: false,
        };
        walk.visit(&root);
        walk.pending.push_back(Link {
            base: Rc::new(root),
            page: None,
            reference: Box::default(),
            depth: 0,
        });
        walk
    }
    /// The next URL, the page that led to it, and how far it is from the root.
    pub fn next(&mut self, opt: &Options) -> Option<(Url, Option<Rc<Url>>, usize)> {
        while let Some(link) = self.pending.pop_front() {
            // Only references that resolve are queued.
            if let Ok(url) = web::resolve(&link.base, &link.reference, opt) {
                let shown = show(&url);
                opt.trace(format_args!("Dequeuing {shown} at depth {}\n", link.depth));
                return Some((url, link.page, link.depth));
            }
        }
        None
    }
    /// Whether the URL is new. Two keyed hashes stand for it: a site cannot
    /// choose URLs that collide, and 128 bits leave chance no room.
    fn visit(&mut self, url: &Url) -> bool {
        let id = [0, 1].map(|i| self.keys[i].hash_one(url));
        self.seen.insert(id)
    }
    fn visited(&self, url: &Url) -> bool {
        self.seen
            .contains(&[0, 1].map(|i| self.keys[i].hash_one(url)))
    }
    pub fn descend(&self, opt: &Options, depth: usize) -> bool {
        opt.recursive
            && match opt.level {
                None => depth < 5,
                Some(0) => true,
                Some(level) => depth < level,
            }
    }
    /// Whether a page at this depth is read for links. -p always wants what
    /// a page needs.
    pub fn reads(&self, opt: &Options, depth: usize) -> bool {
        opt.requisites || self.descend(opt, depth)
    }
    /// Whether the URL is above the directory that the walk began in. A site
    /// that moved to HTTPS still has the same directories, but another port
    /// has another site.
    fn above(&self, url: &Url) -> bool {
        self.root.host == url.host
            && (self.root.port == url.port || self.root.scheme != url.scheme)
            && !url.path().starts_with(self.root.dir())
    }
    /// Why the options leave a link out, by the names that --rejected-log
    /// uses.
    fn judge(
        &self,
        url: &Url,
        (reference, mark): (&[u8], &links::Mark),
        depth: usize,
        opt: &Options,
    ) -> Option<&'static str> {
        let ftp = url.scheme.is_ftp();
        let relative = !reference.starts_with(b"/") && !reference.windows(3).any(|w| w == b"://");
        // The list has nothing to say about the page of a directory, and
        // other unwanted pages can still lead to wanted files.
        let useful =
            || last(url).is_empty() || wants(opt, url) || leads(url) && self.reads(opt, depth + 1);
        // --follow-ftp is about other servers, so where these are does not matter.
        let outward = ftp && !self.root.scheme.is_ftp();
        let home = url.host == self.root.host || outward;
        [
            ("BLACKLIST", self.visited(url)),
            ("NOTHTTPS", opt.https_only && url.scheme != Scheme::Https),
            ("NONHTTP", outward && !opt.follow_ftp),
            ("ABSOLUTE", opt.relative && !relative && !outward),
            ("DOMAIN", !resides(opt, url)),
            // What a page needs can be anywhere on its host.
            (
                "PARENT",
                opt.no_parent && self.above(url) && !(opt.requisites && mark.inline) && !outward,
            ),
            ("LIST", !inside(opt, url)),
            ("REGEX", !matches(opt, url)),
            ("RULES", !useful()),
            ("SPANNEDHOST", !home && !opt.span),
        ]
        .into_iter()
        .find_map(|(reason, out)| out.then_some(reason))
    }
    /// What -d says about a reason.
    fn words(&self, reason: &str, url: &Url) -> String {
        let shown = show(url);
        let folder = |url: &Url| {
            let path = url::decode(url.dir());
            let path = path.strip_prefix(b"/").unwrap_or(&path);
            log::plain(path.strip_suffix(b"/").unwrap_or(path))
        };
        match reason {
            "BLACKLIST" => "Already on the black list.".into(),
            "NOTHTTPS" => "Not following non-HTTPS links.".into(),
            "NONHTTP" => "Not following non-HTTP schemes.".into(),
            "ABSOLUTE" => "It doesn't really look like a relative link.".into(),
            "DOMAIN" => "The domain was not accepted.".into(),
            "PARENT" => format!(
                "Going to \"{}\" would escape \"{}\" with no_parent on.",
                folder(url),
                folder(&self.root)
            ),
            "LIST" => format!("{shown} ({}) is excluded/not-included.", folder(url)),
            "REGEX" => format!("{shown} is excluded/not-included through regex."),
            "RULES" => {
                let name = log::plain(&url::decode(last(url)));
                format!("{shown} ({name}) does not match acc/rej rules.")
            }
            "SPANNEDHOST" => {
                let [host, own] = [url, &self.root].map(|url| line::bracketed(&url.host));
                format!("This is not the same hostname as the parent's ({host} and {own}).")
            }
            _ => format!("Not following {shown} because robots.txt forbids it."),
        }
    }
    /// Queue the links of a page read from `page`. `barred` asks the rules for
    /// robots of a link that passes the others.
    pub fn follow(
        &mut self,
        page: &Url,
        links: Links,
        depth: usize,
        opt: &Options,
        barred: &mut dyn FnMut(&Url) -> bool,
    ) -> Result<()> {
        if depth == 0 {
            self.visit(page);
        }
        // The tags that are left would not have a base among them.
        let based = opt.follow_tags.is_empty();
        let bases = links.starts(page, opt).into_iter().map(Rc::new);
        let bases: Vec<_> = bases.collect();
        let page = Rc::new(page.clone());
        let all = !opt.requisites || self.descend(opt, depth);
        let named = |tags: &[Vec<u8>], tag: &str| {
            tags.iter()
                .any(|own| own.eq_ignore_ascii_case(tag.as_bytes()))
        };
        for (link, mark) in links.found.iter().zip(&links.marks) {
            let plain = mark.tag.is_empty()
                || (opt.follow_tags.is_empty() || named(&opt.follow_tags, mark.tag))
                    && !named(&opt.ignore_tags, mark.tag);
            if !(all || mark.inline) || !plain || mark.tag == "form" {
                continue;
            }
            let base = links.base(mark).filter(|_| based);
            let base = base.map_or(&page, |at| &bases[at]);
            let Ok(url) = web::resolve(base, link, opt) else {
                continue;
            };
            let shown = show(&url);
            opt.trace(format_args!("Deciding whether to enqueue \"{shown}\".\n"));
            let mut reason = self.judge(&url, (link, mark), depth, opt);
            if reason.is_none() {
                let full = |_| io::Error::other(tr!("not enough memory to follow more links"));
                self.seen.try_reserve(1).map_err(full)?;
                self.pending.try_reserve(1).map_err(full)?;
                self.visit(&url);
                if !opt.no_robots && !url.scheme.is_ftp() && barred(&url) {
                    reason = Some("ROBOTS");
                } else {
                    opt.trace(format_args!(
                        "Decided to load it.\nEnqueuing {shown} at depth {}\n",
                        depth + 1
                    ));
                }
            }
            match reason {
                Some(reason) => {
                    let words = self.words(reason, &url);
                    opt.trace(format_args!("{words}\nDecided NOT to load it.\n"));
                    let written = reject(opt, reason, &url, link, &page);
                    if let Some(error) = written.err().filter(|_| !self.told) {
                        // The links after this one still count.
                        self.told = true;
                        unlogged(opt, &error);
                    }
                }
                None => self.pending.push_back(Link {
                    base: base.clone(),
                    page: Some(page.clone()),
                    reference: link.clone(),
                    depth: depth + 1,
                }),
            }
        }
        Ok(())
    }
    #[cfg(test)]
    pub fn queue(&self) -> Vec<Url> {
        self.pending
            .iter()
            .map(|link| link.base.resolve(&link.reference).unwrap())
            .collect()
    }
}

/// Start the file of --rejected-log.
pub(super) fn begin_log(opt: &Options) {
    let Some(name) = opt.rejected_log.as_ref().filter(|_| opt.walks()) else {
        return;
    };
    let mut row = "REASON".to_string();
    let parts = "URL SCHEME HOST PORT PATH PARAMS QUERY FRAGMENT";
    for side in ["U", "P"] {
        for part in parts.split(' ') {
            row += &format!("\t{side}_{part}");
        }
    }
    if let Err(error) = std::fs::write(name, row + "\n") {
        unlogged(opt, &error);
    }
}
/// Say that the file of --rejected-log cannot be written. The files are worth more than it.
fn unlogged(opt: &Options, error: &io::Error) {
    let name = opt.rejected_log.as_deref().unwrap_or_default();
    let (name, why) = (seen(name.as_bytes()), bu_diag::reason(error));
    opt.note(text!("%s: %s\n", name, why));
}
/// Add a line for a link that is not followed.
fn reject(opt: &Options, reason: &str, url: &Url, link: &[u8], page: &Url) -> Result<()> {
    let Some(name) = &opt.rejected_log else {
        return Ok(());
    };
    let mut row = reason.as_bytes().to_vec();
    for (url, fragment) in [(url, split(link, b'#').1), (page, &b""[..])] {
        let name = match url.scheme {
            Scheme::Http => "SCHEME_HTTP",
            Scheme::Https => "SCHEME_HTTPS",
            Scheme::Ftp => "SCHEME_FTP",
            Scheme::Ftps => "SCHEME_FTPS",
        };
        let (path, query) = split(&url.target[1..], b'?');
        let shown = show(url).replace('%', "%25").replace(':', "%3A");
        row.extend(format!("\t{shown}\t{name}\t").bytes());
        row.extend(&url.host);
        row.extend(format!("\t{}\t", url.port).bytes());
        row.extend([path, b"\t\t", query, b"\t"].concat());
        // A control character would end the column or the row.
        for &b in fragment {
            match b {
                _ if b.is_ascii_control() => row.extend(format!("%{b:02X}").bytes()),
                _ => row.push(b),
            }
        }
    }
    row.push(b'\n');
    // Without the file, its start told so.
    match OpenOptions::new().append(true).open(name) {
        Ok(mut file) => file.write_all(&row),
        Err(_) => Ok(()),
    }
}

/// A regular expression of --accept-regex or --reject-regex.
pub(super) enum Pattern {
    Posix(bu_regex::Regex),
    Perl(bu_pcre::Regex),
}
impl Pattern {
    pub fn new(text: &[u8], perl: bool) -> std::result::Result<Self, String> {
        if perl {
            let regex = bu_pcre::Regex::new_bytes(text);
            // Display: that library speaks English.
            return regex.map(Self::Perl).map_err(|e| e.to_string());
        }
        let options = bu_regex::Options {
            extended: true,
            ..Default::default()
        };
        let regex = bu_regex::Regex::new_bytes(text, options);
        // Display: as above.
        regex.map(Self::Posix).map_err(|e| e.to_string())
    }
    fn fits(&self, text: &[u8]) -> bool {
        match self {
            Self::Posix(regex) => regex.is_match_bytes(text).unwrap_or(false),
            Self::Perl(regex) => regex.is_match_bytes(text).unwrap_or(false),
        }
    }
}

/// Whether --accept-regex and --reject-regex let the walk have a URL.
pub(super) fn matches(opt: &Options, url: &Url) -> bool {
    let regex = |pattern: &Option<Pattern>, wanted: bool| match pattern {
        Some(pattern) => pattern.fits(show(url).as_bytes()) == wanted,
        None => true,
    };
    regex(&opt.accept_regex, true) && regex(&opt.reject_regex, false)
}
/// Whether -D and --exclude-domains let the walk go to a host.
fn resides(opt: &Options, url: &Url) -> bool {
    let host = |domain: &Vec<u8>| {
        let domain = domain
            .strip_prefix(b".")
            .unwrap_or(domain)
            .to_ascii_lowercase();
        let rest = url.host.strip_suffix(&domain[..]);
        rest.is_some_and(|rest| rest.is_empty() || rest.ends_with(b"."))
    };
    (opt.domains.is_empty() || opt.domains.iter().any(host)) && !opt.other_domains.iter().any(host)
}
/// Whether -I and -X let the walk go to a directory.
pub(super) fn inside(opt: &Options, url: &Url) -> bool {
    let path = url::decode(url.dir());
    let path = path.strip_suffix(b"/").unwrap_or(&path);
    // A plain name covers what is below it. A pattern stands for whole
    // directories, one part at a time.
    let inside = |name: &Vec<u8>| {
        let name = name.strip_prefix(b"/").unwrap_or(name);
        let name = [b"/", name.strip_suffix(b"/").unwrap_or(name)].concat();
        let name = name.strip_suffix(b"/").unwrap_or(&name);
        if wild(name) {
            let (names, parts) = (name.split(|b| *b == b'/'), path.split(|b| *b == b'/'));
            names.clone().count() == parts.clone().count()
                && names
                    .zip(parts)
                    .all(|(n, p)| matches_bytes(n, p, opt.ignore_case))
        } else {
            path.get(..name.len()).is_some_and(|start| {
                if opt.ignore_case {
                    start.eq_ignore_ascii_case(name)
                } else {
                    start == name
                }
            }) && matches!(path.get(name.len()), None | Some(b'/'))
        }
    };
    (opt.include.is_empty() || opt.include.iter().any(inside)) && !opt.exclude.iter().any(inside)
}
fn wild(name: &[u8]) -> bool {
    name.iter().any(|b| b"*?[".contains(b))
}
fn last(url: &Url) -> &[u8] {
    &url.path()[url.dir().len()..]
}
/// Whether -A and -R keep a file. Each entry is a suffix, or a pattern for
/// the whole name.
pub(super) fn fits(opt: &Options, name: &[u8]) -> bool {
    let fits = |entry: &Vec<u8>| {
        if wild(entry) {
            return matches_bytes(entry, name, opt.ignore_case);
        }
        let start = name.len().checked_sub(entry.len());
        let end = start.map(|start| &name[start..]);
        end.is_some_and(|end| match opt.ignore_case {
            true => end.eq_ignore_ascii_case(entry),
            false => end == entry,
        })
    };
    (opt.accept.is_empty() || opt.accept.iter().any(fits)) && !opt.reject.iter().any(fits)
}
/// Whether they keep the file of a URL. The query is not a part of the name.
pub(super) fn wants(opt: &Options, url: &Url) -> bool {
    match last(url) {
        b"" => fits(opt, opt.names.page.as_deref().unwrap_or(b"index.html")),
        name => fits(opt, &url::decode(name)),
    }
}
/// Whether the name says that the URL has links. The suffix can also be that of XHTML,
/// or another with one letter before html, as in .shtml.
fn leads(url: &Url) -> bool {
    let name = last(url).to_ascii_lowercase();
    let suffix = name.rsplitn(2, |b| *b == b'.').next();
    name.is_empty()
        || name.contains(&b'.')
            && matches!(suffix, Some(b"htm" | b"html" | [_, b'h', b't', b'm', b'l']))
}
/// A path without its escapes, for the comparison with a rule. %2F is not the slash
/// that parts directories, so it stays.
fn spelled(path: &[u8]) -> Vec<u8> {
    let mut parts: Vec<Vec<u8>> = Vec::new();
    let mut rest = path;
    while let Some(at) = rest.windows(3).position(|w| w.eq_ignore_ascii_case(b"%2f")) {
        parts.push(url::decode(&rest[..at]));
        rest = &rest[at + 3..];
    }
    parts.push(url::decode(rest));
    parts.join(&b"%2F"[..])
}
pub(super) fn blocked(rules: &[u8], path: &[u8]) -> bool {
    let path = spelled(path);
    let specific = rules.split(|b| *b == 10).any(|line| {
        let (key, value) = split(split(line, b'#').0, b':');
        key.trim_ascii().eq_ignore_ascii_case(b"user-agent")
            && value.trim_ascii().eq_ignore_ascii_case(b"Wget")
    });
    let mut active = false;
    let mut directives = false;
    let mut longest = 0;
    let mut deny = false;
    for line in rules.split(|b| *b == 10) {
        let (key, value) = split(split(line, b'#').0, b':');
        let key = key.trim_ascii();
        let value = value.trim_ascii();
        if key.eq_ignore_ascii_case(b"user-agent") {
            if directives {
                active = false;
                directives = false
            }
            active |= !specific && value == b"*" || value.eq_ignore_ascii_case(b"Wget");
        } else if active
            && (key.eq_ignore_ascii_case(b"allow") || key.eq_ignore_ascii_case(b"disallow"))
        {
            directives = true;
            let prefix = spelled(value.strip_suffix(b"*").unwrap_or(value));
            let disallow = key.eq_ignore_ascii_case(b"disallow");
            if !value.is_empty()
                && path.starts_with(&prefix)
                && (prefix.len() > longest || prefix.len() == longest && !disallow)
            {
                longest = prefix.len();
                deny = disallow;
            }
        }
    }
    deny
}
