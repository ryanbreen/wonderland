//! Whole downloads from loopback sites, one test per reported failure.
use super::{options::size, *};
use std::{
    net::{Ipv4Addr, TcpListener},
    path::PathBuf,
    sync::{Arc, Mutex},
};

/// Each request as its first line and its header fields.
type Log = Arc<Mutex<Vec<(String, String)>>>;

pub(super) struct Site {
    pub origin: String,
    log: Log,
}
impl Site {
    /// Serve until the test process ends. The answer gets "GET /path".
    pub fn new(answer: impl Fn(&str, &str) -> String + Send + 'static) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let origin = listener.local_addr().unwrap().to_string();
        let log = Log::default();
        let seen = log.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut input = BufReader::new(&stream);
                let mut line = String::new();
                input.read_line(&mut line).unwrap();
                let mut fields = String::new();
                while input.read_line(&mut fields).unwrap() > 2 {}
                let line = line.split(" HTTP/").next().unwrap().to_owned();
                let reply = answer(&line, &fields);
                seen.lock().unwrap().push((line, fields));
                // A client that read enough may already be gone.
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        Self { origin, log }
    }
    /// A site of HTML pages. Any other path is missing.
    fn pages(pages: &'static [(&'static str, &'static str)]) -> Self {
        Self::new(|line, _| {
            let path = line.split(' ').nth(1).unwrap();
            match pages.iter().find(|(name, _)| *name == path) {
                Some((_, body)) => html(body),
                None => status("404 Not Found", ""),
            }
        })
    }
    pub fn dir(&self) -> PathBuf {
        PathBuf::from(&self.origin)
    }
    pub fn read(&self, name: &str) -> String {
        let path = self.dir().join(name);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }
    pub fn lines(&self) -> Vec<String> {
        let log = self.log.lock().unwrap();
        log.iter().map(|(line, _)| line.clone()).collect()
    }
    /// The Authorization field of each request, or a dash.
    pub fn logins(&self) -> Vec<String> {
        let log = self.log.lock().unwrap();
        log.iter()
            .map(|(_, fields)| {
                let field = fields
                    .lines()
                    .find_map(|f| f.strip_prefix("Authorization: "));
                field.unwrap_or("-").to_owned()
            })
            .collect()
    }
    /// The header fields of all requests.
    pub fn fields(&self) -> String {
        let log = self.log.lock().unwrap();
        log.iter().map(|(_, fields)| &fields[..]).collect()
    }
}
impl Drop for Site {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.dir());
    }
}
pub(super) fn status(line: &str, fields: &str) -> String {
    format!("HTTP/1.1 {line}\r\nConnection: close\r\nContent-Length: 0\r\n{fields}\r\n")
}
pub(super) fn html(body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}
/// Run a command line, and return its exit status.
pub(super) fn wget(args: &[&str]) -> u8 {
    let (mut opt, urls) = Options::parse(args.iter().map(OsString::from)).unwrap();
    warc::begin(&mut opt).unwrap();
    let mut job = Job::new(&opt);
    job.run(urls).unwrap();
    assert!(opt.archive.as_ref().is_none_or(|own| own.finish(&opt)));
    job.status
}

#[test]
fn page_and_directory_share_a_name() {
    for index in [
        "<a href=/p>p</a><a href=/p/one.html>1</a>",
        "<a href=/p/one.html>1</a><a href=/p>p</a>",
    ] {
        let site = Site::new(move |line, _| match line {
            "GET /" => html(index),
            "GET /p" => html("page"),
            "GET /p/one.html" => html("one"),
            _ => status("404 Not Found", ""),
        });
        let url = format!("http://{}/", site.origin);
        // The second run finds the names of the first one.
        for _ in 0..2 {
            assert_eq!(wget(&["-qm", &url]), 0);
            assert_eq!(site.read("p/index.html"), "page");
            assert_eq!(site.read("p/one.html"), "one");
            assert_eq!(std::fs::read_dir(site.dir().join("p")).unwrap().count(), 2);
        }
    }
    // The page, the directory's own index, and a child keep separate files.
    let site = Site::pages(&[
        (
            "/",
            "<a href=/p>p</a><a href=/p/>i</a><a href=/p/one.html>1</a>",
        ),
        ("/p", "page"),
        ("/p/", "index"),
        ("/p/one.html", "one"),
    ]);
    assert_eq!(wget(&["-qr", &format!("http://{}/", site.origin)]), 0);
    assert_eq!(site.read("p/index.html"), "page");
    assert_eq!(site.read("p/index.html.1"), "index");
    assert_eq!(site.read("p/one.html"), "one");
}

#[test]
fn numbered_names_do_not_replace_files() {
    let site = Site::pages(&[
        ("/", "<a href=/p>p</a><a href=/p/>i</a>"),
        (
            "/all",
            "<a href=/p>p</a><a href=/p/index.html.1>1</a><a href=/p/>i</a>",
        ),
        ("/p", "page"),
        ("/p/", "index"),
        ("/p/index.html.1", "one"),
    ]);
    // A file from before the download.
    std::fs::create_dir_all(site.dir().join("p")).unwrap();
    std::fs::write(site.dir().join("p/index.html.1"), "mine").unwrap();
    assert_eq!(wget(&["-qr", &format!("http://{}/", site.origin)]), 0);
    assert_eq!(site.read("p/index.html"), "page");
    assert_eq!(site.read("p/index.html.1"), "mine");
    assert_eq!(site.read("p/index.html.2"), "index");
    // A page of the same download.
    std::fs::remove_dir_all(site.dir()).unwrap();
    assert_eq!(wget(&["-qr", &format!("http://{}/all", site.origin)]), 0);
    assert_eq!(site.read("p/index.html"), "page");
    assert_eq!(site.read("p/index.html.1"), "one");
    assert_eq!(site.read("p/index.html.2"), "index");
}

#[test]
fn only_pages_of_the_walk_make_room_for_a_directory() {
    let pages = &[
        ("/", "<a href=/p/one.html>1</a>"),
        ("/all", "<a href=/p>p</a><a href=/p/one.html>1</a>"),
        ("/p", "page"),
        ("/p/one.html", "one"),
    ];
    let site = Site::pages(pages);
    std::fs::create_dir(site.dir()).unwrap();
    std::fs::write(site.dir().join("p"), "mine").unwrap();
    assert_eq!(wget(&["-qr", &format!("http://{}/", site.origin)]), 3);
    assert_eq!(site.read("p"), "mine");
    // A mirror whose page has gained children since the last run.
    assert_eq!(wget(&["-qr", &format!("http://{}/all", site.origin)]), 0);
    assert_eq!(site.read("p/index.html"), "page");
    assert_eq!(site.read("p/one.html"), "one");
}

fn guarded(challenge: &'static str) -> Site {
    Site::new(move |line, fields| {
        if fields.contains("Authorization: ") {
            html(if line == "GET /d/" {
                "<a href=x>x</a>"
            } else {
                "ok"
            })
        } else {
            status(
                "401 Unauthorized",
                &format!("WWW-Authenticate: {challenge}\r\n"),
            )
        }
    })
}

#[test]
fn login_answers_a_challenge() {
    let site = guarded("Basic realm=\"r\"");
    let out = format!("login-{}", std::process::id());
    let plain = format!("http://{}/a", site.origin);
    let named = format!("http://u:p@{}/a", site.origin);
    let basic = "Basic dTpw";
    assert_eq!(wget(&["-q", "-O", &out, &named]), 0);
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "ok");
    assert_eq!(
        wget(&["-q", "-O", &out, "--user=u", "--password=p", &plain]),
        0
    );
    let http = ["--http-user=u", "--http-password=p"];
    assert_eq!(wget(&["-q", "-O", &out, http[0], http[1], &plain]), 0);
    assert_eq!(site.logins(), ["-", basic, "-", basic, "-", basic]);
    // A request without a full login stays without one.
    assert_eq!(wget(&["-q", "-O", &out, &plain]), 6);
    assert_eq!(wget(&["-q", "-O", &out, "--user=u", &plain]), 6);
    assert_eq!(site.logins()[6..], ["-", "-"]);
    std::fs::remove_file(out).unwrap();

    // One challenge covers the directory, and Digest counts its requests.
    let site = guarded("Digest realm=\"r\", nonce=\"n\", qop=\"auth\"");
    let url = format!("http://u:p@{}/d/", site.origin);
    assert_eq!(wget(&["-qr", &url]), 0);
    assert_eq!(site.read("d/x"), "ok");
    let logins = site.logins();
    let count = |n: &str| logins.iter().filter(|l| l.contains(n)).count();
    assert!(logins[1].starts_with("Digest username=\"u\", realm=\"r\""));
    assert_eq!((count("nc=00000001"), count("nc=00000002")), (2, 1));
}

#[test]
fn login_never_reaches_another_server() {
    let other = guarded("Basic realm=\"r\"");
    let out = format!("other-{}", std::process::id());
    for login in ["", "u:p@"] {
        let target = format!("http://{login}{}/a", other.origin);
        let site = Site::new(move |_, fields| {
            if fields.contains("Authorization: ") {
                status("302 Found", &format!("Location: {target}\r\n"))
            } else {
                status("401 Unauthorized", "WWW-Authenticate: Basic realm=r\r\n")
            }
        });
        let url = format!("http://u:p@{}/a", site.origin);
        assert_ne!(wget(&["-q", "-O", &out, &url]), 0);
        assert_eq!(site.logins(), ["-", "Basic dTpw"]);
    }
    // The first redirect arrived without a login. The second one, which names
    // its own login, was not followed.
    assert_eq!(other.logins(), ["-"]);
    std::fs::remove_file(out).unwrap();
}

#[test]
fn ftp_login_refusal_has_its_own_status() {
    // The replies to USER, PASS, SYST, PWD, TYPE, and CWD.
    for (replies, code) in [
        (&["331 word", "530 no"][..], 6),
        // This server can let the next connection in.
        (&["530 no"], 4),
        (&["331 word", "332 account"], 6),
        (
            &[
                "331 word",
                "230 in",
                "215 UNIX",
                "257 \"/\"",
                "200 ok",
                "550 missing",
            ],
            8,
        ),
    ] {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let origin = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let mut stream = listener.accept().unwrap().0;
            let mut input = BufReader::new(stream.try_clone().unwrap());
            stream.write_all(b"220 ready\r\n").unwrap();
            for reply in replies {
                input.read_line(&mut String::new()).unwrap();
                stream.write_all(format!("{reply}\r\n").as_bytes()).unwrap();
            }
        });
        let url = format!("ftp://{origin}/d/f");
        let args = ["-qt1", "--spider", "--user=u", "--password=p", &url];
        assert_eq!(wget(&args), code, "{replies:?}");
        server.join().unwrap();
    }
}

