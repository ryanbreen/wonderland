//! Make saved pages usable without the network (-k): a link to a saved file
//! becomes a relative path, and any other a whole URL.
use super::*;
use bu_http::auth::Login;
use letters::Letters;
use links::{Links, Mark};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};
use table::Table;

/// A saved file, by its directories below the -P directory and its name.
#[derive(Clone, PartialEq)]
pub(super) struct Place {
    pub dirs: Vec<OsString>,
    pub name: OsString,
    /// The name ends with what -E added.
    pub added: bool,
    /// This run replaced a page of an earlier one, whose original goes too.
    pub older: bool,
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
fn quote(out: &mut Vec<u8>, byte: u8) {
    out.extend(format!("%{byte:02X}").bytes())
}

/// A page to convert, and the URL that its links start from.
struct Page {
    url: Url,
    place: Rc<Place>,
    letters: Letters,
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
    /// The URLs whose files are of this run, and not of an earlier one, with the
    /// login that they came for.
    fresh: HashMap<Vec<u8>, Option<Login>>,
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
        mut place: Place,
        css: Option<(bool, Letters)>,
    ) {
        let name = opt.path(&place.dirs, &place.name);
        // What an earlier start of this run saved is no page of an earlier run.
        if let Some(page) = self.pages.get(&name).or_else(|| self.sheets.get(&name)) {
            place.older = page.place.older;
        }
        let place = Rc::new(place);
        for url in [asked, last] {
            self.files.insert(key(url), place.clone());
        }
        if let Some((css, letters)) = css {
            let page = Page {
                url: last.clone(),
                place,
                letters,
            };
            // A page that arrives again replaces the earlier copy.
            if css {
                self.sheets.insert(name, page);
            } else {
                self.pages.insert(name, page);
            }
        }
    }

    /// Remember that the file of a URL came whole.
    pub fn came(&mut self, url: &Url, login: Option<Login>) {
        self.fresh.insert(key(url), login);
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
        let fresh = self.fresh.get(&key) == Some(login);
        let place = self.files.get(&key).filter(|_| fresh)?;
        let mut now = Place::clone(place);
        now.settle(opt).ok()?;
        let name = opt.placed(&now.dirs, &now.name);
        let own = opt.path(&place.dirs, &place.name);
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
        let files = self.files.values();
        let files = files.map(|place| opt.path(&place.dirs, &place.name));
        let mut taken = files.collect();
        for (page, css) in pages.chain(sheets) {
            self.rewrite(page, css, &mut taken, opt)?;
            count += 1;
        }
        Ok(count)
    }

    /// Convert a page. `taken` has the files and the originals of this run.
    fn rewrite(
        &self,
        page: &Page,
        css: bool,
        taken: &mut HashSet<Vec<u8>>,
        opt: &Options,
    ) -> Result<()> {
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
        let mut file = if opt.backup {
            let place = &page.place;
            let (old, free) = target::originals(&parent, &place.name, place.added);
            let path = |name: &OsString| opt.path(&place.dirs, name);
            // Only the original of the page that was here makes room.
            let old = old.filter(|name| place.older && !taken.contains(&path(name)));
            let name = old.unwrap_or(free);
            own.publish(&entry(&parent, &name), true)?;
            taken.insert(path(&name));
            own.create_new(0o666)?
        } else {
            own.remove(false)?;
            own.create_new(0o666)?
        };
        file.write_all(&new)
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
            let made = self.link(base, link, &page.place.dirs, mark.tag.is_empty(), opt);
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
            let new = match mark.css {
                true => new,
                false => escape(&new, mark.single),
            };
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

    /// What a link becomes, and whether that is a file here. None leaves it.
    /// `style` says that it stands in a url() or a string of CSS.
    fn link(
        &self,
        base: &Url,
        link: &[u8],
        dirs: &[OsString],
        style: bool,
        opt: &Options,
    ) -> Option<(Vec<u8>, bool)> {
        let url = web::resolve(base, link, opt).ok()?;
        let fragment = link.iter().position(|b| *b == b'#');
        let fragment = fragment.map_or(&b""[..], |at| &link[at..]);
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
                [&link[..end], &name[..]].concat()
            }
            Some(place) => place.from(dirs, opt),
            None if link.windows(3).any(|w| w == b"://") => return None,
            None => {
                // A port that goes without saying is left out.
                let start = format!("{}://{}", scheme(&url), self::place(&url));
                [start.as_bytes(), &url.target].concat()
            }
        };
        if style {
            new = contained(&new);
        }
        new.extend(fragment);
        Some((new, place.is_some()))
    }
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
