//! What the suite's cases cannot show: requests that must not carry a secret,
//! files that must stay as they are, and output that has a time in it.
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener},
    path::PathBuf,
    process::{Command, Output},
    sync::{Arc, Mutex},
};

/// A server that keeps each request's header, and a directory to run in.
struct Site {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<String>>>,
    dir: PathBuf,
}
impl Site {
    fn new(answer: impl Fn(&str) -> String + Send + 'static) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::<Mutex<Vec<String>>>::default();
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut input = BufReader::new(&stream);
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    assert_ne!(input.read_line(&mut head).unwrap(), 0);
                }
                let reply = answer(&head);
                log.lock().unwrap().push(head);
                // A client that read enough may already be gone.
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        let name = format!("curl-options-{}-{}", std::process::id(), addr.port());
        let dir = std::env::temp_dir().join(name);
        fs::create_dir(&dir).unwrap();
        Self { addr, seen, dir }
    }
    fn curl(&self, args: &[&str]) -> Output {
        self.with(&[], args)
    }
    fn with(&self, env: &[(&str, &str)], args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_curl"))
            .env_clear()
            .envs(env.iter().copied())
            .current_dir(&self.dir)
            .args(["-m", "5"])
            .args(args)
            .output()
            .unwrap()
    }
    fn requests(&self) -> Vec<String> {
        std::mem::take(&mut self.seen.lock().unwrap())
    }
    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }
}
impl Drop for Site {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}
fn reply(status: &str, fields: &str, body: &str) -> String {
    let length = body.len();
    format!("HTTP/1.1 {status}\r\n{fields}Content-Length: {length}\r\n\r\n{body}")
}

#[test]
fn a_redirect_takes_no_secret_to_another_server() {
    let other = Site::new(|_| reply("200 OK", "", "ok"));
    let to = format!("Location: {}\r\n", other.url("/"));
    let site = Site::new(move |_| reply("302 Found", &to, ""));
    let secrets = ["-sL", "--oauth2-bearer", "word", "-b", "a=b"];
    let url = site.url("/");
    let secret = |head: &str| (head.contains("Bearer word"), head.contains("Cookie: a=b"));
    assert!(site
        .curl(&[&secrets[..], &[&url]].concat())
        .status
        .success());
    assert_eq!(secret(&site.requests()[0]), (true, true));
    assert_eq!(secret(&other.requests()[0]), (false, false));
    let trusted = [&secrets[..], &["--location-trusted", &url]].concat();
    assert!(site.curl(&trusted).status.success());
    assert_eq!(secret(&other.requests()[0]), (true, true));
    // --proto limits redirects too.
    let out = site.curl(&["-sSL", "--proto-redir", "=https", &url]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "curl: (1) Protocol \"http\" disabled (in redirect)\n"
    );
    assert!(other.requests().is_empty());
}

/// What the list of processes shows for a program, with a blank after each argument but
/// perhaps the last. FreeBSD has the list as one text once a program has changed it.
#[cfg(not(target_os = "breenix"))]
fn listed(pid: u32) -> String {
    #[cfg(target_os = "linux")]
    let list = fs::read(format!("/proc/{pid}/cmdline")).unwrap();
    #[cfg(not(target_os = "linux"))]
    let list = bu_sys::procinfo::arguments(pid).unwrap().join(&0);
    String::from_utf8(list).unwrap().replace('\0', " ")
}
#[cfg(not(target_os = "breenix"))]
#[test]
fn the_list_of_processes_shows_no_password() {
    for (option, value) in [
        ("--user", "ann:secret"),
        ("--expand-user", "{{u}}:secret"),
        ("--expand-proxy-user", "ann:secret"),
    ] {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let mut curl = Command::new(env!("CARGO_BIN_EXE_curl"))
            .env_clear()
            .args(["-qsm5", "--variable", "u=ann", option, value, &url])
            .spawn()
            .unwrap();
        // It has read its options by the time it connects.
        let mut stream = listener.accept().unwrap().0;
        let shown = listed(curl.id());
        stream
            .write_all(reply("200 OK", "", "").as_bytes())
            .unwrap();
        drop(stream);
        curl.wait().unwrap();
        let want = format!(" {option} {} {url}", "*".repeat(value.len()));
        assert!(shown.contains(&want), "{shown}");
    }
}