#[test]
fn every_port_of_the_first_host() -> Result<()> {
    let mut walk = spider::Walk::new(Url::parse(b"http://a:8080/")?);
    let mut links = links::Links::default();
    links.write_all(
        b"<a href=http://a:8080/old><a href=https://a/new><a href=/here>\
          <a href=http://a/port><a href=https://b/host><a href=https://a:444/port>",
    )?;
    links.finish();
    let free = &mut |_: &Url| false;
    walk.follow(
        &Url::parse(b"https://a/")?,
        links,
        0,
        &Options::default(),
        free,
    )?;
    let queue = walk.queue();
    let paths: Vec<_> = queue.iter().map(|url| url.path()).collect();
    let want = [&b"/"[..], b"/old", b"/new", b"/here", b"/port", b"/port"];
    assert_eq!(paths, want);
    Ok(())
}

#[test]
fn links_of_a_complete_page_without_a_suffix() {
    const PAGE: &str = "<a href=/next.html>n</a>";
    // RFC 9110 section 9.3.2: a HEAD reply can omit the type.
    for (kind, head, followed) in [
        ("text/html", "typed", true),
        ("text/html", "refused", true),
        ("text/html", "untyped", true),
        ("application/octet-stream", "typed", false),
    ] {
        let site = Site::new(move |line, fields| match line {
            "GET /about" if fields.contains("Range: ") => status(
                "416 Range Not Satisfiable",
                &format!("Content-Range: bytes */{}\r\n", PAGE.len()),
            ),
            "HEAD /about" if head == "refused" => status("405 Method Not Allowed", ""),
            "HEAD /about" if head == "untyped" => status("200 OK", ""),
            "GET /about" | "HEAD /about" => status("200 OK", &format!("Content-Type: {kind}\r\n")),
            "GET /next.html" => html("next"),
            _ => status("404 Not Found", ""),
        });
        std::fs::create_dir(site.dir()).unwrap();
        std::fs::write(site.dir().join("about"), PAGE).unwrap();
        let url = format!("http://{}/about", site.origin);
        assert_eq!(wget(&["-qcr", &url]), 0);
        assert_eq!(site.read("about"), PAGE);
        assert_eq!(
            site.dir().join("next.html").exists(),
            followed,
            "{kind} {head}"
        );
    }
}

#[test]
fn many_links_are_all_queued() -> Result<()> {
    let root = Url::parse(b"http://a/")?;
    let mut walk = spider::Walk::new(root.clone());
    let mut links = links::Links::default();
    // More than 4096 links, and more than 4 MiB of them.
    let long = "x".repeat(1000);
    for i in 0..6000 {
        write!(links, "<a href='{i}{long}'>")?;
    }
    links.finish();
    walk.follow(&root, links, 0, &Options::default(), &mut |_| false)?;
    assert_eq!(walk.queue().len(), 6001);
    Ok(())
}

#[test]
fn level_and_quota() {
    for (spec, bytes) in [
        ("0", Some(0)),
        ("inf", Some(0)),
        ("12", Some(12)),
        ("1.5k", Some(1536)),
        (".5M", Some(1 << 19)),
        ("2g", Some(2 << 30)),
        ("1T", Some(1 << 40)),
        ("99999999t", None),
        ("", None),
        (".", None),
        ("-1", None),
        ("1kb", None),
    ] {
        assert_eq!(size(spec.as_bytes()), bytes, "{spec}");
    }
    let depth = |args: &[&str]| {
        let args = args.iter().chain(&["u"]).map(OsString::from);
        let opt = Options::parse(args).unwrap().0;
        let walk = spider::Walk::new(Url::parse(b"http://a/").unwrap());
        (0..100).find(|depth| !walk.descend(&opt, *depth))
    };
    assert_eq!(depth(&["-r"]), Some(5));
    assert_eq!(depth(&["-rl2"]), Some(2));
    assert_eq!(depth(&["-r", "--level=inf"]), None);
    assert_eq!(depth(&["-m"]), None);
    assert_eq!(depth(&["-m", "-l", "3"]), Some(3));
    assert_eq!(depth(&["-l3", "-m"]), None);
    // The original takes a level that has no digits for no limit.
    for bad in ["-l-1", "-Q1b"] {
        assert!(Options::parse([bad, "u"].iter().map(OsString::from)).is_err());
    }

    let site = Site::pages(&[
        ("/", "<a href=/a>a</a><a href=/b>b</a>"),
        ("/a", "0123456789"),
        ("/b", "0123456789"),
    ]);
    let url = format!("http://{}/", site.origin);
    // 32 bytes of page and 10 of `a` pass the quota. The file is complete.
    assert_eq!(wget(&["-qr", "-Q41", &url]), 0);
    assert_eq!(site.lines(), ["GET /", "GET /robots.txt", "GET /a"]);
    assert_eq!(site.read("a"), "0123456789");
    // A quota that is reached exactly is not exceeded.
    assert_eq!(wget(&["-qr", "-Q42", &url]), 0);
    assert_eq!(site.lines().last().unwrap(), "GET /b");
}

#[test]
fn a_secret_header_stays_with_its_server() {
    let other = Site::new(|_, _| html("ok"));
    let to = format!("Location: http://{}/\r\n", other.origin);
    let site = Site::new(move |_, _| status("302 Found", &to));
    let out = format!("header-{}", std::process::id());
    let url = format!("http://{}/", site.origin);
    let header = [
        "--header=Authorization: Bearer word",
        "--header=X-Plain: yes",
    ];
    assert_eq!(wget(&["-q", "-O", &out, header[0], header[1], &url]), 0);
    std::fs::remove_file(out).unwrap();
    assert_eq!(site.logins(), ["Bearer word"]);
    assert_eq!(other.logins(), ["-"]);
    assert!(other.log.lock().unwrap()[0].1.contains("X-Plain: yes"));
}

/// The suite's /echo sorts them, so its cases do not see the order.
#[test]
fn the_fields_of_the_user_come_last_or_in_place() {
    let site = Site::new(|_, _| html("ok"));
    let url = format!("http://{}/", site.origin);
    let args = [
        "-qO/dev/null",
        "--header=X-A: 1",
        "--header=Accept: b/c",
        "--header=Content-Length: 1",
        "--post-data=abc",
        &url,
    ];
    assert_eq!(wget(&args), 0);
    let fields = site.fields();
    let names = fields.lines().filter_map(|line| line.split_once(':'));
    let names: Vec<_> = names.map(|(name, _)| name).collect();
    let want = "Host User-Agent Accept Accept-Encoding Connection Content-Type Content-Length X-A";
    assert_eq!(names.join(" "), want);
    assert!(fields.contains("Accept: b/c\r\n") && fields.contains("Content-Length: 3\r\n"));
}

#[test]
fn a_secret_header_goes_to_the_same_host_over_tls() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let to = format!("Location: https://{}/\r\n", listener.local_addr().unwrap());
    let peer = std::thread::spawn(move || {
        let stream = listener.accept().unwrap().0;
        let own = bu_tls::fixture::Site::default();
        let mut stream = BufReader::new(bu_tls::fixture::accept(stream, &own).unwrap());
        let mut fields = String::new();
        while stream.read_line(&mut fields).unwrap() > 2 {}
        stream.get_mut().write_all(html("ok").as_bytes()).unwrap();
        fields
    });
    let site = Site::new(move |_, _| status("302 Found", &to));
    let out = format!("secure-{}", std::process::id());
    let url = format!("http://{}/", site.origin);
    let header = "--header=Authorization: Bearer word";
    let args = [
        "-q",
        "--no-check-certificate",
        "--no-hsts",
        "-O",
        &out,
        header,
        &url,
    ];
    assert_eq!(wget(&args), 0);
    std::fs::remove_file(out).unwrap();
    let fields = peer.join().unwrap();
    assert!(
        fields.contains("Authorization: Bearer word\r\n"),
        "{fields}"
    );
}

/// The page of an error is not the file that the server tells the time of. A check keeps the
/// name of the rules, unless a file of the user has it.
#[test]
fn the_time_of_an_error_and_the_name_of_the_rules() {
    let site = Site::new(|line, _| {
        let old = "Last-Modified: Tue, 14 Nov 2023 22:13:20 GMT\r\n";
        match line {
            "GET /" | "HEAD /" => html("<a href=gone>1</a>"),
            "GET /robots.txt" => status("200 OK", ""),
            _ => status("404 Not Found", old),
        }
    });
    let url = format!("http://{}/", site.origin);
    let start = std::time::SystemTime::now() - Duration::from_secs(60);
    assert_eq!(
        wget(&["-qx", "--content-on-error", &format!("{url}gone")]),
        8
    );
    let file = std::fs::metadata(site.dir().join("gone")).unwrap();
    assert!(file.modified().unwrap() > start);
    let log = format!("rules-{}", std::process::id());
    let told = |name: &str| {
        let args = ["-nv", "-r", "--spider", "-o", &log, &url];
        let (mut opt, urls) = Options::parse(args.iter().map(OsString::from)).unwrap();
        opt.open_log().unwrap();
        Job::new(&opt).run(urls).unwrap();
        let text = std::fs::read_to_string(&log).unwrap();
        std::fs::remove_file(&log).unwrap();
        let name = format!("-> \"{}/{name}\"", site.origin);
        assert!(text.contains(&name), "{text}");
    };
    told("robots.txt");
    std::fs::write(site.dir().join("robots.txt"), "mine").unwrap();
    told("robots.txt.tmp");
    assert_eq!(site.read("robots.txt"), "mine");
}

#[test]
fn another_try_continues_or_starts_over() {
    // The first reply ends early.
    for (args, second) in [(&["-qt2"][..], "-"), (&["-qct2"], "Range: bytes=3-")] {
        let turn = std::cell::Cell::new(0);
        let site = Site::new(move |_, fields| {
            turn.set(turn.get() + 1);
            let head = "HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\n";
            match turn.get() {
                1 => format!("{head}abc"),
                _ if fields.contains("Range: bytes=3-") => "HTTP/1.1 206 Partial Content\r\n\
                    Content-Range: bytes 3-5/6\r\nContent-Length: 3\r\n\r\ndef"
                    .into(),
                _ => format!("{head}abcdef"),
            }
        });
        let url = format!("http://{}/file", site.origin);
        let dir = format!("-P{}", site.origin);
        let quick = "--waitretry=0";
        assert_eq!(wget(&[args, &[quick, &dir, &url]].concat()), 0);
        assert_eq!(site.read("file"), "abcdef");
        let log = site.log.lock().unwrap();
        assert_eq!(log.len(), 2);
        assert!(second == "-" || log[1].1.contains(second));
    }
}

#[test]
fn another_try_ends_where_the_first_one_said() {
    // The first reply tells ten bytes, and brings three.
    for second in [
        "206 Partial Content\r\nContent-Range: bytes 3-5/*",
        "206 Partial Content\r\nContent-Range: bytes 3-5/6",
        "416 Range Not Satisfiable\r\nContent-Range: bytes */3",
    ] {
        let site = Site::new(move |_, fields| match fields.contains("Range: bytes=3-") {
            true => format!("HTTP/1.1 {second}\r\nConnection: close\r\n\r\ndef"),
            false => "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nabc".into(),
        });
        let url = format!("http://{}/file", site.origin);
        let dir = format!("-P{}", site.origin);
        assert_eq!(wget(&["-qt3", "--waitretry=0", &dir, &url]), 4, "{second}");
        assert_eq!((site.read("file"), site.lines().len()), ("abc".into(), 2));
    }
}

