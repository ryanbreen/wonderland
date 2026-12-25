use super::*;
use site_tests::{html, status, wget, Site};
/// Queue the links of a page.
fn scan(walk: &mut spider::Walk, base: &Url, page: &[u8], rules: &[u8]) -> Result<()> {
    let mut links = links::Links::default();
    links.write_all(page)?;
    links.finish();
    let barred = &mut |url: &Url| spider::blocked(rules, url.path());
    walk.follow(base, links, 0, &Options::default(), barred)
}
#[test]
fn existing_downloads() {
    const DATE: &str = "Last-Modified: Fri, 02 Jan 2026 03:04:05 GMT\r\n";
    let site = Site::new(|line, fields| match line {
        "GET /index.html" if fields.contains("If-Modified-Since: ") => {
            "HTTP/1.1 304 Not Modified\r\nConnection: close\r\n\r\n".into()
        }
        // A part that is longer than it says.
        "GET /index.html" if fields.contains("Range: bytes=3-") => {
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-5/6\r\n\
             Connection: close\r\nTransfer-Encoding: chunked\r\n\r\n4\r\ndefx\r\n0\r\n\r\n"
                .into()
        }
        "GET /child" => status("200 OK", DATE),
        _ => status("404 Not Found", ""),
    });
    std::fs::create_dir(site.dir()).unwrap();
    let page = site.dir().join("index.html");
    std::fs::write(&page, "<a href='child'>link</a>").unwrap();
    let url = format!("http://{}/index.html", site.origin);
    assert_eq!(wget(&["-qrN", &url]), 0);
    assert!(site.dir().join("child").exists());
    std::fs::write(&page, "abc").unwrap();
    assert_ne!(wget(&["-qxct1", &url]), 0);
    assert!(std::fs::metadata(page).unwrap().len() <= 6);
}
#[test]
fn resolve_and_confine_paths() {
    let base = Url::parse(b"https://a/dir/index?q").unwrap();
    let child = base.resolve(b"x/../raw%FF#link").unwrap();
    assert_eq!(child.target, b"/dir/raw%FF");
    assert_eq!(child.filename().unwrap(), b"raw\xff");
    assert!(!base.allows(&base.resolve(b"../out").unwrap(), true));
    assert!(!base.allows(&base.resolve(b"//b/dir/file").unwrap(), true));
    assert!(base.resolve(b"%2e%2e").unwrap().filename().is_err());
    assert!(base.resolve(b"a%2fb").unwrap().filename().is_err());
}
#[test]
fn uppercase_is_for_the_path_and_not_for_the_host() {
    let url = Url::parse(b"http://Shop.test:81/a/%c3b?q").unwrap();
    for (style, names) in [
        ("uppercase,ascii", ["shop.test:81", "A", "%C3B?Q"]),
        ("lowercase,ascii", ["shop.test:81", "a", "%c3b?q"]),
        ("vms", ["shop.test:81", "a", "\u{fffd}b@q"]),
    ] {
        let style = format!("--restrict-file-names={style}");
        let args = ["-x", &style, "x"].map(OsString::from);
        let (opt, _) = Options::parse(args.into_iter()).unwrap();
        let mut found = opt.folders(&url);
        found.push(opt.file_name(&url));
        let found: Vec<_> = found.iter().map(|name| name.to_string_lossy()).collect();
        assert_eq!(found, names);
    }
    // The type of a transfer over FTP names no other file.
    let (opt, _) = Options::parse([OsString::from("x")].into_iter()).unwrap();
    for (url, name) in [
        (&b"ftp://a/f;type=i"[..], "f"),
        (b"ftp://a/;type=d", "index.html"),
        (b"ftp://a/f;type=a.txt", "f;type=a.txt"),
        (b"http://a/f;type=i", "f;type=i"),
    ] {
        assert_eq!(opt.file_name(&Url::parse(url).unwrap()), name);
    }
}
#[test]
fn timestamps() {
    let d = b"Sun, 06 Nov 1994 08:49:37 GMT";
    let t = http_date(d).unwrap();
    assert_eq!(t.duration_since(UNIX_EPOCH).unwrap().as_secs(), 784111777);
    assert_eq!(format_date(t).unwrap().as_bytes(), d);
    let early = b"Wed, 31 Dec 1969 23:59:50 GMT";
    let t = http_date(early).unwrap();
    assert_eq!(t, UNIX_EPOCH - Duration::from_secs(10));
    assert_eq!(format_date(t).unwrap().as_bytes(), early);
    assert_eq!(seconds(t + Duration::from_millis(1)), Some(-10));
}
#[test]
fn wrong_resume() {
    for good in [
        b"bytes 3-5/6".as_slice(),
        b"bytes 3-5/*",
        b"3-5/6",
        b"bytes: 3-5/6",
    ] {
        assert_eq!(range(good, 3, None).unwrap(), (3, 6));
    }
    // Another request gets the rest.
    assert_eq!(range(b"bytes 3-4/6", 3, Some(6)).unwrap(), (2, 6));
    for bad in [
        b"bytes 2-5/6".as_slice(),
        b"bytes 3-9/6",
        b"bytes 3-2/6",
        b"bytes */6",
        b"bytes 3-18446744073709551615/*",
    ] {
        assert!(range(bad, 3, None).is_err());
    }
    assert!(range(b"bytes 3-5/*", 3, Some(6)).is_ok());
    assert!(range(b"bytes 3-5/*", 3, Some(10)).is_err());
}

