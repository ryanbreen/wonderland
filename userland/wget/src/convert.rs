//! Make saved pages usable without the network (-k): a link to a saved file
//! becomes a relative path, and any other a whole URL.
use super::*;
use bu_http::auth::Login;
use letters::Letters;
use links::{Links, Mark};
use std::{collections::HashMap, rc::Rc};
use table::Table;

/// A saved file, by its directories below the -P directory and its name.
#[derive(Clone, PartialEq)]
pub(super) struct Place {
    pub dirs: Vec<OsString>,
    pub name: OsString,
    /// The name ends with what -E added.
    pub added: bool,
}
impl Place {
    /// The directory of the file, without following a symbolic link in it.
    fn parent(&self, opt: &Options) -> Result<Option<File>> {
        let mut parent = match &opt.prefix {
            Some(prefix) if opt.output.is_none() => Some(File::open(prefix)?),
            _ => None,
        };
        for dir in &self.dirs {
            parent = Some(entry(&parent, dir).open_component(false)?);
        }
        Ok(parent)
    }
    /// A page can have moved into a directory that later took its name.
    fn settle(&mut self, opt: &Options) -> Result<()> {
        let parent = self.parent(opt)?;
        if entry(&parent, &self.name).open_component(false).is_ok() {
            self.dirs
                .push(std::mem::replace(&mut self.name, "index.html".into()));
        }
        Ok(())
    }
    /// The way here from a file in `from`, quoted for a URL.
    fn from(&self, from: &[OsString], opt: &Options) -> Vec<u8> {
        let shared = from.iter().zip(&self.dirs).take_while(|(a, b)| a == b);
        let shared = shared.count();
        let mut out = b"../".repeat(from.len() - shared);
        for part in self.dirs[shared..].iter().chain([&self.name]) {
            if !out.is_empty() && !out.ends_with(b"/") {
                out.push(b'/');
            }
            for &b in part.as_bytes() {
                match b {
                    // GNU leaves the mark of a query alone unless -E also
                    // changed the name.
                    b'?' if !opt.adjust => out.push(b),
                    b'%' | b'#' | b';' | b'?' | b'\\' => quote(&mut out, b),
                    _ if b.is_ascii_graphic() => out.push(b),
                    _ => quote(&mut out, b),
                }
            }
        }
        if split(&out, b'/').0.contains(&b':') {
            // A colon in the first part would read as a scheme.
            out.splice(..0, *b"./");
        }
        out
    }
}
pub(super) fn quote(out: &mut Vec<u8>, byte: u8) {
    out.extend(format!("%{byte:02X}").bytes())
}

/// A page to convert, and the URL that its links start from.
struct Page {
    url: Url,
    place: Rc<Place>,
    letters: Letters,
    /// Something else is in the file now.
    gone: bool,
}
impl Page {
    /// What finds the links of the page.
    fn links(&self, css: bool, opt: &Options) -> Links {
        let mut links = match css {
            true => Links::css(),
            false => Links::page(opt.strict_comments),
        };
        links.letters = self.letters;
        links
    }
}

#[derive(Default)]
pub(super) struct Saved {
    files: HashMap<Vec<u8>, Rc<Place>>,
    /// The URLs that a redirect led to, by the paths of the files, which have the
    /// names of others.
    led: HashMap<Vec<u8>, Vec<Vec<u8>>>,
    /// The files that came whole in this run, by their paths. Each has its URLs
    /// with the logins that they came for.
    fresh: HashMap<Vec<u8>, [(Vec<u8>, Option<Login>); 2]>,
    pages: Table<Page>,
    sheets: Table<Page>,
}
fn key(url: &Url) -> Vec<u8> {
    let port = url.port.to_be_bytes();
    [&url.host[..], &port, &url.target].concat()
}
impl Saved {
    /// Note a file for the URLs that lead to it. `css` tells the kind of a
    /// page that needs converting, with its encoding.
    pub fn add(
        &mut self,
        opt: &Options,
        (asked, last): (&Url, &Url),
        place: Place,
        css: Option<(bool, Letters)>,
    ) {
        let name = opt.path(&place.dirs, &place.name);
        let place = Rc::new(place);
        for url in [asked, last] {
            self.files.insert(key(url), place.clone());
        }
        if key(asked) != key(last) {
            let led = self.led.entry(name.clone()).or_default();
            if !led.contains(&key(last)) {
                led.push(key(last));
            }
        }
        if let Some((css, letters)) = css {
            let page = Page {
                url: last.clone(),
                place,
                letters,
                gone: false,
            };
            // A page that arrives again replaces the earlier copy.
            if css {
                self.sheets.insert(name, page);
            } else {
                self.pages.insert(name, page);
            }
        }
    }