#[test]
fn a_server_that_sends_parts_gets_a_request_for_each() {
    for (tries, code, whole) in [("-t3", 0, "abcdefgh"), ("-t2", 4, "abcdef")] {
        let site = Site::new(|_, fields| {
            let from = fields.split_once("bytes=").unwrap().1[..1].parse().unwrap();
            let part: &str = &"abcdefgh"[from..from + 2];
            let to = from + 1;
            format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{to}/8\r\n\r\n{part}"
            )
        });
        std::fs::create_dir(site.dir()).unwrap();
        std::fs::write(site.dir().join("file"), "ab").unwrap();
        let url = format!("http://{}/file", site.origin);
        let dir = format!("-P{}", site.origin);
        assert_eq!(wget(&["-qc", tries, &dir, &url]), code);
        assert_eq!(site.read("file"), whole);
    }
}

#[test]
fn parts_of_two_versions_make_no_file() {
    let part = |from: usize, fields: &str| {
        let body = &"abcdefgh"[from..from + 4];
        let to = from + 3;
        format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{to}/8\r\n\
             Content-Length: 4\r\n{fields}\r\n{body}"
        )
    };
    let own = |fields: &str| fields.contains("Range: bytes=4-");
    let whole = "HTTP/1.1 200 OK\r\nETag: \"1\"\r\nContent-Length: 8\r\n\r\nabcd";
    for (second, code) in [("ETag: \"1\"\r\n", 0), ("ETag: \"2\"\r\n", 4), ("", 0)] {
        // The connection breaks after the first part of the whole file.
        let site = Site::new(move |_, fields| match own(fields) {
            true => part(4, second),
            false => whole.into(),
        });
        let url = format!("http://{}/file", site.origin);
        let dir = format!("-P{}", site.origin);
        assert_eq!(wget(&["-qt3", "--waitretry=0", &dir, &url]), code);
        assert_eq!(site.read("file").len(), if code == 0 { 8 } else { 4 });
        // The server sends nothing but parts.
        let site = Site::new(move |_, fields| match own(fields) {
            true => part(4, second),
            false => part(1, "ETag: \"1\"\r\n")
                .replace("1-4/8", "1-3/8")
                .replace(": 4", ": 3"),
        });
        std::fs::create_dir(site.dir()).unwrap();
        std::fs::write(site.dir().join("file"), "a").unwrap();
        let url = format!("http://{}/file", site.origin);
        let dir = format!("-P{}", site.origin);
        assert_eq!(wget(&["-qct3", &dir, &url]), code);
        assert_eq!(site.read("file").len(), if code == 0 { 8 } else { 4 });
        // The whole file has no ETag, and its parts have one.
        let site = Site::new(move |_, fields| {
            if fields.contains("Range: bytes=6-") {
                return part(4, second)
                    .replace("4-7/8", "6-7/8")
                    .replace(": 4", ": 2");
            }
            let first = part(4, "ETag: \"1\"\r\n");
            match own(fields) {
                true => first.replace("4-7/8", "4-5/8").replace(": 4", ": 2"),
                false => whole.replace("ETag: \"1\"\r\n", ""),
            }
        });
        let url = format!("http://{}/file", site.origin);
        let dir = format!("-P{}", site.origin);
        assert_eq!(wget(&["-qt4", "--waitretry=0", &dir, &url]), code);
        assert_eq!(site.read("file").len(), if code == 0 { 8 } else { 6 });
    }
    // A reply that breaks off before its first byte says nothing about the part.
    let count = std::sync::atomic::AtomicU8::new(0);
    let site =
        Site::new(
            move |_, _| match count.fetch_add(1, std::sync::atomic::Ordering::Relaxed) {
                0 => whole.replace("ETag: \"1\"\r\n", ""),
                1 => part(4, "ETag: \"1\"\r\n").replace("efgh", ""),
                _ => part(4, "ETag: \"2\"\r\n"),
            },
        );
    let url = format!("http://{}/file", site.origin);
    let dir = format!("-P{}", site.origin);
    assert_eq!(wget(&["-qt4", "--waitretry=0", &dir, &url]), 0);
    assert_eq!(site.read("file"), "abcdefgh");
    // The part that comes is of a file with another size.
    let site = Site::new(move |_, fields| match own(fields) {
        true => part(4, "").replace("/8", "/9"),
        false => whole.into(),
    });
    let url = format!("http://{}/file", site.origin);
    let dir = format!("-P{}", site.origin);
    assert_eq!(wget(&["-qt3", "--waitretry=0", &dir, &url]), 4);
    assert_eq!(site.read("file"), "abcd");
}

#[test]
fn a_link_that_two_parts_share_is_followed() {
    const PAGE: &str = "<a href=\"/one\">1</a><a href=\"/two\">2</a>";
    // The first reply breaks off, and the next one is a part that ends in a link.
    let site = Site::new(|line, fields| {
        let from = fields.split_once("Range: bytes=").map(|(_, rest)| {
            let digits = rest.split('-').next().unwrap();
            digits.parse::<usize>().unwrap()
        });
        let size = PAGE.len();
        let kind = "Content-Type: text/html\r\nConnection: close";
        match (line, from) {
            ("GET /", None) => {
                let start = &PAGE[..5];
                format!("HTTP/1.1 200 OK\r\n{kind}\r\nContent-Length: {size}\r\n\r\n{start}")
            }
            ("GET /", Some(from)) => {
                let end = size.min(if from < 12 { 12 } else { size });
                let (body, to) = (&PAGE[from..end], end - 1);
                format!(
                    "HTTP/1.1 206 Partial Content\r\n{kind}\r\n\
                     Content-Range: bytes {from}-{to}/{size}\r\n\r\n{body}"
                )
            }
            ("GET /one" | "GET /two", _) => html("found"),
            _ => status("404 Not Found", ""),
        }
    });
    let url = format!("http://{}/", site.origin);
    assert_eq!(wget(&["-qr", "--waitretry=0", &url]), 0);
    assert_eq!(site.read("index.html"), PAGE);
    assert_eq!(site.read("one") + &site.read("two"), "foundfound");
}

/// A pipe keeps the part that it got, so another try has to send it the rest of
/// the same file. The reference does not look for a change.
#[test]
fn another_try_sends_a_pipe_the_rest() {
    const PART: &str = "HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\n";
    let whole = |body: &str| {
        let length = body.len();
        format!("HTTP/1.1 200 OK\r\nETag: \"1\"\r\nContent-Length: {length}\r\n\r\n{body}")
    };
    let endless = |body: &str| format!("HTTP/1.1 200 OK\r\nETag: \"1\"\r\n\r\n{body}");
    let cut = whole("abcdef").replace("def", "");
    let part = |fields: &str| format!("{PART}{fields}\r\n\r\ndef");
    let path = std::env::temp_dir().join(format!("wget-pipe-{}", std::process::id()));
    let made = std::process::Command::new("mkfifo").arg(&path).status();
    assert!(made.unwrap().success());
    for (first, second, range, status, want) in [
        (&cut, part("Content-Range: bytes 3-5/6"), true, 0, "abcdef"),
        (&cut, whole("abcdef"), true, 0, "abcdef"),
        // Nothing arrived, so nothing is lost.
        (&cut.replace("abc", ""), whole("abcdef"), false, 0, "abcdef"),
        (&String::new(), whole("abcdef"), false, 0, "abcdef"),
        // Another file has that name now.
        (&cut, whole("abXdef"), true, 4, "abc"),
        (&cut, whole("ab"), true, 4, "abc"),
        // This reply has no length, so its size shows at the end.
        (&cut, endless("abcdef"), true, 0, "abcdef"),
        (&cut, endless("abcdefg"), true, 4, "abcdefg"),
        (&cut, whole("abcdef").replace("\"1", "\"2"), true, 4, "abc"),
        (
            &cut,
            part("ETag: \"2\"\r\nContent-Range: bytes 3-5/6"),
            true,
            4,
            "abc",
        ),
    ] {
        let replies = Mutex::new(vec![second.clone(), first.clone()]);
        let site = Site::new(move |_, _| replies.lock().unwrap().pop().unwrap());
        let from = path.clone();
        let reader = std::thread::spawn(move || std::fs::read_to_string(from).unwrap());
        let url = format!("http://{}/file", site.origin);
        let args = ["-qt2", "--waitretry=0", "-O", path.to_str().unwrap(), &url];
        assert_eq!(wget(&args), status, "{second}");
        assert_eq!(reader.join().unwrap(), want, "{second}");
        let log = site.log.lock().unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(log[1].1.contains("Range: bytes=3-"), range, "{second}");
    }
    std::fs::remove_file(&path).unwrap();
}

/// A server that stops reading a body on a kept connection, and closes it. What
/// the reference does with the same bodies, with 32 MiB as here.
#[test]
fn a_connection_lost_in_a_write_is_one_of_the_tries() {
    let body = std::env::temp_dir().join(format!("wget-body-{}", std::process::id()));
    std::fs::write(&body, vec![7; 32 << 20]).unwrap();
    let file = format!("--post-file={}", body.display());
    // Whether the second connection takes the body, and the requests that
    // arrive on each connection.
    for (tries, takes, status, want) in [
        ("-t1", true, 4, &[2][..]),
        ("-t2", true, 0, &[2, 1]),
        ("-t2", false, 4, &[2, 1]),
    ] {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let origin = listener.local_addr().unwrap();
        let peer = std::thread::spawn(move || {
            let mut counts = Vec::new();
            for stream in listener.incoming() {
                let mut input = BufReader::new(stream.unwrap());
                if input.fill_buf().unwrap().is_empty() {
                    return counts;
                }
                counts.push(0);
                loop {
                    let mut head = String::new();
                    while input.read_line(&mut head).unwrap() > 2 {}
                    if head.is_empty() {
                        break;
                    }
                    *counts.last_mut().unwrap() += 1;
                    if head.starts_with("POST /lost") && !(takes && counts.len() > 1) {
                        break;
                    }
                    let mut body = input.by_ref().take(32 << 20);
                    io::copy(&mut body, &mut io::sink()).unwrap();
                    let reply = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n";
                    input.get_mut().write_all(reply).unwrap();
                }
            }
            counts
        });
        let [first, lost] = ["first", "lost"].map(|name| format!("http://{origin}/{name}"));
        let args = ["-qO/dev/null", tries, "--waitretry=0", &file, &first, &lost];
        assert_eq!(wget(&args), status, "{tries} {takes}");
        drop(TcpStream::connect(origin).unwrap());
        assert_eq!(peer.join().unwrap(), want, "{tries} {takes}");
    }
    std::fs::remove_file(&body).unwrap();
}