#[test]
fn large_mirror() {
    // A page of 5 MiB replaces an older file, and its links are found.
    let site = Site::new(|line, _| match line {
        "GET /index.html" => html(&("<a href=child>".to_owned() + &" ".repeat((5 << 20) - 14))),
        "GET /child" => html("1"),
        _ => status("404 Not Found", ""),
    });
    std::fs::create_dir(site.dir()).unwrap();
    let page = site.dir().join("index.html");
    std::fs::write(&page, "previous").unwrap();
    File::open(&page).unwrap().set_modified(UNIX_EPOCH).unwrap();
    assert_eq!(
        wget(&["-qm", &format!("http://{}/index.html", site.origin)]),
        0
    );
    assert_eq!(std::fs::metadata(page).unwrap().len(), 5 << 20);
    assert_eq!(site.read("child"), "1");
}

#[test]
fn upgrade_root() -> Result<()> {
    let mut walk = spider::Walk::new(Url::parse(b"http://a/")?);
    scan(
        &mut walk,
        &Url::parse(b"https://a/")?,
        b"<a href='page'>",
        b"",
    )?;
    assert!(walk
        .queue()
        .iter()
        .any(|url| url.path() == b"/page" && url.scheme == Scheme::Https));
    Ok(())
}

#[test]
fn resume_complete() {
    let site = Site::new(|line, _| match line {
        "GET /index.html" => status("416 Range Not Satisfiable", "Content-Range: bytes */16\r\n"),
        "GET /child" => html("1"),
        _ => status("404 Not Found", ""),
    });
    std::fs::create_dir(site.dir()).unwrap();
    std::fs::write(site.dir().join("index.html"), "<a href='child'>").unwrap();
    assert_eq!(
        wget(&["-qrc", &format!("http://{}/index.html", site.origin)]),
        0
    );
    assert_eq!(site.read("child"), "1");
}

#[test]
fn robots_redirect() {
    let site = Site::new(|line, _| match line {
        "GET /" => html("<a href=private/x><a href=open>"),
        "GET /robots.txt" => status("302 Found", "Location: /rules\r\n"),
        "GET /rules" => html("User-agent: *\nDisallow: /private\n"),
        _ => html("ok"),
    });
    assert_eq!(wget(&["-qr", &format!("http://{}/", site.origin)]), 0);
    assert_eq!(
        site.lines(),
        ["GET /", "GET /robots.txt", "GET /rules", "GET /open"]
    );
}
#[test]
fn robots_specific() -> Result<()> {
    let url = Url::parse(b"https://a/")?;
    let mut walk = spider::Walk::new(url.clone());
    let rules = b"User-agent: *\nDisallow: /\nUser-agent: Wget\nDisallow: /private\n";
    scan(&mut walk, &url, b"<a href=public><a href=private>", rules)?;
    assert_eq!(walk.queue().len(), 2);
    assert_eq!(walk.queue().last().unwrap().path(), b"/public");
    Ok(())
}

#[test]
fn robots_rules_and_paths_can_have_escapes() {
    for (rule, path, out) in [
        ("/%61", "/a.html", true),
        ("/a b", "/a%20b", true),
        ("/a%2cb", "/a,b", true),
        ("/a%2Fb", "/a/b", false),
        ("/a%2Fb", "/a%2fb", true),
        ("/a/", "/a%2Fb", false),
        ("/a%b", "/a%25b", true),
    ] {
        let rules = format!("User-agent: *\nDisallow: {rule}\n");
        let blocked = spider::blocked(rules.as_bytes(), path.as_bytes());
        assert_eq!(blocked, out, "{rule} {path}");
    }
}

#[test]
fn document_base() -> Result<()> {
    let url = Url::parse(b"https://a/")?;
    let mut walk = spider::Walk::new(url.clone());
    scan(
        &mut walk,
        &url,
        b"<base href='/sub/'><a href='x.html'>",
        b"",
    )?;
    assert_eq!(walk.queue().len(), 2);
    assert_eq!(walk.queue().last().unwrap().path(), b"/sub/x.html");
    Ok(())
}