    /// Remember that a file came whole, with its URLs as in `add`.
    pub fn came(&mut self, path: Vec<u8>, urls: [(&Url, Option<Login>); 2]) {
        let urls = urls.map(|(url, login)| (key(url), login));
        self.fresh.insert(path, urls);
    }
    /// Forget what a file had, as something else goes there now. That holds for
    /// every URL that led to it.
    pub fn replaced(&mut self, opt: &Options, dirs: &[OsString], name: &OsStr) {
        self.end(opt, &opt.path(dirs, name));
        if let (true, Some((dir, above))) = (name == "index.html", dirs.split_last()) {
            // A page that moved in here is known by the name that it had.
            self.end(opt, &opt.path(above, dir));
        }
    }
    fn end(&mut self, opt: &Options, path: &[u8]) {
        for table in [&mut self.pages, &mut self.sheets] {
            if let Some(page) = table.get_mut(path) {
                page.gone = true;
            }
        }
        self.fresh.remove(path);
        // The URL that gave the file its name leads here with whatever is in it.
        for url in self.led.remove(path).unwrap_or_default() {
            let place = self.files.get(&url);
            if place.is_some_and(|place| opt.path(&place.dirs, &place.name) == path) {
                self.files.remove(&url);
            }
        }
    }
    /// The file that an earlier URL of the run left for this one. Another login can
    /// get another file. A page comes with its own URL and its links.
    pub fn earlier(
        &self,
        url: &Url,
        login: &Option<Login>,
        opt: &Options,
    ) -> Option<(Name, Option<(Url, Links)>)> {
        let key = key(url);
        let place = self.files.get(&key)?;
        let own = opt.path(&place.dirs, &place.name);
        let mut urls = self.fresh.get(&own)?.iter();
        urls.find(|(url, known)| *url == key && known == login)?;
        let mut now = Place::clone(place);
        now.settle(opt).ok()?;
        let name = opt.placed(&now.dirs, &now.name);
        let page = self.pages.get(&own).map(|page| (page, false));
        let page = page.or_else(|| Some((self.sheets.get(&own)?, true)));
        let Some((page, css)) = page else {
            return Some((name, None));
        };
        let file = entry(&now.parent(opt).ok()?, &now.name).open_read_nofollow();
        let mut links = page.links(css, opt);
        io::copy(&mut file.ok()?, &mut links).ok()?;
        links.finish();
        Some((name, Some((page.url.clone(), links))))
    }

    /// Convert every page, and return how many there were.
    pub fn convert(mut self, opt: &Options) -> Result<usize> {
        let mut settled = Vec::new();
        for place in self.files.values_mut() {
            let mut new = Place::clone(place);
            if opt.output.is_none() {
                new.settle(opt)?;
            }
            if new != **place {
                settled.push((place.clone(), Rc::new(new)));
            }
        }
        for (old, new) in settled {
            let places = self.files.values_mut();
            let pages = self.pages.values_mut().chain(self.sheets.values_mut());
            for place in places.chain(pages.map(|page| &mut page.place)) {
                if *place == old {
                    *place = new.clone();
                }
            }
        }
        let pages = self.pages.iter().map(|(_, page)| (page, false));
        let sheets = self.sheets.iter().map(|(_, page)| (page, true));
        let mut count = 0;
        for (page, css) in pages.chain(sheets).filter(|(page, _)| !page.gone) {
            self.rewrite(page, css, opt)?;
            count += 1;
        }
        Ok(count)
    }

    /// Convert a page.
    fn rewrite(&self, page: &Page, css: bool, opt: &Options) -> Result<()> {
        let name = opt.shown(&page.place.dirs, &page.place.name);
        opt.say(format_args!("Converting links in {name}... "));
        let parent = page.place.parent(opt)?;
        let own = entry(&parent, &page.place.name);
        let mut text = Vec::new();
        let mut old = own.open_read_nofollow()?;
        old.read_to_end(&mut text)?;
        let mut links = page.links(css, opt);
        links.write_all(&text)?;
        links.finish();
        let (new, [all, near, far]) = self.text(page, &text, &links, opt);
        if all == 0 {
            opt.say(format_args!("nothing to do.\n"));
            return Ok(());
        }
        opt.say(format_args!("{all}.\n{near}-{far}\n"));
        let mut backup = None;
        if opt.backup {
            let (kept, free) = target::originals(&parent, &page.place.name, page.place.added);
            let time = old.metadata()?.modified()?;
            if !kept.iter().any(|name| holds(&parent, name, &text, time)) {
                backup = Some(free);
            }
        }
        match backup {
            // No file makes room for it.
            Some(name) => own.publish(&entry(&parent, &name), false)?,
            None => own.remove(false)?,
        }
        own.create_new(0o666)?.write_all(&new)
    }