#[test]
fn the_log_has_a_line_for_each_file() {
    let site = Site::pages(&[("/a", "12345")]);
    let dir = format!("-P{}", site.origin);
    let log = site.dir().with_extension("log");
    let (a, gone) = (
        format!("http://{}/a", site.origin),
        format!("http://{}/gone", site.origin),
    );
    let args = ["-nv", "-o", log.to_str().unwrap(), &dir, &a, &gone];
    let (mut opt, urls) = Options::parse(args.iter().map(OsString::from)).unwrap();
    opt.open_log().unwrap();
    let mut job = Job::new(&opt);
    job.run(urls).unwrap();
    assert_eq!(job.status, 8);
    let text = std::fs::read_to_string(&log).unwrap();
    std::fs::remove_file(log).unwrap();
    // Every line but the second starts with the date and the time.
    let lines: Vec<&str> = text.lines().collect();
    let saved = format!(" URL:{a} [5/5] -> \"{}/a\" [1]", site.origin);
    assert_eq!(lines[0][19..], saved);
    assert_eq!(lines[1], format!("{gone}:"));
    assert_eq!(&lines[2][19..], " ERROR 404: Not Found.");
}

#[test]
fn a_converted_mirror_stays_current() {
    const DATE: &str = "Last-Modified: Fri, 02 Jan 2026 03:04:05 GMT\r\n";
    const PAGE: &str = "<base href='/d/'><a href=p>p</a><a href=/d/p/one>1</a>\
                        <a href=\"mailto:a@b\">m</a><a href=/gone:x#f>g</a>";
    let site = Site::new(|line, _| {
        let (kind, body) = match line {
            "GET /" => ("text/html", PAGE),
            "GET /d/p" => ("text/html", "page"),
            "GET /d/p/one" => ("text/plain", "one"),
            _ => return status("404 Not Found", ""),
        };
        let length = body.len();
        format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\n{DATE}Content-Length: {length}\r\n\r\n{body}")
    });
    let url = format!("http://{}/", site.origin);
    // The page moved into the directory that took its name.
    let converted = format!(
        "<base href=''><a href=\"d/p/index.html\">p</a><a href=\"d/p/one\">1</a>\
         <a href=\"mailto:a@b\">m</a><a href=\"http://{}/gone:x#f\">g</a>",
        site.origin
    );
    for _ in 0..2 {
        // The missing page gives the run its status.
        assert_eq!(wget(&["-qmkK", &url]), 8);
        assert_eq!(site.read("index.html"), converted);
        assert_eq!(site.read("index.html.orig"), PAGE);
    }
}

#[test]
fn a_converted_mirror_without_originals_reads_its_pages_again() {
    // The local links of the pages lead to names that the server does not have.
    let site = Site::new(|line, fields| match line {
        _ if fields.contains("If-Modified-Since: ") => status("304 Not Modified", ""),
        "GET /" => html("<a href=/about>a</a><a href=/late>l</a><a href=/d/no>n</a>"),
        "GET /about" => html("<a href=/>home</a>"),
        "GET /late" => html(&(" ".repeat(70_000) + "<link rel=stylesheet href=/look>")),
        "GET /look" => html("a { background: url(/) }").replace("text/html", "text/css"),
        "GET /d/no" => html("no link"),
        _ => status("404 Not Found", ""),
    });
    let url = format!("http://{}/", site.origin);
    assert_eq!(wget(&["-qmk", &url]), 0);
    let first = site.lines();
    assert_eq!(wget(&["-qmk", &url]), 0);
    // Only the file without a link is asked for if it is newer.
    assert_eq!(site.lines(), [&first[..], &first].concat());
    assert_eq!(site.read("about"), "<a href=\"index.html\">home</a>");
    assert!(site.read("late").ends_with("href=\"look\">"));
    assert_eq!(site.read("look"), "a { background: url(index.html) }");
}

#[test]
fn links_of_a_kept_page_are_followed() {
    let site = Site::pages(&[("/", ""), ("/one", "1")]);
    std::fs::create_dir(site.dir()).unwrap();
    std::fs::write(site.dir().join("index.html"), "<a href=one>").unwrap();
    assert_eq!(
        wget(&["-qr", "-nc", &format!("http://{}/", site.origin)]),
        0
    );
    assert_eq!(site.lines(), ["GET /robots.txt", "GET /one"]);
    assert_eq!(site.read("index.html"), "<a href=one>");
}

#[test]
fn links_of_a_kept_page_are_followed_without_directories() {
    let site = Site::pages(&[("/", ""), ("/one", "1")]);
    std::fs::create_dir(site.dir()).unwrap();
    std::fs::write(site.dir().join("index.html"), "<a href=one>").unwrap();
    let dir = format!("-P{}", site.origin);
    let url = format!("http://{}/", site.origin);
    assert_eq!(wget(&["-qr", "-nd", "-nc", &dir, &url]), 0);
    assert_eq!(site.lines(), ["GET /robots.txt", "GET /one"]);
    assert_eq!(site.read("one"), "1");
    assert_eq!(site.read("index.html"), "<a href=one>");
    // A page of this run with the same name is no copy of /a/, so its links
    // do not start from there.
    let site = Site::pages(&[("/", "<a href=a/><a href=b>"), ("/a/", ""), ("/b", "b")]);
    let dir = format!("-P{}", site.origin);
    let url = format!("http://{}/", site.origin);
    assert_eq!(wget(&["-qr", "-nd", "-nc", &dir, &url]), 0);
    assert_eq!(site.lines(), ["GET /", "GET /robots.txt", "GET /b"]);
}

#[test]
fn a_kept_page_needs_no_suffix() {
    let page = "<a href=/one>1</a>";
    const LINKS: [&str; 2] = ["GET /robots.txt", "GET /one"];
    for (option, name, asks, follows) in [
        ("-nc", "index.html?lang=en", None, true),
        // The name does not say what these hold. The original asks no one about
        // a file that -nc keeps, and does not follow its links.
        ("-nc", "about", None, false),
        ("-nc", "show?file=a.css", None, false),
        // With -N the server has a say, so it also tells the type.
        ("-N", "index.html?lang=en", None, true),
        ("-N", "about", Some("HEAD /about"), true),
        ("-N", "show?file=a.css", Some("HEAD /show?file=a.css"), true),
        ("-N", "notes", Some("HEAD /notes"), false),
    ] {
        let site = Site::new(move |line, fields| match line {
            "HEAD /notes" => status("200 OK", "Content-Type: text/plain\r\n"),
            "GET /one" => html("1"),
            _ if line.starts_with("HEAD ") => status("200 OK", "Content-Type: text/html\r\n"),
            _ if fields.contains("If-Modified-Since: ") => status("304 Not Modified", ""),
            _ => status("404 Not Found", ""),
        });
        std::fs::create_dir(site.dir()).unwrap();
        std::fs::write(site.dir().join(name), page).unwrap();
        let dir = format!("-P{}", site.origin);
        let url = format!("http://{}/{name}", site.origin);
        assert_eq!(wget(&["-qr", "-nd", option, &dir, &url]), 0, "{name}");
        let first = (option == "-N").then(|| format!("GET /{name}"));
        let mut requests: Vec<_> = first.iter().map(|line| &line[..]).chain(asks).collect();
        requests.extend(LINKS.iter().filter(|_| follows));
        assert_eq!(site.lines(), requests, "{option} {name}");
        assert_eq!(site.dir().join("one").exists(), follows, "{name}");
        assert_eq!(site.read(name), page);
    }
}

#[test]
fn links_of_a_kept_page_start_from_where_its_url_leads() {
    const PAGE: &str = "<a href=one>1</a>";
    for (flat, head) in [(true, true), (true, false), (false, true)] {
        let site = Site::new(move |line, fields| match line {
            "GET /docs" | "HEAD /docs" => status("301 Moved Permanently", "Location: /docs/\r\n"),
            "HEAD /docs/" if head => status("200 OK", "Content-Type: text/html\r\n"),
            "HEAD /docs/" => status("405 Method Not Allowed", ""),
            "GET /docs/" if fields.contains("If-Modified-Since: ") => {
                status("304 Not Modified", "")
            }
            "GET /docs/" => html(PAGE),
            "GET /docs/one" => html("1"),
            _ => status("404 Not Found", ""),
        });
        let dir = format!("-P{}", site.origin);
        let url = format!("http://{}/docs", site.origin);
        let (args, page, one) = if flat {
            (&["-qr", "-nd", "-N", &dir][..], "docs", "one")
        } else {
            (&["-qr", "-nc"][..], "docs/index.html", "docs/one")
        };
        let args = [args, &[&url]].concat();
        assert_eq!(wget(&args), 0);
        std::fs::remove_file(site.dir().join(one)).unwrap();
        let first = site.lines().len();
        assert_eq!(wget(&args), 0, "{flat} {head}");
        // With -N the way to the page is known before its type is not.
        let mut lines = match flat {
            true => vec!["GET /docs", "GET /docs/", "HEAD /docs/"],
            false => vec!["HEAD /docs", "HEAD /docs/"],
        };
        if !head {
            lines.push("GET /docs/");
        }
        lines.extend(["GET /robots.txt", "GET /docs/one"]);
        assert_eq!(site.lines()[first..], lines);
        assert_eq!(site.read(one), "1");
        assert_eq!(site.read(page), PAGE);
    }
}

#[test]
fn a_kept_page_that_the_server_lost_is_a_server_error() {
    const PAGE: &str = "<a href=/one>1</a>";
    for name in ["docs", "docs/index.html"] {
        let site = Site::new(|line, _| match line {
            "HEAD /docs" | "GET /docs" => status("302 Found", "Location: /gone\r\n"),
            _ => status("404 Not Found", ""),
        });
        let page = site.dir().join(name);
        std::fs::create_dir_all(page.parent().unwrap()).unwrap();
        std::fs::write(page, PAGE).unwrap();
        let log = site.dir().join("log");
        let log = format!("-o{}", log.display());
        let dir = format!("-P{}", site.origin);
        let flat = if name == "docs" { "-nd" } else { "-nH" };
        let url = format!("http://{}/docs", site.origin);
        let args = ["-nv", &log, "-r", "-nc", flat, &dir, &url];
        let (mut opt, urls) = Options::parse(args.iter().map(OsString::from)).unwrap();
        opt.open_log().unwrap();
        let mut job = Job::new(&opt);
        job.run(urls).unwrap();
        assert_eq!(site.read(name), PAGE);
        if name == "docs" {
            // The original does not ask about a file of this name, and so does
            // not hear that the page is gone.
            assert_eq!((job.status, site.lines()), (0, vec![]));
            continue;
        }
        assert_eq!(job.status, 8, "{name}");
        let lines = ["HEAD /docs", "HEAD /gone", "GET /docs", "GET /gone"];
        assert_eq!(site.lines(), lines, "{name}");
        // The report names the URL that failed, as for a download.
        let log = site.read("log");
        assert!(log.contains(&format!("http://{}/gone:\n", site.origin)));
        assert!(log.contains("ERROR 404: Not Found."), "{log}");
    }
}