#[test]
fn an_upload_survives_a_redirect_but_a_post_does_not() {
    let site = Site::new(|head| match head.split(' ').nth(1) {
        Some("/found") => reply("302 Found", "Location: /end\r\n", ""),
        Some("/other") => reply("303 See Other", "Location: /end\r\n", ""),
        _ => reply("200 OK", "", ""),
    });
    fs::write(site.dir.join("up"), "").unwrap();
    for (args, path, verb) in [
        (["-T", "up"], "/found", "PUT "),
        (["-T", "up"], "/other", "GET "),
        (["-d", ""], "/found", "GET "),
    ] {
        assert!(site
            .curl(&["-sL", args[0], args[1], &site.url(path)])
            .status
            .success());
        assert!(site.requests()[1].starts_with(verb), "{args:?} {path}");
    }
}

#[test]
fn proxies_from_the_environment() {
    let proxy = Site::new(|head| {
        if head.starts_with("CONNECT") {
            reply("407 Proxy Authentication Required", "", "")
        } else {
            reply("200 OK", "", "ok")
        }
    });
    let address = format!("http://u:p@{}", proxy.addr);
    let run = |name: &str, args: &[&str]| {
        let out = proxy.with(&[(name, &address)], &[&["-sS"], args].concat());
        (out.status.code(), proxy.requests())
    };
    let (code, seen) = run("http_proxy", &["http://example.test:80/a"]);
    assert_eq!(code, Some(0));
    assert!(seen[0].starts_with("GET http://example.test/a HTTP/1.1\r\n"));
    assert!(seen[0].contains("\r\nProxy-Authorization: Basic dTpw\r\n"));
    // The server's login stays out of what the proxy reads for https.
    let (code, seen) = run(
        "HTTPS_PROXY",
        &["-u", "me:secret", "https://example.test/a"],
    );
    assert_eq!(code, Some(56));
    assert!(seen[0].starts_with("CONNECT example.test:443 HTTP/1.1\r\n"));
    assert!(!seen[0].contains("\r\nAuthorization"));
    let direct = "http://127.0.0.1:1/";
    for (name, args) in [
        ("HTTP_PROXY", &[direct][..]),
        ("http_proxy", &["--noproxy", "127.0.0.0/8", direct]),
    ] {
        assert_eq!(run(name, args), (Some(7), Vec::new()), "{name}");
    }
}

#[test]
fn files_that_stay() {
    let site = Site::new(|head| {
        let name = "Content-Disposition: attachment; filename=../got\r\n";
        if head.contains("If-Modified-Since") {
            return reply("304 Not Modified", name, "");
        }
        reply("200 OK", name, "new")
    });
    let got = site.dir.join("got");
    fs::write(&got, "old").unwrap();
    for args in [
        &["-o", "got"][..],
        &["-i", "-o", "got"],
        &["-OJ", "--clobber"],
        &["-iOJ", "--clobber"],
    ] {
        let out = site.curl(&[&["-s", "-z", "got"], args, &[&site.url("/a")]].concat());
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        assert_eq!(fs::read_to_string(&got).unwrap(), "old", "{args:?}");
    }
    // The server's name loses its directory, and does not replace a file.
    let named = ["-s", "-O", "-J", &site.url("/a")];
    assert_eq!(site.curl(&named).status.code(), Some(23));
    assert_eq!(fs::read_to_string(&got).unwrap(), "old");
    fs::remove_file(&got).unwrap();
    assert_eq!(site.curl(&named).status.code(), Some(0));
    assert_eq!(fs::read_to_string(&got).unwrap(), "new");
    assert_eq!(fs::read_dir(&site.dir).unwrap().count(), 1);
}

/// A mistake in the startup file replaces nothing that the user did not name. The original
/// turns a switch on that has the value false, and keeps the tag of the last URL.
#[test]
fn a_mistake_in_the_startup_file_replaces_nothing() {
    let site = Site::new(|head| {
        let path = head.split(' ').nth(1).unwrap();
        reply("200 OK", &format!("ETag: \"{path}\"\r\n"), path)
    });
    let home = site.dir.to_str().unwrap();
    let run = |text: &str, args: &[&str]| {
        fs::write(site.dir.join(".curlrc"), text).unwrap();
        let out = site.with(&[("HOME", home)], args);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        out.stdout
    };
    let old = site.dir.join("report");
    fs::write(&old, "old").unwrap();
    for text in ["remote-name = false\n", "--remote-name NO\n", "-O 0\n"] {
        assert_eq!(run(text, &[&site.url("/report")]), b"/report", "{text}");
        assert_eq!(fs::read_to_string(&old).unwrap(), "old", "{text}");
    }
    let [one, two] = ["/one", "/two"].map(|path| format!("url = {}\n", site.url(path)));
    for text in [
        format!("etag-save = tag\n{one}{two}"),
        format!("etag-save = tag\n{one}{two}next\n{two}"),
    ] {
        for args in [&[][..], &["-sS"]] {
            assert_eq!(run(&text, args), b"/one", "{text}");
            let tag = fs::read_to_string(site.dir.join("tag")).unwrap();
            assert_eq!(tag.trim_end(), "\"/one\"", "{text}");
        }
    }
}