    /// The new text, with the numbers of all changes, of links to files, and of
    /// links to URLs.
    fn text(
        &self,
        page: &Page,
        text: &[u8],
        links: &Links,
        opt: &Options,
    ) -> (Vec<u8>, [usize; 3]) {
        let (mut near, mut far) = (0, 0);
        let base = links.base.as_ref();
        let base = base.and_then(|base| web::resolve(&page.url, base, opt).ok());
        let base = base.as_ref().unwrap_or(&page.url);
        let mut changes: Vec<(&Mark, Vec<u8>)> = Vec::new();
        let marked = links.found.iter().zip(&links.marks);
        for (link, mark) in marked {
            let made = self.link(base, link, &page.place.dirs, (mark, links.letters), opt);
            if let Some((mut new, local)) = made {
                if let Some(wait) = mark.wait {
                    new = [format!("{wait}; URL=").as_bytes(), &new].concat();
                }
                changes.push((mark, new));
                *(if local { &mut near } else { &mut far }) += 1;
            }
        }
        if let Some(mark) = &links.base_mark {
            // The links no longer start from it.
            changes.push((mark, Vec::new()));
        }
        let all = changes.len();
        changes.sort_by_key(|(mark, _)| mark.start);
        let mut out = Vec::with_capacity(text.len());
        let mut at = 0;
        for (mark, new) in changes {
            out.extend(&text[at..mark.start]);
            let mut new = match mark.css {
                true => new,
                false => escape(&new, mark.single),
            };
            // A base goes away with all that it has.
            if !new.is_empty() {
                new.extend(fragment(&text[mark.from..mark.to], mark, links.letters));
            }
            if mark.quoted || mark.css {
                out.extend(new);
            } else {
                out.extend([b"\"", &new[..], b"\""].concat());
            }
            at = mark.end;
        }
        out.extend(&text[at..]);
        (out, [all, near, far])
    }

    /// What a link becomes, without its fragment, and whether that is a file here.
    /// None leaves it.
    fn link(
        &self,
        base: &Url,
        link: &[u8],
        dirs: &[OsString],
        (mark, letters): (&Mark, Letters),
        opt: &Options,
    ) -> Option<(Vec<u8>, bool)> {
        let url = web::resolve(base, link, opt).ok()?;
        let place = self.files.get(&key(&url));
        let mut new = match place {
            // --convert-file-only leaves the way to the file as it is.
            Some(place) if !opt.convert => {
                let link = split(split(link, b'#').0, b'?').0;
                let end = link.iter().rposition(|b| *b == b'/').map_or(0, |at| at + 1);
                let own = Place {
                    dirs: Vec::new(),
                    ..Place::clone(place)
                };
                let name = own.from(&[], opt);
                [letters.quoted(&link[..end]), name].concat()
            }
            Some(place) => place.from(dirs, opt),
            None if link.windows(3).any(|w| w == b"://") => return None,
            None => {
                // A port that goes without saying is left out.
                let start = format!("{}://{}", scheme(&url), self::place(&url));
                [start.as_bytes(), &url.target].concat()
            }
        };
        // One of a url() or a string of CSS has no element.
        if mark.tag.is_empty() {
            new = contained(&new);
        }
        Some((new, place.is_some()))
    }
}

/// The fragment of a link with the bytes that the page has for it, as the page can
/// have the name of the place in its own encoding too.
fn fragment(raw: &[u8], mark: &Mark, letters: Letters) -> Vec<u8> {
    let marked = letters.marked(raw);
    let start = links::fragment(&marked, mark.css);
    let mut out = Vec::new();
    for (&byte, &own) in marked.iter().zip(raw).skip(start) {
        match byte {
            // The new value has quotes, and the old one had none.
            b'"' if !mark.quoted && !mark.css => out.extend(b"&quot;"),
            _ => out.push(own),
        }
    }
    out
}

/// Whether a file has this text already, and is no newer, so that -N can go by it.
fn holds(parent: &Option<File>, name: &OsStr, text: &[u8], time: SystemTime) -> bool {
    let same = || -> Result<bool> {
        let mut file = entry(parent, name).open_read_nofollow()?;
        let about = file.metadata()?;
        if !about.is_file() || about.len() != text.len() as u64 || about.modified()? > time {
            return Ok(false);
        }
        let mut own = Vec::new();
        file.read_to_end(&mut own)?;
        Ok(own == text)
    };
    same().unwrap_or(false)
}

/// A URL without what would end a url() or a string of CSS, or the style element
/// around them.
fn contained(url: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(url.len());
    for &b in url {
        match b {
            b'(' | b')' | b'\'' | b'"' | b'<' | b'>' => quote(&mut out, b),
            _ => out.push(b),
        }
    }
    out
}

/// Text for the inside of a quoted attribute. `single` says that its quotes are
/// apostrophes.
fn escape(text: &[u8], single: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for &b in text {
        match b {
            b'&' => out.extend(b"&amp;"),
            b'"' => out.extend(b"&quot;"),
            b'\'' if single => out.extend(b"&#39;"),
            b'<' => out.extend(b"&lt;"),
            b'>' => out.extend(b"&gt;"),
            _ => out.push(b),
        }
    }
    out
}