#[test]
fn the_type_lookup_keeps_the_redirect_limit() {
    // Each path leads to one that is longer.
    let site = Site::new(|line, _| {
        let path = line.split(' ').nth(1).unwrap();
        status("302 Found", &format!("Location: {path}x\r\n"))
    });
    std::fs::create_dir_all(site.dir().join("a")).unwrap();
    std::fs::write(site.dir().join("a/index.html"), "<a href=one>").unwrap();
    let dir = format!("-P{}", site.origin);
    let url = format!("http://{}/a", site.origin);
    let args = ["-qr", "-nH", "-nc", "--max-redirect=1", &dir, &url];
    assert_eq!(wget(&args), 8);
    assert_eq!(site.lines(), ["HEAD /a", "HEAD /ax", "GET /a", "GET /ax"]);
}

#[test]
fn a_reply_types_the_page_that_its_name_keeps() {
    let site = Site::new(|line, _| match line {
        "GET /get" => {
            let fields =
                "Content-Type: text/html\r\nContent-Disposition: attachment; filename=page";
            status("200 OK", &format!("{fields}\r\n"))
        }
        "GET /one" => html("1"),
        _ => status("404 Not Found", ""),
    });
    std::fs::create_dir(site.dir()).unwrap();
    std::fs::write(site.dir().join("page"), "<a href=/one>").unwrap();
    let dir = format!("-P{}", site.origin);
    let url = format!("http://{}/get", site.origin);
    let args = ["-qr", "-nd", "-nc", "--content-disposition", &dir, &url];
    assert_eq!(wget(&args), 0);
    assert_eq!(site.lines(), ["GET /get", "GET /robots.txt", "GET /one"]);
}

#[test]
fn another_try_replaces_no_kept_file() {
    // The first try fails, and the reply to the next one names the kept file.
    const PAGE: &str = "<a href=/one>1</a>";
    for (option, lines) in [
        ("-nH", &["GET /get", "GET /get"][..]),
        ("-nd", &["GET /get", "GET /get"]),
        // With -c a HEAD request finds the name.
        ("-c", &["HEAD /get", "HEAD /get"]),
    ] {
        let failed = std::cell::Cell::new(false);
        let site = Site::new(move |line, _| {
            let given = "Content-Disposition: attachment; filename=docs\r\n";
            match line {
                "GET /get" | "HEAD /get" if !failed.replace(true) => {
                    status("503 Service Unavailable", "")
                }
                "HEAD /get" => status("200 OK", given),
                "GET /get" => format!("HTTP/1.1 200 OK\r\n{given}Content-Length: 7\r\n\r\nchanged"),
                _ => status("404 Not Found", ""),
            }
        });
        std::fs::create_dir(site.dir()).unwrap();
        std::fs::write(site.dir().join("docs"), PAGE).unwrap();
        let dir = format!("-P{}", site.origin);
        let url = format!("http://{}/get", site.origin);
        let retry = ["-t2", "--waitretry=0", "--retry-on-http-error=503"];
        let args = [
            &["-qr", "-nc", "-nH", option, "--content-disposition"][..],
            &retry,
            &[&dir, &url],
        ]
        .concat();
        let code = wget(&args);
        assert_eq!(site.read("docs"), PAGE, "{option}");
        assert_eq!(code, 0, "{option}");
        assert_eq!(site.lines(), lines, "{option}");
    }
}

#[test]
fn a_redirect_replaces_no_kept_file() {
    // Without its first directory, /docs/ has the name of the site's index.
    let site = Site::new(|line, _| match line {
        "GET /docs" => status("301 Moved Permanently", "Location: /docs/\r\n"),
        "GET /docs/" => html("changed"),
        _ => status("404 Not Found", ""),
    });
    std::fs::create_dir(site.dir()).unwrap();
    std::fs::write(site.dir().join("index.html"), "mine").unwrap();
    let dir = format!("-P{}", site.origin);
    let url = format!("http://{}/docs", site.origin);
    let args = ["-qr", "-nc", "-nH", "--cut-dirs=1", &dir, &url];
    assert_eq!(wget(&args), 0);
    assert_eq!(site.read("index.html"), "mine");
}

#[test]
fn another_try_finishes_its_own_file() {
    // The first reply ends early, so the file is not one that -nc keeps.
    let gets = std::cell::Cell::new(0);
    let site = Site::new(move |line, _| match line {
        "GET /docs" => status("301 Moved Permanently", "Location: /docs/\r\n"),
        "GET /docs/" => {
            gets.set(gets.get() + 1);
            let page = html("complete");
            let end = if gets.get() == 1 { 4 } else { 0 };
            page[..page.len() - end].to_owned()
        }
        _ => status("404 Not Found", ""),
    });
    let url = format!("http://{}/docs", site.origin);
    let args = ["-qr", "-nc", "-t2", "--waitretry=0", &url];
    assert_eq!(wget(&args), 0);
    assert_eq!(site.read("docs"), "complete");
}

#[test]
fn a_file_kept_from_ftp_has_no_links() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let origin = listener.local_addr().unwrap().to_string();
    let server = std::thread::spawn(move || {
        let data = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = data.local_addr().unwrap().port();
        let port = format!("227 (127,0,0,1,{},{})", port >> 8, port & 255);
        let mut stream = listener.accept().unwrap().0;
        let mut input = BufReader::new(stream.try_clone().unwrap());
        let mut seen = String::new();
        stream.write_all(b"220 ready\r\n").unwrap();
        loop {
            let start = seen.len();
            if input.read_line(&mut seen).unwrap() == 0 {
                return seen;
            }
            let reply = match &seen[start..start + 4] {
                "USER" => "331 word",
                "PASS" => "230 in",
                "SYST" => "215 UNIX",
                "PWD\r" => "257 \"/\"",
                "PASV" => &port,
                "LIST" => {
                    let row = "-rw-r--r-- 1 0 0 12 Jan 01 2025";
                    let rows = format!("{row} about\r\n{row} page.html\r\n");
                    data.accept().unwrap().0.write_all(rows.as_bytes()).unwrap();
                    "150 list\r\n226 done"
                }
                _ => "200 ok",
            };
            stream.write_all(format!("{reply}\r\n").as_bytes()).unwrap();
        }
    });
    std::fs::create_dir(&origin).unwrap();
    let dir = format!("-P{origin}");
    for name in ["about", "page.html"] {
        std::fs::write(Path::new(&origin).join(name), "<a href=one>").unwrap();
    }
    let args = [
        "-qr",
        "-nd",
        "-nc",
        "-T2",
        &dir,
        &format!("ftp://{origin}/"),
    ];
    assert_eq!(wget(&args), 0);
    std::fs::remove_dir_all(origin).unwrap();
    assert!(!server.join().unwrap().contains("one"));
}

#[test]
fn a_redirect_to_ftp_keeps_the_first_name() {
    // CVE-2016-4971: the server must not choose the name of a startup file.
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let files = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let data = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = data.local_addr().unwrap().port();
        let port = format!("227 (127,0,0,1,{},{})", port >> 8, port & 255);
        let mut stream = listener.accept().unwrap().0;
        let mut input = BufReader::new(stream.try_clone().unwrap());
        stream.write_all(b"220 ready\r\n").unwrap();
        loop {
            let mut line = String::new();
            if input.read_line(&mut line).unwrap() == 0 {
                return;
            }
            let reply = match line.trim_end() {
                "PWD" => "257 \"/\"",
                "PASV" => &port,
                "SIZE .profile" => "213 5",
                "RETR .profile" => {
                    data.accept().unwrap().0.write_all(b"body\n").unwrap();
                    "150 file\r\n226 done"
                }
                line if line.starts_with("USER") => "331 word",
                line if line.starts_with("PASS") => "230 in",
                _ => "200 ok",
            };
            stream.write_all(format!("{reply}\r\n").as_bytes()).unwrap();
        }
    });
    let site = Site::new(move |_, _| {
        let field = format!("Location: ftp://{files}/.profile\r\n");
        status("302 Found", &field)
    });
    let dir = format!("-P{}", site.origin);
    let url = format!("http://{}/note", site.origin);
    assert_eq!(wget(&["-qt1", "-T4", "-A*.txt", &dir, &url]), 0);
    assert_eq!(site.read("note"), "body\n");
    assert!(!site.dir().join(".profile").exists());
    server.join().unwrap();
}

#[test]
fn a_failed_check_has_its_second_request_only_as_another_try() {
    // A server that fails for HEAD may answer GET, which is try 2.
    for (tries, code, requests) in [
        ("-t1", 4, &["HEAD /x"][..]),
        ("-t2", 8, &["HEAD /x", "GET /x"]),
    ] {
        let site = Site::new(|_, _| status("500 Internal Server Error", ""));
        let url = format!("http://{}/x", site.origin);
        assert_eq!(wget(&["-q", "--spider", tries, &url]), code);
        assert_eq!(site.lines(), requests);
    }
}

#[test]
fn a_reply_to_the_head_method_has_no_body() {
    let site = Site::new(|line, _| match line {
        "HEAD /old" => status("302 Found", "Location: /new\r\n"),
        "HEAD /new" => {
            let fields = "Content-Encoding: gzip\r\nContent-Length: 5";
            format!("HTTP/1.1 200 OK\r\n{fields}\r\n\r\n")
        }
        _ => status("404 Not Found", ""),
    });
    let dir = format!("-P{}", site.origin);
    let url = format!("http://{}/old", site.origin);
    for option in ["--compression=none", "--compression=gzip"] {
        assert_eq!(wget(&["-q", "--method=head", option, &dir, &url]), 0);
        assert!(!site.dir().join("old").exists());
    }
}

#[test]
fn page_requisites_are_not_examples_in_text() {
    let site = Site::pages(&[
        (
            "/",
            "<code>src=\"demo.png\"</code><script>s = 'src=\"no.js\"'</script>\
             <img title='src=no.gif' alt=\"src='no\" name='src=' src=a.png><p style='background:url(b.png)'>",
        ),
        ("/a.png", "a"),
        ("/b.png", "b"),
    ]);
    assert_eq!(wget(&["-qp", &format!("http://{}/", site.origin)]), 0);
    let lines = ["GET /", "GET /robots.txt", "GET /a.png", "GET /b.png"];
    assert_eq!(site.lines(), lines);
}

#[test]
fn a_converted_page_has_the_time_of_its_original() {
    const TIME: &str = "Last-Modified: Wed, 01 Jan 2025 10:20:30 GMT\r\n";
    let site =
        Site::new(|_, _| html("<a href=x>").replacen("\r\n\r\n", &format!("\r\n{TIME}\r\n"), 1));
    let url = format!("http://{}/p", site.origin);
    let dir = format!("-P{}", site.origin);
    for _ in 0..2 {
        assert_eq!(wget(&["-qNEkK", &dir, &url]), 0);
        assert!(site.dir().join("p.orig").exists());
    }
    let since = TIME.replace("Last-Modified", "If-Modified-Since");
    assert_eq!(site.fields().matches(&since).count(), 1);
}