/// The way to a file can lead through a directory that is still to be made.
#[test]
fn the_header_of_an_error_replaces_no_file() {
    let site = Site::new(|_| reply("404 Not Found", "", ""));
    let cache = site.dir.join("cache");
    fs::write(&cache, "old").unwrap();
    let url = site.url("/");
    let out = site.curl(&["-sfi", "--create-dirs", "-o", "new/../cache", &url]);
    assert_eq!(out.status.code(), Some(22), "{out:?}");
    assert_eq!(fs::read_to_string(&cache).unwrap(), "old");
}

/// The original puts the header of the refusal in the place of the file.
#[test]
fn a_refused_tunnel_keeps_the_file() {
    let proxy = Site::new(|head| match head.starts_with("CONNECT") {
        true => reply("403 Forbidden", "", ""),
        false => reply("302 Found", "Location: https://b.test/\r\n", ""),
    });
    let file = proxy.dir.join("file");
    for (args, code) in [(&["-f"][..], 22), (&[], 56), (&["-C", "-"], 56)] {
        for old in ["old", ""] {
            fs::write(&file, old).unwrap();
            let way = format!("http://{}", proxy.addr);
            let common = ["-siL", "-o", "file", "-x", &way];
            // With -C, a redirect comes too late.
            let url = ["http://a.test/", "https://b.test/"][usize::from(args.len() > 1)];
            let out = proxy.curl(&[&common, args, &[url]].concat());
            assert_eq!(out.status.code(), Some(code), "{args:?}");
            let left = fs::read_to_string(&file).unwrap();
            match old {
                "" => assert!(left.starts_with("HTTP/1.1 403 "), "{args:?} {left}"),
                _ => assert_eq!(left, old, "{args:?}"),
            }
        }
    }
}

#[test]
fn a_failed_time_condition_keeps_the_file() {
    for body in ["", "changed"] {
        let site = Site::new(move |head| {
            assert!(head.contains("If-Unmodified-Since: "));
            reply("412 Precondition Failed", "", body)
        });
        let cache = site.dir.join("cache");
        fs::write(&cache, "old").unwrap();
        for (args, code) in [(&[][..], 0), (&["-f"], 22), (&["--fail-with-body"], 22)] {
            let common = ["-s", "-z", "-cache", "-o", "cache", &site.url("/")];
            let out = site.curl(&[args, &common, &["-w", "%{http_code}"]].concat());
            assert_eq!(out.status.code(), Some(code), "{args:?}");
            assert_eq!(out.stdout, b"412", "{args:?}");
            assert_eq!(fs::read_to_string(&cache).unwrap(), "old", "{args:?}");
        }
    }
    // Without a leading dash the 412 answers some other condition.
    let site = Site::new(|_| reply("412 Precondition Failed", "", "why"));
    let out = site.curl(&[
        "-s",
        "-z",
        "1 Jan 2026",
        "-H",
        "If-Match: x",
        &site.url("/"),
    ]);
    assert_eq!(out.stdout, b"why");
}

#[test]
fn a_date_counts_for_the_whole_alone() {
    let site = Site::new(|head| {
        let status = head.split(' ').nth(1).unwrap().trim_matches('/');
        let date = "Last-Modified: Wed, 01 Jan 2020 00:00:00 GMT\r\n";
        reply(&format!("{status} Fine"), date, "text")
    });
    for (path, date, args, shown) in [
        ("/206", "20210101", &[][..], "304"),
        ("/206", "20210101", &["-r", "0-3"], "text206"),
        ("/200", "20210101", &["-r", "0-3"], "text200"),
        // Neither newer nor older.
        ("/200", "20200101", &[], "304"),
        ("/200", "-20200101", &[], "304"),
        ("/200", "-20210101", &[], "text200"),
    ] {
        let common = ["-s", "-w", "%{http_code}", "-z", date, &site.url(path)];
        let out = site.curl(&[args, &common].concat());
        assert_eq!(out.stdout, shown.as_bytes(), "{path} {date} {args:?}");
    }
}