/// As in GNU wget 1.25.0, which takes these links with -L and -np too.
#[test]
fn links_to_ftp_are_absolute_and_have_no_parent() -> Result<()> {
    let url = Url::parse(b"http://a/d/")?;
    let args = ["-r", "-L", "-np", "--follow-ftp", "http://a/d/"];
    let (opt, _) = Options::parse(args.into_iter().map(OsString::from)).unwrap();
    let mut links = links::Links::default();
    links.write_all(b"<a href=ftp://a/x><a href=ftp://b/y><a href=/z><a href=../z>")?;
    links.finish();
    let mut walk = spider::Walk::new(url.clone());
    walk.follow(&url, links, 0, &opt, &mut |_| false)?;
    let found = Vec::from_iter(walk.queue().iter().map(show));
    assert_eq!(found, ["http://a/d/", "ftp://a/x", "ftp://b/y"]);
    Ok(())
}

#[test]
fn option_spellings() {
    let (opts, _) = Options::parse(
        ["-rnp", "--no-check-cert", "--output-d=file", "url"]
            .into_iter()
            .map(OsString::from),
    )
    .unwrap();
    assert!(opts.recursive && opts.no_parent && opts.security.insecure);
    assert_eq!(opts.output.as_deref(), Some(OsStr::new("file")));
    assert!(Options::parse(["--no", "url"].into_iter().map(OsString::from)).is_err());
}

/// The page of a directory first has the name that the link gave it, and moves
/// when a file needs the directory.
#[test]
fn directory_redirect() {
    let site = Site::new(|line, _| match line {
        "GET /docs" => status("301 Moved", "Location: /docs/\r\n"),
        "GET /docs/" => html("<a href=one.html>"),
        "GET /docs/one.html" => html("1"),
        _ => status("404 Not Found", ""),
    });
    let url = format!("http://{}/docs", site.origin);
    assert_eq!(wget(&["-qr", &url]), 0);
    assert_eq!(site.read("docs/index.html"), "<a href=one.html>");
    assert_eq!(site.read("docs/one.html"), "1");
}
/// Read one request from a test peer: the head, and a body of the length
/// it gives.
fn take_request(stream: &std::net::TcpStream) -> Result<Vec<u8>> {
    let mut input = BufReader::new(stream.take(65536));
    let mut request = Vec::new();
    let mut length = 0;
    loop {
        let start = request.len();
        if input.read_until(10, &mut request)? == 0 {
            return Ok(request);
        }
        let line = request[start..].to_ascii_lowercase();
        if let Some(value) = line.strip_prefix(b"content-length:") {
            length = std::str::from_utf8(value.trim_ascii())
                .unwrap()
                .parse()
                .unwrap();
        }
        if line == b"\r\n" {
            break;
        }
    }
    let mut body = vec![0; length];
    input.read_exact(&mut body)?;
    request.extend(body);
    Ok(request)
}
// --post-data sends a POST with the data. A 303 changes the method
// to GET, as the wget manual describes.
#[test]
fn post_data_and_see_other() -> Result<()> {
    use std::net::{Ipv4Addr, TcpListener};
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let url = format!("http://{}/notes", listener.local_addr()?);
    let worker = std::thread::spawn(move || -> Result<Vec<Vec<u8>>> {
        let mut seen = Vec::new();
        for reply in [
            b"HTTP/1.1 303 See Other\r\nLocation: /notes/7\r\nContent-Length: 0\r\n\r\n".as_slice(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nstored",
        ] {
            let (mut stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            seen.push(take_request(&stream)?);
            stream.write_all(reply)?;
        }
        Ok(seen)
    });
    let name = std::env::temp_dir().join(format!("wget-post-{}.json", std::process::id()));
    let (opt, urls) = Options::parse(
        [
            OsString::from("-q"),
            "--post-data".into(),
            "title=b\u{e9}ans".into(),
            "-O".into(),
            name.clone().into(),
            url.into(),
        ]
        .into_iter(),
    )
    .unwrap();
    let mut job = Job::new(&opt);
    job.run(urls)?;
    let seen = worker.join().unwrap()?;
    let saved = std::fs::read(&name)?;
    std::fs::remove_file(&name)?;
    assert_eq!(job.status, 0);
    assert_eq!(saved, b"stored");
    assert!(seen[0].starts_with(b"POST /notes HTTP/1.1\r\n"));
    assert!(seen[0].ends_with(
        b"Content-Type: application/x-www-form-urlencoded\r\nContent-Length: 12\r\n\r\ntitle=b\xc3\xa9ans"
    ));
    assert!(seen[1].starts_with(b"GET /notes/7 HTTP/1.1\r\n"));
    assert!(seen[1].ends_with(b"\r\n\r\n"));
    Ok(())
}
#[test]
fn post_data_and_post_file_conflict() {
    let words = |list: &[&str]| list.iter().map(OsString::from).collect::<Vec<_>>();
    let (opt, _) =
        Options::parse(words(&["--post-data=x", "--post-file", "f", "u"]).into_iter()).unwrap();
    assert_eq!(
        opt.conflict().as_deref(),
        Some("You cannot specify both --post-data and --post-file.\n")
    );
    let (opt, _) = Options::parse(words(&["--post-f=f", "u"]).into_iter()).unwrap();
    assert_eq!(opt.post_file.as_deref(), Some(OsStr::new("f")));
    assert_eq!(opt.conflict(), None);
}