#[test]
fn an_original_replaces_no_other_file() {
    let site = Site::new(|line, _| match line {
        "GET /" => html("<a href=/page>p</a><a href=/page.orig>o</a>"),
        "GET /page" => html("<a href=/gone>"),
        "GET /page.orig" => html("theirs").replace("html", "plain"),
        _ => status("404 Not Found", ""),
    });
    let url = format!("http://{}", site.origin);
    let dir = format!("-P{}", site.origin);
    // The second run replaces the original that the first one kept.
    for _ in 0..2 {
        assert_eq!(wget(&["-qrEkK", &url]), 8);
        assert_eq!(site.read("page.orig"), "theirs");
        assert_eq!(site.read("page.html.orig"), "<a href=/gone>");
        assert_eq!(std::fs::read_dir(site.dir()).unwrap().count(), 5);
    }
    // Neither does that of a page that is new here.
    std::fs::remove_dir_all(site.dir()).unwrap();
    std::fs::create_dir(site.dir()).unwrap();
    std::fs::write(site.dir().join("page.orig"), "mine").unwrap();
    let page = format!("{url}/page");
    assert_eq!(wget(&["-qEkK", "-nc", &dir, &page]), 0);
    assert_eq!(wget(&["-qkK", &dir, &page]), 0);
    assert_eq!(site.read("page.orig"), "mine");
    assert_eq!(site.read("page.orig.1"), "<a href=/gone>");
    assert_eq!(site.read("page.html.orig"), "<a href=/gone>");
}

#[test]
fn a_changed_page_replaces_no_original_and_never_looks_current() {
    const FIRST: &str = "Fri, 02 Jan 2026 03:04:05 GMT";
    const LATER: &str = "Sat, 03 Jan 2026 03:04:05 GMT";
    for (args, name, short) in [
        ("-qNEkK", "page", true),
        ("-qrNEkK", "page", true),
        // A run without -N asks for the page in any case.
        ("-qrEkK", "page", true),
        ("-qNkK", "page.html", false),
    ] {
        let changed = Arc::new(Mutex::new(false));
        let new = changed.clone();
        let site = Site::new(move |line, fields| {
            let (body, time) = match (line.starts_with("GET /page"), *new.lock().unwrap()) {
                (true, false) => ("<a href=/1>", FIRST),
                (true, true) => ("<a href=/2>", LATER),
                _ => return status("404 Not Found", ""),
            };
            // Only a client with the first page's time gets the second page.
            let since = fields.split_once("If-Modified-Since: ");
            if since.is_some_and(|(_, since)| time == FIRST || !since.starts_with(FIRST)) {
                return status("304 Not Modified", "");
            }
            html(body).replacen("\r\n\r\n", &format!("\r\nLast-Modified: {time}\r\n\r\n"), 1)
        });
        let dir = format!("-P{}", site.origin);
        let url = format!("http://{}/{name}", site.origin);
        let run = || assert!([0, 8].contains(&wget(&[args, "-nH", "-l1", &dir, &url])));
        let count = || std::fs::read_dir(site.dir()).unwrap().count();
        run();
        // This file is newer than both pages.
        let (first, mine, last) = match short {
            true => ("page.orig", "page.html.orig", "page.html.orig.1"),
            false => ("page.html.orig", "page.html.orig.1", "page.html.orig.2"),
        };
        std::fs::write(site.dir().join(mine), "mine").unwrap();
        *changed.lock().unwrap() = true;
        // A page that comes again gets no second original.
        for _ in 0..2 {
            run();
            assert!(site.read("page.html").contains("/2"), "{args}");
            assert_eq!(site.read(first), "<a href=/1>", "{args}");
            assert_eq!(site.read(mine), "mine", "{args}");
            assert_eq!(site.read(last), "<a href=/2>", "{args}");
            assert_eq!(count(), 4, "{args}");
        }
        // Neither does a file that is newer than the page tell its time.
        std::fs::remove_dir_all(site.dir()).unwrap();
        std::fs::create_dir(site.dir()).unwrap();
        std::fs::write(site.dir().join("page.html"), "first").unwrap();
        let page = File::options()
            .write(true)
            .open(site.dir().join("page.html"));
        let time = http_date(FIRST.as_bytes()).unwrap();
        page.unwrap().set_modified(time).unwrap();
        std::fs::write(site.dir().join(first), "mine").unwrap();
        run();
        assert!(site.read("page.html").contains("/2"), "{args}");
        assert_eq!(site.read(first), "mine", "{args}");
    }
}

/// Site where each request for the page gets the next of these.
fn versions(pages: &'static [&'static str]) -> Site {
    let turn = std::cell::Cell::new(0);
    Site::new(move |line, _| {
        if line != "GET /page.html" {
            return status("404 Not Found", "");
        }
        let at = turn.get();
        turn.set(at + 1);
        let time = format!("\r\nLast-Modified: Fri, 02 Jan 2026 03:04:{at:02} GMT\r\n\r\n");
        html(pages[at.min(pages.len() - 1)]).replacen("\r\n\r\n", &time, 1)
    })
}
#[test]
fn a_walk_asks_for_nothing_twice() {
    for (links, last) in [
        ("<a href=/p>1</a><a href=/p/>2</a>", "GET /p"),
        ("<a href=/p/>1</a><a href=/p>2</a>", "GET /p/"),
    ] {
        let site = Site::new(move |line, _| match line {
            "GET /" => html(&format!("{links}<a href=/robots.txt>r</a>")),
            "GET /robots.txt" => html("Disallow:").replace("html", "plain"),
            "GET /p" => status("301 Moved", "Location: /p/\r\n"),
            "GET /p/" => html("page"),
            _ => status("404 Not Found", ""),
        });
        let url = format!("http://{}/", site.origin);
        assert_eq!(wget(&["-qrk", &url]), 0);
        let mut lines = site.lines();
        assert_eq!(lines[..3], ["GET /", "GET /robots.txt", last]);
        lines.sort();
        assert_eq!(lines, ["GET /", "GET /p", "GET /p/", "GET /robots.txt"]);
        // Both links lead to the page, which is there once.
        let page = site.read("index.html");
        let names = std::fs::read_dir(site.dir()).unwrap().count();
        assert_eq!((page.matches("\"p").count(), names), (2, 3), "{page}");
        assert!(!site.dir().join("p/index.html").exists() || !page.contains("\"p\""));
    }
}
#[test]
fn the_page_that_robots_txt_leads_to_is_no_file_of_rules() {
    for moved in [true, false] {
        let site = Site::new(move |line, _| match line {
            "GET /" => html("<a href=/home>h</a><a href=/robots.txt>r</a>"),
            "GET /robots.txt" if moved => status("302 Found", "Location: /home\r\n"),
            "GET /robots.txt" | "GET /home" => html("<a href=/more>m</a>"),
            "GET /more" => html("more"),
            _ => status("404 Not Found", ""),
        });
        assert_eq!(wget(&["-qrk", &format!("http://{}/", site.origin)]), 0);
        assert_eq!(site.read("home"), "<a href=\"more\">m</a>");
        assert_eq!(site.read("robots.txt"), "<a href=\"more\">m</a>");
        assert_eq!(site.read("more"), "more");
        // Without a redirect the rules are the page that the link wants.
        let asked = site
            .lines()
            .iter()
            .filter(|line| line.ends_with("txt"))
            .count();
        assert_eq!(asked, if moved { 2 } else { 1 });
    }
}
#[test]
fn a_later_walk_reads_a_page_that_an_earlier_one_only_saved() {
    let site = Site::new(|line, fields| match line {
        "GET /" => html("<a href=/p/>p</a>"),
        "GET /p" => status("301 Moved", "Location: /p/\r\n"),
        "GET /p/" if fields.contains("If-Modified-Since") => status("304 Not Modified", ""),
        "GET /p/" => html("<a href=a>a</a>").replacen(
            "\r\n\r\n",
            "\r\nLast-Modified: Fri, 02 Jan 2026 03:04:05 GMT\r\n\r\n",
            1,
        ),
        "GET /p/a" => html("a"),
        _ => status("404 Not Found", ""),
    });
    let url = format!("http://{}/", site.origin);
    // In the second run the server has nothing newer.
    for _ in 0..2 {
        let from = site.lines().len();
        assert_eq!(wget(&["-qrN", "-l1", &url, &format!("{url}p")]), 0);
        assert!(site.lines()[from..].contains(&"GET /p/a".into()));
        let mut names = std::fs::read_dir(site.dir().join("p")).unwrap();
        assert!(names.all(|name| name.unwrap().file_name() != "index.html.1"));
    }
}
#[test]
fn an_original_that_is_gone_hides_no_other() {
    let site = versions(&["<a href=/1>", "<a href=/2>", "<a href=/3>"]);
    let dir = format!("-P{}", site.origin);
    let url = format!("http://{}/page.html", site.origin);
    let run = || assert_eq!(wget(&["-qNkK", "-nH", &dir, &url]), 0);
    run();
    run();
    std::fs::remove_file(site.dir().join("page.html.orig")).unwrap();
    run();
    // The time of the second page went out, and not that of its converted one.
    let since = "If-Modified-Since: Fri, 02 Jan 2026 03:04:01 GMT";
    assert_eq!(site.fields().matches(since).count(), 1);
    assert_eq!(site.read("page.html.orig.1"), "<a href=/2>");
    assert_eq!(site.read("page.html.orig.2"), "<a href=/3>");
}
#[test]
fn the_last_original_is_that_of_the_page() {
    let site = versions(&["<a href=/1>", "<a href=/2>", "<a href=/1>"]);
    let url = format!("http://{}/page.html", site.origin);
    for _ in 0..4 {
        assert_eq!(wget(&["-qrkK", "-l1", &url]), 8);
    }
    let from = site.lines().len();
    // With -k, -nc does nothing, as in GNU wget.
    assert_eq!(wget(&["-qrkKnc", "-l1", &url]), 8);
    let asked = ["GET /page.html", "GET /robots.txt", "GET /1"];
    assert_eq!(site.lines()[from..], asked);
    assert_eq!(site.read("page.html.orig.2"), "<a href=/1>");
    assert!(!site.dir().join("page.html.orig.3").exists());
}