#[test]
fn retries_wait_and_end() {
    let site = Site::new(|_| reply("503 Busy", "Retry-After: 1\r\n", ""));
    let out = site.curl(&["--no-progress-meter", "--retry", "1", "-f", &site.url("/")]);
    assert_eq!(out.status.code(), Some(22));
    let failed = "curl: (22) The requested URL returned error: 503\n";
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        format!(
            "{failed}Warning: Problem : HTTP error. Will retry in 1 second. 1 retry left.\n{failed}"
        )
    );
    assert_eq!(site.requests().len(), 2);
    // A pause that the server asks for has to end before the time runs out.
    let site = Site::new(|_| reply("503 Busy", "Retry-After: 3\r\n", ""));
    let limited = [
        "--retry",
        "1",
        "--retry-max-time",
        "1",
        "--no-progress-meter",
    ];
    let out = site.curl(&[&limited[..], &[&site.url("/")]].concat());
    let told = String::from_utf8(out.stderr).unwrap();
    assert!(
        told.starts_with("Warning: The Retry-After: time would"),
        "{told}"
    );
    assert_eq!(site.requests().len(), 1);
    // A refused connection counts only on request.
    let closed = "http://127.0.0.1:1/";
    let refused = |args: &[&str]| {
        let out = site.curl(&[&["--retry", "1", "--retry-delay", "1"], args, &[closed]].concat());
        assert_eq!(out.status.code(), Some(7));
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("Will retry")
    };
    assert!(!refused(&[]));
    assert!(refused(&["--retry-connrefused"]));
}

#[test]
fn another_try_takes_back_what_the_last_one_wrote() {
    // The first reply to each request stops after two bytes.
    let cut = std::cell::Cell::new(false);
    let site = Site::new(move |head| {
        let start = if head.contains("Range: bytes=2-") {
            2
        } else {
            0
        };
        let status = ["200 OK", "206 Partial Content"][start / 2];
        cut.set(!cut.get());
        // A failed reply need not name the file that the next one does.
        let name = ["name", "filename"][usize::from(!cut.get() || head.contains(" /a "))];
        let fields = format!(
            "Content-Disposition: attachment; {name}=got\r\nContent-Range: bytes {start}-5/6\r\n"
        );
        let mut whole = reply(status, &fields, &"012345"[start..]);
        if cut.get() {
            whole.truncate(whole.len() - (4 - start));
        }
        whole
    });
    let got = site.dir.join("got");
    for (before, args, path) in [
        (Some("01"), &["-C", "2", "-o", "got"][..], "/a"),
        (Some("01"), &["-C", "-", "-o", "got"], "/a"),
        (None, &["-OJ"], "/a"),
        (None, &["-OJ"], "/got"),
    ] {
        let _ = fs::remove_file(&got);
        if let Some(text) = before {
            fs::write(&got, text).unwrap();
        }
        let again = ["-s", "--retry", "1", "--retry-all-errors"];
        let out = site.curl(&[&again, args, &[&site.url(path)]].concat());
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        assert_eq!(fs::read_to_string(&got).unwrap(), "012345", "{args:?}");
        assert_eq!(site.requests().len(), 2);
    }
}

#[test]
fn a_file_of_options_can_name_another() {
    let site = Site::new(|_| reply("200 OK", "", "ok"));
    let write = |name: &str, text: &str| fs::write(site.dir.join(name), text).unwrap();
    write("one", "config = two\n");
    write("two", &format!("silent\nurl = {}\n", site.url("/")));
    let out = site.curl(&["-K", "one"]);
    assert_eq!((out.status.code(), &out.stdout[..]), (Some(0), &b"ok"[..]));
    // A value for a flag, an unknown name, and a file that names itself.
    for text in ["silent = 1\n", "nonsense\n", "config = bad\n"] {
        write("bad", text);
        let out = site.curl(&["-K", "bad", &site.url("/")]);
        assert_eq!(out.status.code(), Some(26), "{text}");
    }
    // Help takes a subject, which only the last letter of a word shows.
    for (text, status, shown) in [
        ("help tls\n", 0, true),
        ("-h tls\n", 0, true),
        ("-sh tls\n", 0, true),
        ("-h\n", 0, true),
        ("-hs\n", 0, false),
        ("-hs tls\n", 26, false),
        ("version x\n", 0, false),
        ("-sM x\n", 0, false),
        ("no-manual x\n", 26, false),
    ] {
        write("help", text);
        let out = site.curl(&["-K", "help", &site.url("/")]);
        assert_eq!(out.status.code(), Some(status), "{text}");
        assert_eq!(out.stdout.ends_with(b"ok"), status == 0, "{text}");
        assert_eq!(out.stdout.len() > 2, shown, "{text}");
    }
}