#[test]
fn a_replaced_file_serves_no_url_that_led_to_it() {
    // Two logins have a page of the name `start`, and the second one comes whole or
    // not. Then the first login asks for the page that its own came from.
    for lost in [0, 1] {
        let site = Site::new(move |line, fields| {
            let login = fields.split_once("Basic ").map(|(_, login)| &login[..4]);
            match (line, login) {
                ("GET /d/links", _) => html("<a href=/alice>1</a>"),
                (_, None) => status("401 No", "WWW-Authenticate: Basic realm=r\r\n"),
                ("GET /start", Some("YTpw")) => status("302 Found", "Location: /alice\r\n"),
                ("GET /start", _) => status("302 Found", "Location: /bob\r\n"),
                ("GET /alice", Some("YTpw")) => html("<a href=/a>"),
                ("GET /bob", Some("Yjpx")) => {
                    let page = html("<a href=/b>");
                    page[..page.len() - lost].to_owned()
                }
                _ => status("404 Not Found", ""),
            }
        });
        let url = |rest: &str| format!("http://{rest}").replace('@', &format!("@{}", site.origin));
        let starts = [&url("a:p@/start")[..], &url("b:q@/start")];
        let run = |more: &str| wget(&[&["-qrkt1", "-np"][..], &starts, &[more]].concat());
        run(&url("a:p@/alice"));
        assert!(site.read("start").contains("/b"));
        assert!(site.read("alice").contains("/a"));
        std::fs::remove_dir_all(site.dir()).unwrap();
        // The page of the first login is in no file now, so a link leads to its URL.
        run(&url("a:p@/d/links"));
        let link = format!("<a href=\"http://{}/alice\">1</a>", site.origin);
        assert_eq!(site.read("d/links"), link);
    }
}

#[test]
fn a_page_that_comes_again_keeps_the_links_to_it() {
    // One name of the page moves, and the other brings it once more.
    let site = Site::new(|line, _| match line {
        "GET /" => html("<a href=/p/>1</a><a href=/p>2</a><a href=/p/index.html>3</a>"),
        "GET /p" => status("301 Moved", "Location: /p/\r\n"),
        "GET /p/" | "GET /p/index.html" => html("p"),
        // The home page of a site that has no rules.
        "GET /robots.txt" => status("302 Found", "Location: /\r\n"),
        _ => status("404 Not Found", ""),
    });
    let url = format!("http://{}/", site.origin);
    assert_eq!(wget(&["-qrk", "--trust-server-names", &url]), 0);
    let links = [1, 2, 3].map(|n| format!("<a href=\"p/index.html\">{n}</a>"));
    assert_eq!(site.read("index.html"), links.concat());
}

#[test]
fn rules_that_are_a_page_have_no_links_of_others() {
    let site = Site::new(|line, _| match line {
        "GET /d/" => html("<a href=one>1</a><a href=/robots.txt>r</a>"),
        "GET /robots.txt" => html("<a href=/two>2</a>"),
        "GET /d/one" | "GET /two" => html("text"),
        _ => status("404 Not Found", ""),
    });
    std::fs::create_dir(site.dir()).unwrap();
    let all = format!("{}/all", site.origin);
    let url = format!("http://{}/d/", site.origin);
    assert_eq!(wget(&["-qr", "-O", &all, &url]), 0);
    let asked = ["GET /d/", "GET /robots.txt", "GET /d/one", "GET /two"];
    assert_eq!(site.lines(), asked);
}

#[test]
fn a_link_leads_to_no_other_page_of_the_same_name() {
    let site = Site::new(|line, _| match line {
        "GET /" => html("<a href=/x/a.html>1</a><a href=/y/a.html>2</a><a href=/d/>3</a>"),
        "GET /x/a.html" => html("x"),
        "GET /y/a.html" => html("y"),
        "GET /d/" => html("<a href=/d/index.html>4</a>"),
        "GET /d/index.html" => html("d"),
        _ => status("404 Not Found", ""),
    });
    let dir = format!("-P{}", site.origin);
    let url = format!("http://{}/", site.origin);
    assert_eq!(wget(&["-qrk", "-e", "robots=off", &dir, &url]), 0);
    // The page of a directory has two URLs.
    let page = std::fs::read_to_string(site.dir().join(&site.origin).join("index.html"));
    assert!(page.unwrap().contains("<a href=\"d/index.html\">3</a>"));
    // So has one that a redirect leads to, until another page takes its file.
    let moved = Site::new(|line, _| match line {
        "GET /" => html("<a href=/a/p/>1</a><a href=/a/p>2</a><a href=/b/p/>3</a>"),
        "GET /a/p" => status("301 Moved", "Location: /a/p/\r\n"),
        "GET /a/p/" => html("a"),
        "GET /b/p/" => html("b"),
        _ => status("404 Not Found", ""),
    });
    let own = format!("http://{}/", moved.origin);
    let args = ["-qrk", "--cut-dirs=1", "-e", "robots=off", &own];
    assert_eq!(wget(&args), 0);
    let links = format!(
        "<a href=\"{own}a/p/\">1</a><a href=\"{own}a/p\">2</a><a href=\"p/index.html\">3</a>"
    );
    assert_eq!(moved.read("index.html"), links);
    let page = format!("{url}x/a.html");
    let cut = [
        "-qrk",
        "-nH",
        "--cut-dirs=1",
        "-e",
        "robots=off",
        "-R",
        "index.html",
    ];
    assert_eq!(wget(&[&cut[..], &[&dir, &url]].concat()), 0);
    assert_eq!(site.read("a.html"), "y");
    assert_eq!(wget(&[&cut[..5], &["-X/d", &dir, &url]].concat()), 0);
    let links =
        format!("<a href=\"{page}\">1</a><a href=\"a.html\">2</a><a href=\"{url}d/\">3</a>");
    assert_eq!(site.read("index.html"), links);
}

#[test]
fn directories_take_the_place_of_numbers() {
    let count = std::sync::atomic::AtomicU8::new(0);
    let site = Site::new(move |line, _| match line {
        "GET /" => html("<a href=/f>f</a>"),
        "GET /f" => {
            let before = count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            html(&before.to_string())
        }
        _ => status("404 Not Found", ""),
    });
    let dir = format!("-P{}", site.origin);
    let url = format!("http://{}/", site.origin);
    let file = format!("{url}f");
    assert_eq!(wget(&["-qx", &dir, &file, &file]), 0);
    let tree = site.dir().join(&site.origin);
    assert_eq!(std::fs::read_to_string(tree.join("f")).unwrap(), "1");
    assert!(!tree.join("f.1").exists());
    // A link comes from its page, and only the first request from elsewhere.
    let walk = [
        "-qr",
        "-e",
        "robots=off",
        "--referer=http://from/",
        &dir,
        &url,
    ];
    assert_eq!(wget(&walk), 0);
    let log = site.log.lock().unwrap();
    let sent = |at: usize| log[at].1.lines().find(|line| line.starts_with("Referer"));
    assert_eq!(sent(2), Some("Referer: http://from/"));
    assert_eq!(sent(3), Some(format!("Referer: {url}").as_str()));
}

#[test]
fn another_login_gets_its_own_file() {
    let site = Site::new(|_, fields| match fields.split_once("Basic ") {
        Some((_, login)) => html(&login[..4]),
        None => status("401 No", "WWW-Authenticate: Basic realm=r\r\n"),
    });
    let url = |user: &str| format!("http://{user}@{}/p", site.origin);
    // The last one has its file already.
    let args = ["-qr", &url("a:p"), &url("b:q"), &url("b:q")];
    assert_eq!(wget(&args), 0);
    assert_eq!(site.read("p"), "Yjpx");
    let pages = site.lines().iter().filter(|line| *line == "GET /p").count();
    assert_eq!(pages, 4);
}

#[test]
fn a_converted_link_stays_in_its_attribute_and_style() {
    let site = Site::new(|line, _| match line {
        "GET /p.html" => html(
            "<div style=\"background:url(b%281%29);filter:url(#f)\">\
             <div style='background:url(/x&#39;on=a&#40;1&#41;//)'>\
             <img srcset='b%281%29 1x, q%27 2x'><img src=\"q%27\">\
             <style>i{background:url(%3Ca)}</style><link rel=stylesheet href=s.css>",
        ),
        "GET /s.css" => html("i{filter:url(#f)} b{background:url(q%27)} u{mask:url(q%27\\23 a)}")
            .replace("html", "css"),
        "GET /b%281%29" | "GET /q%27" | "GET /%3Ca" => html("").replace("html", "plain"),
        _ => status("404 Not Found", ""),
    });
    let url = format!("http://{}/p.html", site.origin);
    assert_eq!(wget(&["-qpkH", &url]), 8);
    let page = format!(
        "<div style=\"background:url(b%281%29);filter:url(#f)\">\
         <div style='background:url(http://{}/x%27on=a%281%29//)'>\
         <img srcset='b(1) 1x, q&#39; 2x'><img src=\"q'\">\
         <style>i{{background:url(%3Ca)}}</style><link rel=stylesheet href=\"s.css\">",
        site.origin
    );
    assert_eq!(site.read("p.html"), page);
    assert_eq!(
        site.read("s.css"),
        "i{filter:url(#f)} b{background:url(q%27)} u{mask:url(q%27\\23 a)}"
    );
}

/// GNU wget 1.25.0 damages each of these pages.
#[test]
fn conversion_keeps_scripts_and_sheets_whole() {
    for (page, wanted) in [
        // A link that the scans of the tags and of the sheet both find, and one in another.
        (
            "<style><div style=background:url(a.png)></style><a href=z>",
            "<style><div style=background:url(H/a.png)></style><a href=\"H/z\">",
        ),
        (
            "<style>a{x:url('<a href=\"2\">')}</style><a href=z>",
            "<style>a{x:url('H/%3Ca%20href=%222%22%3E')}</style><a href=\"H/z\">",
        ),
        // No quotes come into a string.
        (
            "<script>s=\"<img src=a.png>\"</script><a href=z>",
            "<script>s=\"<img src=H/a.png>\"</script><a href=\"H/z\">",
        ),
        (
            "<style>a{content:\"<a href=2>\"}</style><a href=z>",
            "<style>a{content:\"<a href=H/2>\"}</style><a href=\"H/z\">",
        ),
        (
            "<script>s='<a href=\"/it%27s\"><base href=/b/ id=b>'</script><a href=z>",
            "<script>s='<a href=\"H/it%27s\"><base href=. id=b>'</script><a href=\"H/b/z\">",
        ),
        // A part of the program is no link.
        (
            "<script>s='<a href=\"'+x+'\">'+\"<a href=\\\"y\\\"><a href=\";t=\">\"</script><a href=z>",
            "<script>s='<a href=\"'+x+'\">'+\"<a href=\\\"y\\\"><a href=\";t=\">\"</script><a href=\"H/z\">",
        ),
        // In XHTML a script can have its end in its start.
        (
            "<script src='s.js'/><a href=/q?q=a+b><script async /><a href='/q?q=(a)'>",
            "<script src='H/s.js'/><a href=\"H/q?q=a+b\"><script async /><a href='H/q?q=(a)'>",
        ),
        // The script ends in a value.
        (
            "<script>if(a<b &&(x='</script><p title='><a href=(z)>",
            "<script>if(a<b &&(x='</script><p title='><a href=\"H/(z)\">",
        ),
        // A name is not a value.
        ("<a href>x</a><a href=z>", "<a href>x</a><a href=\"H/z\">"),
    ] {
        let site = Site::new(move |_, _| html(page));
        let dir = format!("-P{}", site.origin);
        let origin = format!("http://{}", site.origin);
        assert_eq!(wget(&["-qk", &dir, &format!("{origin}/p.html")]), 0);
        assert_eq!(site.read("p.html").replace(&origin, "H"), wanted);
    }
}

#[test]
fn a_page_read_for_links_replaces_no_file() {
    let site = Site::pages(&[("/", "<a href=x.pdf>"), ("/x.pdf", "pdf")]);
    std::fs::create_dir(site.dir()).unwrap();
    let page = site.dir().join("index.html");
    std::fs::write(&page, "mine").unwrap();
    std::fs::set_permissions(page, std::os::unix::fs::PermissionsExt::from_mode(0o444)).unwrap();
    let url = format!("http://{}/", site.origin);
    for args in ["-qrApdf", "-qrcApdf", "-qmApdf"] {
        assert_eq!(wget(&[args, &url]), 0);
        assert_eq!(site.read("index.html"), "mine");
        assert_eq!(site.read("x.pdf"), "pdf");
    }
}

#[test]
fn a_partial_file_grows_only_under_its_own_name() {
    let site = Site::new(|line, fields| {
        if line == "GET /old" {
            return status("302 Found", "Location: /new\r\n");
        }
        let given = "Content-Disposition: attachment; filename=new\r\n";
        if fields.contains("Range: bytes=2-") {
            return format!(
                "HTTP/1.1 206 Partial Content\r\n{given}Content-Range: bytes 2-5/6\r\n\
                 Content-Length: 4\r\n\r\n2345"
            );
        }
        format!("HTTP/1.1 200 OK\r\n{given}Content-Length: 6\r\n\r\n012345")
    });
    std::fs::create_dir(site.dir()).unwrap();
    let dir = format!("-P{}", site.origin);
    for (option, path) in [
        ("--content-disposition", "get"),
        ("--trust-server-names", "old"),
    ] {
        std::fs::write(site.dir().join(path), "ab").unwrap();
        let url = format!("http://{}/{path}", site.origin);
        assert_eq!(wget(&["-qc", option, &dir, &url]), 0);
        assert_eq!(site.read(path), "ab");
        assert_eq!(site.read("new"), "012345");
        std::fs::remove_file(site.dir().join("new")).unwrap();
    }
}

#[test]
fn conversion_leaves_scripts_and_text_alone() {
    const PAGE: &str = "<script>i.src = a; new URL(b); s = 'href=\"c\"'</script>use src=c \
                        <img onclick='x.src = y; new URL(z)' title = \"1 < 2 > 0\" alt='\"' src=";
    let site = Site::pages(&[(
        "/p.html",
        "<script>i.src = a; new URL(b); s = 'href=\"c\"'</script>use src=c \
         <img onclick='x.src = y; new URL(z)' title = \"1 < 2 > 0\" alt='\"' src=d>",
    )]);
    let dir = format!("-P{}", site.origin);
    let origin = format!("http://{}", site.origin);
    assert_eq!(wget(&["-qk", &dir, &format!("{origin}/p.html")]), 0);
    assert_eq!(site.read("p.html"), format!("{PAGE}\"{origin}/d\">"));
}

#[test]
fn names_for_accept_and_directories() {
    let root = Url::parse(b"http://www.a.test/").unwrap();
    let queued = |args: &[&str], link: &str| {
        let args = [&["-r"], args, &["u"]].concat();
        let opt = Options::parse(args.iter().map(OsString::from)).unwrap().0;
        let mut walk = spider::Walk::new(root.clone());
        let mut links = links::Links::default();
        write!(links, "<a href='{link}'>").unwrap();
        links.finish();
        walk.follow(&root, links, 0, &opt, &mut |_| false).unwrap();
        walk.queue().len() == 2
    };
    for (args, link, wanted) in [
        (&["-A.png"][..], "/x.png?v=1", true),
        (&["-A.png"], "/x?v=1.png", false),
        (&["-A.png"], "/x.html", true),
        (&["-A.png"], "/x.shtml", true),
        (&["-A.png"], "/shtml", false),
        (&["-A.png", "-l1"], "/x.html", false),
        (&["-R*.p?g"], "/x.png", false),
        (&["-I", "/a/b"], "/a/b/c/x", true),
        (&["-Ia/b"], "/a/bc/x", false),
        (&["-X", "/a/*"], "/a/b/x", false),
        (&["-X", "/a/*"], "/a/b/c/x", true),
        (&["-L"], "/x", false),
        (&["-L"], "x", true),
        (&[], "http://b.test/", false),
        (&["-H"], "http://b.test/", true),
        (&["-H"], "ftp://b.test/", false),
        // --follow-ftp goes to any server of FTP that no other option rules out.
        (&["--follow-ftp"], "ftp://b.test/", true),
        (&["--follow-ftp", "-Da.test"], "ftp://b.test/", false),
        (&["--follow-ftp", "-A.png"], "ftp://b.test/x.jpg", false),
        (&["-HDa.test"], "http://b.a.test/", true),
        (&["-HDa.test"], "http://ba.test/", false),
        (&["-H", "--exclude-domains=b.test"], "http://b.test/", false),
    ] {
        assert_eq!(queued(args, link), wanted, "{args:?} {link}");
    }
}

#[test]
fn robots_rules_of_another_host() {
    let other = Site::new(|line, _| match line {
        "GET /robots.txt" => html("User-agent: *\nDisallow: /private\n"),
        _ => html("ok"),
    });
    let page = format!(
        "<a href=http://{0}/private>p</a><a href=http://{0}/open>o</a>",
        other.origin
    );
    let site = Site::new(move |line, _| match line {
        "GET /" => html(&page),
        _ => status("404 Not Found", ""),
    });
    assert_eq!(wget(&["-qrH", &format!("http://{}/", site.origin)]), 0);
    assert_eq!(other.lines(), ["GET /robots.txt", "GET /open"]);
}

/// The records of an archive without gzip: the header and the block of each.
fn records(text: &str) -> Vec<(&str, &str)> {
    let mut rest = text;
    let mut all = Vec::new();
    while !rest.is_empty() {
        let (head, more) = rest.split_once("\r\n\r\n").unwrap();
        let size = field(head, "Content-Length").parse().unwrap();
        let (block, more) = more.split_at(size);
        all.push((head, block));
        rest = more.strip_prefix("\r\n\r\n").unwrap();
    }
    all
}
fn field<'a>(head: &'a str, name: &str) -> &'a str {
    let mut fields = head.lines().filter_map(|line| line.split_once(": "));
    fields.find(|(own, _)| *own == name).map_or("", |own| own.1)
}

#[test]
fn an_archive_has_each_request_and_reply() {
    let site = Site::pages(&[("/a", "one"), ("/b", "two")]);
    let start = format!("{}/w", site.origin);
    let file = format!("--warc-file={start}");
    let dir = format!("-P{}", site.origin);
    let page = |name: &str| format!("http://ann:secret@{}/{name}", site.origin);
    let plain = ["-q", &dir, &file, "--no-warc-compression", "--warc-cdx"];
    std::fs::create_dir(site.dir()).unwrap();
    assert_eq!(
        wget(&[&plain[..], &[&page("a"), &page("gone")]].concat()),
        8
    );
    let text = site.read("w.warc");
    let all = records(&text);
    let kinds: Vec<&str> = all.iter().map(|own| field(own.0, "WARC-Type")).collect();
    assert_eq!(
        kinds,
        [
            "warcinfo", "request", "response", "request", "response", "metadata", "resource",
            "resource"
        ]
    );
    assert_eq!(all[2].1, html("one"));
    assert_eq!(
        field(all[2].0, "WARC-Concurrent-To"),
        field(all[1].0, "WARC-Record-ID")
    );
    // The base 32 of the SHA-1 of "one".
    assert_eq!(
        field(all[2].0, "WARC-Payload-Digest"),
        "sha1:7YC3ZXG4JEUACJ4BUXY2FJ34XNJZRYIG"
    );
    assert!(!field(all[4].0, "WARC-Target-URI").contains("secret"));

    // Each line of the index leads to its record, and a second archive
    // refers to that record instead of having the body again.
    let index = site.read("w.cdx");
    let line: Vec<&str> = index.lines().nth(1).unwrap().split(' ').collect();
    let at: usize = line[8].parse().unwrap();
    assert!(text[at..].starts_with(&format!("WARC/1.0\r\n{}", &all[2].0[10..])));
    let known = format!("--warc-dedup={start}.cdx");
    let file = format!("--warc-file={start}2");
    let again = ["-q", &dir, &file, "--no-warc-compression", &known];
    assert_eq!(wget(&[&again[..], &[&page("a"), &page("b")]].concat()), 0);
    let text = site.read("w2.warc");
    let all = records(&text);
    assert_eq!(field(all[2].0, "WARC-Type"), "revisit");
    assert_eq!(field(all[2].0, "WARC-Refers-To"), line[10]);
    assert_eq!(all[2].1, html("one").strip_suffix("one").unwrap());
    assert_eq!(all[4].1, html("two"));
}

#[test]
fn a_member_of_an_archive_tells_its_size() {
    let site = Site::pages(&[("/a", "one")]);
    std::fs::create_dir(site.dir()).unwrap();
    let file = format!("--warc-file={}/w", site.origin);
    let url = format!("http://{}/a", site.origin);
    assert_eq!(wget(&["-qO/dev/null", &file, &url]), 0);
    let data = std::fs::read(site.dir().join("w.warc.gz")).unwrap();
    let number = |at: usize| u32::from_le_bytes(data[at..at + 4].try_into().unwrap()) as usize;
    let (mut at, mut count) = (0, 0);
    while at < data.len() {
        let mut text = Vec::new();
        let member = &data[at..at + number(at + 16)];
        let (gzip, mut work) = (bu_flate::Format::Gzip, bu_flate::Work::default());
        bu_flate::decode(&mut &member[..], &mut text, gzip, &mut work).unwrap();
        assert!(text.starts_with(b"WARC/1.0\r\n"));
        assert_eq!(text.len(), number(at + 20));
        (at, count) = (at + member.len(), count + 1);
    }
    assert_eq!(count, 6);
}

#[test]
fn a_program_tells_the_password() {
    let site = guarded("Basic realm=x");
    let url = format!("http://ann@{}/", site.origin);
    // The program writes the question back.
    assert_eq!(wget(&["-qO/dev/null", "--use-askpass=echo", &url]), 0);
    let coded = auth::base64(b"ann:Password for 'http://ann@127.0.0.1': ");
    let coded = String::from_utf8(coded).unwrap();
    assert_eq!(site.logins(), ["-".to_owned(), format!("Basic {coded}")]);
}
