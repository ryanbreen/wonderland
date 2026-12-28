//! Files that a run must not lose, bytes that it must not mix up, and what a
//! server must not get to know or to choose.
use super::{
    site_tests::{html, status, wget, Site},
    *,
};
use std::{
    cell::Cell,
    net::{Ipv4Addr, SocketAddr, TcpListener},
    path::PathBuf,
    sync::{mpsc, Arc, Mutex},
};

/// A directory of its own for the files of a test.
struct Place(PathBuf);
impl Place {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("wget-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn path(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_owned()
    }
    fn put(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).unwrap()
    }
    fn read(&self, name: &str) -> String {
        let path = self.0.join(name);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }
    fn names(&self) -> Vec<String> {
        let entries = std::fs::read_dir(&self.0).unwrap();
        let name = |entry: Result<std::fs::DirEntry>| entry.unwrap().file_name();
        let mut names: Vec<_> = entries.map(|e| name(e).into_string().unwrap()).collect();
        names.sort();
        names
    }
}
impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A reply that is no page.
fn text(body: &str) -> String {
    html(body).replace("text/html", "text/plain")
}

/// The ten digits, or the part of them that a request asks for.
fn digits(fields: &str) -> String {
    const ALL: &str = "0123456789";
    let from = fields.lines().find_map(|f| f.strip_prefix("Range: bytes="));
    let Some(from) = from else {
        return format!("HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n{ALL}");
    };
    let from: usize = from.trim_end_matches('-').parse().unwrap();
    let rest = &ALL[from..];
    let size = rest.len();
    let part = format!("Content-Range: bytes {from}-9/10\r\nContent-Length: {size}");
    format!("HTTP/1.1 206 Partial Content\r\n{part}\r\n\r\n{rest}")
}

#[test]
fn a_check_leaves_the_files_alone() {
    let site = Site::new(|line, _| match line.split(' ').nth(1).unwrap() {
        "/" => html("<a href=/a>a</a>"),
        "/robots.txt" => html("User-agent: *\nDisallow: /b\n"),
        _ => html("text"),
    });
    let place = Place::new("check");
    place.put("f", "mine");
    place.put("robots.txt", "mine");
    let url = format!("http://{}/", site.origin);
    assert_eq!(wget(&["-q", "--spider", "-O", &place.path("f"), &url]), 0);
    assert_eq!(wget(&["-q", "--spider", "-O", &place.path("new"), &url]), 0);
    let dir = format!("-P{}", place.path(""));
    assert_eq!(wget(&["-q", "--spider", "-r", "-nH", &dir, &url]), 0);
    assert!(site.lines().contains(&"GET /robots.txt".to_owned()));
    assert_eq!(place.names(), ["f", "robots.txt"]);
    assert_eq!(place.read("f") + &place.read("robots.txt"), "minemine");
}

/// The rules of a site can get a name that is known only when they come.
#[test]
fn a_check_leaves_a_file_alone_that_the_server_names() {
    let site = Site::new(|line, _| match line.split(' ').nth(1).unwrap() {
        "/" => html("<a href=/a>a</a>"),
        "/robots.txt" => {
            let named = "Content-Disposition: attachment; filename=notes\r\nContent-Type";
            html("User-agent: *\n").replace("Content-Type", named)
        }
        _ => html("text"),
    });
    let url = format!("http://{}/", site.origin);
    for (option, name) in [
        ("-E", "robots.txt.html"),
        ("--content-disposition", "notes"),
    ] {
        let place = Place::new("named-check");
        place.put(name, "mine");
        let dir = format!("-P{}", place.path(""));
        let args = ["-q", "--spider", "-r", "-nH", option, &dir, &url];
        assert_eq!(wget(&args), 0, "{option}");
        assert_eq!(
            (place.names(), place.read(name)),
            (vec![name.into()], "mine".into())
        );
    }
    assert!(site.lines().contains(&"GET /robots.txt".to_owned()));
}

#[test]
fn older_files_make_room_but_partial_ones_go_on() {
    let site = Site::new(|_, fields| digits(fields));
    let url = format!("http://{}/f", site.origin);
    for (args, before, after) in [
        (
            &["-N", "--backups=2"][..],
            "old",
            &["0123456789", "old"][..],
        ),
        (
            &["-N", "--backups=2", "--unlink"],
            "old",
            &["0123456789", "old"],
        ),
        (&["-r", "-nH", "--backups=2"], "old", &["0123456789", "old"]),
        (&["-c", "--unlink"], "0123", &["0123456789"]),
        (&["-c", "--backups=2"], "0123", &["0123456789"]),
    ] {
        let place = Place::new("room");
        place.put("f", before);
        let old = std::fs::File::open(place.path("f")).unwrap();
        old.set_modified(UNIX_EPOCH).unwrap();
        let dir = format!("-P{}", place.path(""));
        assert_eq!(wget(&[args, &["-q", &dir, &url]].concat()), 0, "{args:?}");
        let names = &["f", "f.1"][..after.len()];
        let names: Vec<_> = names.iter().map(|name| place.read(name)).collect();
        assert_eq!(names, after, "{args:?}");
    }
}

/// Neither the name of the file nor that of a backup takes a file of the run away.
#[test]
fn no_backup_is_made_of_a_file_of_the_run() {
    let site = Site::new(|_, fields| digits(fields));
    let url = format!("http://{}/f", site.origin);
    for own in ["f", "f.1", "f.2"] {
        let place = Place::new("own-backup");
        place.put("f.1", "old");
        place.put(own, "a log");
        let dir = format!("-P{}", place.path(""));
        let log = format!("-o{}", place.path(own));
        assert_eq!(wget(&["--backups=2", &log, &dir, &url]), 3, "{own}");
        assert_eq!(place.read(own), "a log");
        assert_eq!(own != "f.1", place.read("f.1") == "old");
    }
}

#[test]
fn a_file_with_another_name_is_compared_and_stays() {
    let site =
        Site::new(
            |_, fields| match fields.contains("If-Modified-Since: Thu, 01 Jan 1970") {
                true => status("304 Not Modified", ""),
                false => digits(fields),
            },
        );
    let url = format!("http://{}/f", site.origin);
    for link in [true, false] {
        let place = Place::new("other");
        place.put("real", "0123456789");
        let (real, f) = (place.path("real"), place.path("f"));
        match link {
            true => std::os::unix::fs::symlink("real", &f).unwrap(),
            false => std::fs::hard_link(&real, &f).unwrap(),
        }
        let dir = format!("-P{}", place.path(""));
        let own = std::fs::File::open(&real).unwrap();
        own.set_modified(UNIX_EPOCH).unwrap();
        assert_eq!(wget(&["-qN", &dir, &url]), 0);
        // The server has a newer one.
        place.put("real", "old");
        own.set_modified(UNIX_EPOCH + Duration::from_secs(86400))
            .unwrap();
        assert_eq!(wget(&["-qN", &dir, &url]), 3);
        assert_eq!(place.read("f"), "old");
        assert_eq!(wget(&["-qN", "--unlink", &dir, &url]), 0);
        assert_eq!(place.read("f") + &place.read("real"), "0123456789old");
    }
}

#[test]
fn links_of_a_page_with_another_name_are_followed() {
    let site = Site::new(|line, fields| match line {
        _ if fields.contains("If-Modified-Since: ") => status("304 Not Modified", ""),
        "GET /p.html" => html("<a href=q>q</a>"),
        "GET /q" => text("q"),
        _ => status("404 Not Found", ""),
    });
    let place = Place::new("linked");
    let dir = format!("-P{}", place.path(""));
    let url = format!("http://{}/p.html", site.origin);
    for name in ["p.html", "about"] {
        place.put(name, "<a href=q>q</a>");
        std::fs::hard_link(place.path(name), place.path("other")).unwrap();
        assert_eq!(wget(&["-qrN", "-nH", &dir, &url]), 0, "{name}");
        assert_eq!(place.read("q"), "q");
        std::fs::remove_file(place.path("other")).unwrap();
        std::fs::remove_file(place.path("q")).unwrap();
    }
}

#[test]
fn an_error_page_is_no_part_of_a_file() {
    let site = Site::new(|_, _| status("404 Not Found", "").replace(": 0", ": 4") + "gone");
    let place = Place::new("error");
    place.put("f", "0123456789");
    let url = format!("http://{}/f", site.origin);
    let dir = format!("-P{}", place.path(""));
    assert_eq!(wget(&["-qc", "--content-on-error", &dir, &url]), 8);
    assert_eq!(place.read("f"), "0123456789");
}

#[test]
fn a_file_that_starts_later() {
    // The first reply ends after five bytes, and the second one goes on.
    let turn = Arc::new(Mutex::new(0));
    let turns = turn.clone();
    let site = Site::new(move |line, fields| {
        let mut turn = turns.lock().unwrap();
        *turn += 1;
        let reply = match line {
            "GET /whole" => digits(""),
            _ => digits(fields),
        };
        match (line, *turn) {
            ("GET /cut", 1) => reply[..reply.len() - 3].to_owned(),
            _ => reply,
        }
    });
    let place = Place::new("start");
    let [out, pipe, whole] = ["f", "p", "h"].map(|name| place.path(name));
    // A pipe takes nothing back.
    let mut make = std::process::Command::new("mkfifo");
    assert!(make.arg(&pipe).status().unwrap().success());
    let quick = ["-qt2", "--waitretry=0"];
    for name in ["cut", "whole"] {
        let url = format!("http://{}/{name}", site.origin);
        *turn.lock().unwrap() = 0;
        place.put("f", "a longer file from before");
        let args = [&quick[..], &["--start-pos=4", "-O", &out, &url]].concat();
        assert_eq!(wget(&args), 0);
        assert_eq!(place.read("f"), "456789", "{name}");
        *turn.lock().unwrap() = 0;
        let from = pipe.clone();
        let reader = std::thread::spawn(move || std::fs::read_to_string(from).unwrap());
        let args = [&quick[..], &["--start-pos=4", "-O", &pipe, &url]].concat();
        assert_eq!(wget(&args), 0);
        assert_eq!(reader.join().unwrap(), "456789", "{name}");
    }
    // The header that goes before the file is no part of it.
    *turn.lock().unwrap() = 0;
    let url = format!("http://{}/cut", site.origin);
    let args = [&quick[..], &["-c", "--save-headers", "-O", &whole, &url]].concat();
    assert_eq!(wget(&args), 0);
    assert_eq!(place.read("h"), digits(""));
}

/// The original's requests for these pages with --start-pos, with -O and without.
/// The suite's site honors no range for a page and has no robots.txt.
#[test]
fn links_and_rules_start_where_the_file_does() {
    // The whole of a text, or the part of it that a request asks for.
    let ranged = |body: &str, fields: &str| {
        let from = fields.lines().find_map(|f| f.strip_prefix("Range: bytes="));
        let from: usize = from.map_or(0, |from| from.trim_end_matches('-').parse().unwrap());
        let reply = html(&body[from..]);
        let part = format!(
            "206 Partial Content\r\nContent-Range: bytes {from}-{}/{}",
            body.len() - 1,
            body.len()
        );
        match from {
            0 => reply,
            _ => reply.replace("200 OK", &part),
        }
    };
    const PAGE: &str = "0123<a href=/no>n</a><a href=/yes>y</a>";
    const RULES: &str = "User-agent: *\nDisallow: /no\n";
    for (page, rules, note, cut) in [
        // Which of the two the server sends whole, whatever part is asked for.
        (true, false, "####\n", false),
        (false, true, "####\n", false),
        (false, false, "####\n", false),
        (false, false, "####\n", true),
        // The first line loses its name, and with it the rule.
        (false, false, "", false),
        (false, true, "", false),
    ] {
        let place = Place::new("rules");
        let out = place.path("f");
        let dir = format!("-P{}", place.path("d"));
        for to in [["-O", &out], ["-nH", &dir]] {
            let turns = Mutex::new([0; 2]);
            let site = Site::new(move |line, fields| {
                let (at, whole, body) = match line {
                    "GET /" => (0, page, PAGE.to_owned()),
                    "GET /robots.txt" => (1, rules, format!("{note}{RULES}")),
                    _ => return status("404 Not Found", ""),
                };
                let reply = ranged(&body, if whole { "" } else { fields });
                let turn = &mut turns.lock().unwrap()[at];
                *turn += 1;
                match cut && *turn == 1 {
                    true => reply[..reply.len() - 12].to_owned(),
                    false => reply,
                }
            });
            let url = format!("http://{}/", site.origin);
            let args = ["-qr", "--waitretry=0", "--start-pos=4", to[0], to[1], &url];
            assert_eq!(wget(&args), 8, "{to:?}");
            let lines = site.lines();
            assert!(lines.contains(&"GET /yes".into()), "{lines:?}");
            let barred = !lines.contains(&"GET /no".into());
            assert_eq!(barred, !note.is_empty(), "{page} {rules} {cut} {to:?}");
        }
        assert_eq!(
            place.read("f"),
            format!("{}{}", &PAGE[4..], &format!("{note}{RULES}")[4..])
        );
    }
}

#[test]
fn a_part_is_as_long_as_the_server_said() {
    // The end of the chunks comes too early, and once more it does not.
    let turn = Cell::new(0);
    let site = Site::new(move |_, fields| {
        turn.set(turn.get() + 1);
        let part = |range: &str, text: &str| {
            let head = "HTTP/1.1 206 Partial Content\r\nTransfer-Encoding: chunked";
            let size = text.len();
            format!(
                "{head}\r\nContent-Range: bytes {range}/10\r\n\r\n{size}\r\n{text}\r\n0\r\n\r\n"
            )
        };
        match turn.get() {
            1 => part("4-9", "45"),
            _ if fields.contains("Range: bytes=6-") => part("6-9", "6789"),
            _ => status("400 Bad Request", ""),
        }
    });
    let place = Place::new("part");
    place.put("f", "0123");
    let url = format!("http://{}/f", site.origin);
    let dir = format!("-P{}", place.path(""));
    assert_eq!(wget(&["-qct2", "--waitretry=0", &dir, &url]), 0);
    assert_eq!(place.read("f"), "0123456789");
}

/// It is a loss as any other, not a reply that breaks the protocol.
#[test]
fn a_connection_can_end_between_two_chunks() {
    let turn = Cell::new(0);
    let site = Site::new(move |_, _| {
        turn.set(turn.get() + 1);
        let end = if turn.get() == 3 { "0\r\n\r\n" } else { "" };
        format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n0123\r\n{end}")
    });
    let place = Place::new("chunks");
    let url = format!("http://{}/f", site.origin);
    let dir = format!("-P{}", place.path(""));
    assert_eq!(wget(&["-qt1", &dir, &url]), 4);
    assert_eq!(wget(&["-qt2", "--waitretry=0", "-O", &place.path("g"), &url]), 0);
    assert_eq!(place.read("g"), "0123");
}

/// The server has the new record by then, and would make another one. An error says no more about that.
#[test]
fn a_post_with_an_answer_is_not_sent_again() {
    for reply in [
        "Transfer-Encoding: chunked\r\n\r\n4\r\n0123\r\n",
        "Transfer-Encoding: chunked\r\n\r\n8\r\n0123",
        "Content-Length: 8\r\n\r\n0123",
    ] {
        for (verb, status, want) in [("POST", 200, 1), ("POST", 500, 1), ("PATCH", 200, 1), ("PUT", 500, 2)] {
            let turn = Arc::new(Mutex::new(0));
            let turns = turn.clone();
            let site = Site::new(move |_, _| {
                *turns.lock().unwrap() += 1;
                format!("HTTP/1.1 {status} X\r\n{reply}")
            });
            let url = format!("http://{}/f", site.origin);
            let method = format!("--method={verb}");
            let args = ["-qt2", "--waitretry=0", "--content-on-error", "-O/dev/null", &method, &url];
            assert_eq!(wget(&args), 4, "{verb} {status}");
            assert_eq!(*turn.lock().unwrap(), want, "{verb} {status} {reply}");
        }
    }
}

/// An FTP server, which has every file that a client asks for. What the client
/// said comes when it is gone. `lost` comes whole, but the server calls it a
/// failure, `short` lacks bytes that the server counted, `halves` comes in two
/// parts, of `none` nothing does, and `empty` has no bytes. `shrinks` loses all
/// of its bytes after the first try, and the server sends no part of it.
fn files() -> (SocketAddr, mpsc::Receiver<String>) {
    server(|_| None)
}
/// The same server with other answers of its own to what a client said so far: a reply,
/// or what comes over a data connection.
fn server(own: fn(&str) -> Option<&'static str>) -> (SocketAddr, mpsc::Receiver<String>) {
    let (done, said) = mpsc::channel();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let origin = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let data = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = data.local_addr().unwrap().port();
        let port = format!("227 (127,0,0,1,{},{})", port >> 8, port & 255);
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut input = BufReader::new(stream.try_clone().unwrap());
            let mut seen = String::new();
            stream.write_all(b"220 ready\r\n").unwrap();
            loop {
                let start = seen.len();
                if input.read_line(&mut seen).unwrap() == 0 {
                    let _ = done.send(seen);
                    break;
                }
                let send = |text: &str| {
                    data.accept().unwrap().0.write_all(text.as_bytes()).unwrap();
                    "150 file\r\n226 done"
                };
                let reply = match &seen[start..start + 4] {
                    _ if own(&seen).is_some() => match own(&seen).unwrap() {
                        reply if reply.as_bytes().get(3) == Some(&b' ') => reply,
                        text => send(text),
                    },
                    "USER" => "331 word",
                    "PASS" => "230 in",
                    "PWD\r" => "257 \"/\"",
                    "PASV" => &port,
                    "LIST" => {
                        let row = "-rw-r--r-- 1 0 0 4 Jan 01 2025";
                        send(&format!("{row} a?b\r\n{row} a%20b\r\n{row} a#b\r\n"))
                    }
                    "RETR" if seen.ends_with("lost\r\n") => {
                        send("file");
                        "150 file\r\n426 lost"
                    }
                    "RETR" if seen.ends_with("none\r\n") => {
                        send("");
                        "150 file\r\n426 lost"
                    }
                    "RETR" if seen.ends_with("empty\r\n") => send(""),
                    "RETR" if seen.ends_with("REST 4\r\nRETR shrinks\r\n") => send(""),
                    "RETR" if seen.ends_with("shrinks\r\n") => {
                        send("file");
                        "150 file\r\n426 lost"
                    }
                    "RETR" if seen.ends_with("REST 2\r\nRETR halves\r\n") => send("le"),
                    "RETR" if seen.ends_with("halves\r\n") => {
                        send("fi");
                        "150 file\r\n426 lost"
                    }
                    "RETR" => send("file"),
                    "REST" if seen.contains("shrinks") => "502 no",
                    "REST" => "350 go on",
                    "SIZE" if seen.ends_with("shrinks\r\n") => "550 no",
                    "SIZE" if seen.ends_with("lost\r\n") => "213 4",
                    "SIZE" if seen.ends_with("halves\r\n") => "213 4",
                    "SIZE" if seen.ends_with("none\r\n") => "213 4",
                    "SIZE" if seen.ends_with("short\r\n") => "213 9",
                    _ => "200 ok",
                };
                stream.write_all(format!("{reply}\r\n").as_bytes()).unwrap();
            }
        }
    });
    (origin, said)
}

#[test]
fn the_size_of_a_file_over_ftp_tells_whether_it_is_whole() {
    let (origin, server) = files();
    let place = Place::new("sizes");
    let dir = format!("-P{}", place.path(""));
    let get = |name: &str| {
        let url = format!("ftp://{origin}/{name}");
        let status = wget(&["-qt2", "-T4", "--waitretry=0", &dir, &url]);
        let said = server.recv_timeout(Duration::from_secs(10)).unwrap();
        (status, said.matches("RETR").count())
    };
    // Every byte came, so the second try has nothing to ask for.
    assert_eq!(get("lost"), (0, 1));
    assert_eq!(get("short"), (4, 2));
}

#[test]
fn a_file_stays_when_ftp_brings_none_in_its_place() {
    let (other, _server) = files();
    let site = Site::new(move |line, _| {
        let name = match line {
            "GET /rejected" => "file",
            "GET /emptied" => "empty",
            _ => "none",
        };
        status("302 Found", &format!("Location: ftp://{other}/{name}\r\n"))
    });
    let place = Place::new("stays");
    let dir = format!("-P{}", place.path(""));
    let get = |name: &str, args: &[&str]| {
        place.put(name, "mine");
        let url = format!("http://{}/{name}", site.origin);
        let usual = ["-qr", "-nH", "-t2", "-T4", "--waitretry=0", &dir, &url];
        let status = wget(&[&usual, args].concat());
        (status, place.read(name))
    };
    // What comes for a name that -A rejects goes again, and not the file here.
    assert_eq!(get("rejected", &["-A*.txt"]), (0, "mine".into()));
    assert_eq!(get("rejected", &["-Rejected"]), (0, "mine".into()));
    assert_eq!(get("kept", &[]), (4, "mine".into()));
    // Nothing is what the server has here.
    assert_eq!(get("emptied", &[]), (0, String::new()));
    assert_eq!(place.names(), ["emptied", "kept", "rejected"]);
}

#[test]
fn a_file_over_ftp_that_changed_gets_no_part_of_the_new_one() {
    let (origin, _server) = server(|said| {
        let sizes = said.matches("SIZE halves").count();
        let last = said.lines().last().unwrap();
        (last.starts_with("SIZE") && sizes > 1).then_some("213 6")
    });
    let place = Place::new("grown");
    let dir = format!("-P{}", place.path(""));
    let url = format!("ftp://{origin}/halves");
    assert_eq!(wget(&["-qt3", "-T4", "--waitretry=0", &dir, &url]), 4);
    assert_eq!(place.read("halves"), "fi");
}

/// The second try finds a new file, cannot go on with the part, and gets nothing.
#[test]
fn a_file_over_ftp_that_does_not_come_says_nothing_about_the_part() {
    let (origin, _server) = server(|said| {
        let last = said.lines().last().unwrap();
        match (last.get(..4)?, said.matches("SIZE").count()) {
            ("SIZE", 2..) => Some("213 6"),
            ("REST", 2) => Some("502 no"),
            ("RETR", 2) => Some("425 busy"),
            _ => None,
        }
    });
    let place = Place::new("unsent");
    let dir = format!("-P{}", place.path(""));
    let url = format!("ftp://{origin}/halves");
    assert_eq!(wget(&["-qt4", "-T4", "--waitretry=0", &dir, &url]), 4);
    assert_eq!(place.read("halves"), "fi");
}

#[test]
fn an_archive_has_what_all_tries_over_ftp_got() {
    let (origin, _server) = files();
    let place = Place::new("tries");
    let dir = format!("-P{}", place.path(""));
    for (name, all) in [("lost", "file"), ("halves", "file"), ("shrinks", "")] {
        let url = format!("ftp://{origin}/{name}");
        let file = format!("--warc-file={}", place.path(name));
        let plain = ["-qt2", "-T4", "--waitretry=0", "--no-warc-compression"];
        assert_eq!(wget(&[&plain[..], &[&file, &dir, &url]].concat()), 0);
        assert_eq!(place.read(name), all);
        let text = place.read(&format!("{name}.warc"));
        let (_, record) = text.split_once(&format!("<{url}>")).unwrap();
        let (_, block) = record.split_once("\r\n\r\n").unwrap();
        let whole = format!("{all}\r\n\r\nWARC/1.0\r\n");
        assert!(block.starts_with(&whole), "{block}");
    }
}

#[test]
fn an_empty_file_over_ftp_has_the_name_that_the_message_gives() {
    let (origin, _server) = files();
    let place = Place::new("named");
    place.put("empty", "mine");
    // The archive ends with the messages.
    let file = format!("--warc-file={}", place.path("log"));
    let dir = format!("-P{}", place.path(""));
    let url = format!("ftp://{origin}/empty");
    let args = ["-nv", "-T4", "--no-warc-compression", &file, &dir, &url];
    assert_eq!(wget(&args), 0);
    assert_eq!(place.names(), ["empty", "empty.1", "log.warc"]);
    assert!(place.read("log.warc").contains("empty.1\" [1]"));
}

#[test]
fn a_file_that_stays_takes_no_listing() {
    let (origin, server) = files();
    let place = Place::new("listing");
    place.put("f", "mine");
    let dir = format!("-P{}", place.path(""));
    let args = ["-q", "-nc", "--preserve-permissions", "-T4", &dir];
    let url = format!("ftp://{origin}/f");
    assert_eq!(wget(&[&args[..], &[&url]].concat()), 0);
    assert!(server.try_recv().is_err());
    assert_eq!(place.read("f"), "mine");
}

#[test]
fn a_file_that_the_listing_leaves_out_comes_all_the_same() {
    let (origin, _) = files();
    let place = Place::new("unlisted");
    let dir = format!("-P{}", place.path(""));
    let url = format!("ftp://{origin}/f");
    assert_eq!(wget(&["-q", "-r", "-nH", "-T4", &dir, &url]), 0);
    assert_eq!(place.read("f"), "file");
    // One that -R leaves out stays as it is.
    place.put("f", "mine");
    assert_eq!(wget(&["-q", "-r", "-nH", "-T4", "-Rf", &dir, &url]), 0);
    assert_eq!(place.read("f"), "mine");
}

#[test]
fn a_byte_outside_utf_8_is_its_number_in_a_message() {
    let name = OsStr::from_bytes(b"caf\xe9 \xc3\xa9").to_owned();
    assert_eq!(target::Name(name).to_string(), "caf\\351 \u{e9}");
}

#[test]
fn a_directory_among_the_backups_stays() {
    let site = Site::new(|_, fields| digits(fields));
    let url = format!("http://{}/f", site.origin);
    let place = Place::new("backups");
    let dir = format!("-P{}", place.path(""));
    std::fs::create_dir(place.path("f.1")).unwrap();
    let args = ["-q", "--backups=2", &dir, &url];
    // With no older file nothing has to move.
    assert_eq!(wget(&["-q", "--backups=1", &dir, &url]), 0);
    place.put("f", "mine");
    assert_eq!(wget(&args), 3);
    assert_eq!(place.names(), ["f", "f.1"]);
    assert_eq!(place.read("f"), "mine");
}

#[test]
fn a_login_stays_with_the_server_that_the_user_named() {
    let login = ["-qt1", "-T4", "--user=u", "--password=secret"];
    let place = Place::new("login");
    let dir = format!("-P{}", place.path(""));
    // A redirect, a link, and a list each name an FTP server.
    for way in ["redirect", "link", "list"] {
        let (other, server) = files();
        let site = Site::new(move |line, _| match (way, line) {
            ("redirect", _) => status("302 Found", &format!("Location: ftp://{other}/f\r\n")),
            (_, "GET /robots.txt") => status("404 Not Found", ""),
            ("link", _) => html(&format!("<a href=ftp://{other}/f>f</a>")),
            _ => text(&format!("ftp://{other}/f\n")),
        });
        let url = format!("http://{}/x", site.origin);
        let args = match way {
            "redirect" => vec![&*url],
            "link" => vec!["-rH", "--follow-ftp", &url],
            _ => vec!["-i", &url],
        };
        assert_eq!(wget(&[&login[..], &[&dir], &args].concat()), 0, "{way}");
        let said = server.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(said.starts_with("USER anonymous\r\n"), "{way}: {said}");
        assert!(!said.contains("secret"), "{way}");
    }
    // The user's own FTP server gets it.
    let (own, server) = files();
    let url = format!("ftp://{own}/f");
    assert_eq!(wget(&[&login[..], &[&dir, &url]].concat()), 0);
    let said = server.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(said.starts_with("USER u\r\nPASS secret\r\n"), "{said}");
}

#[test]
fn a_list_from_a_server_names_no_one_who_gets_secrets() {
    let other = Site::new(|_, _| html("2"));
    let far = other.origin.clone();
    let near = Arc::new(Mutex::new(String::new()));
    let here = near.clone();
    let site = Site::new(move |line, _| match line {
        "GET /list" => text(&format!(
            "http://{}/1\nhttp://{far}/2\n",
            here.lock().unwrap()
        )),
        _ => html("1"),
    });
    near.lock().unwrap().clone_from(&site.origin);
    let place = Place::new("list");
    let url = format!("http://{}/list", site.origin);
    let secrets = [
        "--header=Authorization: Bearer word",
        "--header=Cookie: a=b",
    ];
    let out = place.path("f");
    let args = ["-q", secrets[0], secrets[1], "-O", &out, "-i", &url];
    assert_eq!(wget(&args), 0);
    // The list goes to the output too, and is read all the same.
    assert!(place.read("f").ends_with("/2\n12"));
    assert_eq!(site.logins(), ["Bearer word"; 2]);
    let basic = ["--auth-no-challenge", "--user=u", "--password=p"];
    let args = ["-q", basic[0], basic[1], basic[2], "-O", &out, "-i", &url];
    assert_eq!(wget(&args), 0);
    assert_eq!(site.logins()[2..], ["Basic dTpw"; 2]);
    assert_eq!(other.logins(), ["-"; 2]);
    assert!(!other.fields().contains("Cookie: "));
}

#[test]
fn a_list_can_come_over_ftp_and_name_logins() {
    let (other, server) = files();
    let heard = || server.recv_timeout(Duration::from_secs(10)).unwrap();
    let site = Site::new(move |line, _| match line {
        "GET /list" => text(&format!("ftp://ann:word@{other}/f\n")),
        _ => status("302 Found", &format!("Location: ftp://{other}/list\r\n")),
    });
    let place = Place::new("moved");
    let out = place.path("f");
    let get = |out: &str, name: &str| {
        let url = format!("http://{}/{name}", site.origin);
        assert_eq!(wget(&["-qt1", "-T4", "-O", out, "-i", &url]), 0, "{name}");
    };
    get(&out, "list");
    let said = heard();
    assert!(said.starts_with("USER ann\r\nPASS word\r\n"), "{said}");
    // The server's list names `file`, which it has as well.
    get(&out, "moved");
    assert!(heard().ends_with("RETR list\r\n") && heard().ends_with("RETR file\r\n"));
    assert_eq!(place.read("f"), "filefile");
    // Standard output takes a list that nothing reads back.
    get("-", "moved");
    assert!(heard().ends_with("RETR list\r\n") && server.try_recv().is_err());
}

#[test]
fn names_of_a_directory_are_no_syntax() {
    let (origin, server) = files();
    let place = Place::new("names");
    let dir = format!("-P{}", place.path(""));
    assert_eq!(
        wget(&["-qr", "-nd", "-T4", &dir, &format!("ftp://{origin}/")]),
        0
    );
    let said = server.recv_timeout(Duration::from_secs(10)).unwrap();
    for name in ["a?b", "a%20b", "a#b"] {
        assert!(said.contains(&format!("RETR {name}\r\n")), "{said}");
        assert_eq!(place.read(name), "file");
    }
}

/// What the server says to the last command, for a directory with these rows.
fn listed(said: &str, rows: &'static str) -> Option<&'static str> {
    let last = said.lines().last().unwrap();
    last.starts_with("LIST").then_some(rows)
}
#[test]
fn a_walk_over_ftp_takes_what_the_options_ask_for() {
    const ROWS: &str = "-rw-r--r-- 1 0 0 4 Jan 01 2025 one\r\n\
                        -rw-r--r-- 1 0 0 4 Jan 01 2025 two\r\n\
                        -rw-r--r-- 1 0 0 4 Jan 01 2025 ../up\r\n\
                        -rw-r--r-- 1 0 0 4 Jan 01 2025 dir/in\r\n";
    let (origin, _) = server(|said| listed(said, ROWS));
    for (option, wanted) in [
        ("--accept-regex=/t", &["two"][..]),
        ("--reject-regex=/t", &["one"]),
        ("-l2", &["one", "two"]),
    ] {
        let place = Place::new("regex");
        let dir = format!("-P{}", place.path(""));
        let url = format!("ftp://{origin}/");
        assert_eq!(wget(&["-qr", "-nH", "-T4", option, &dir, &url]), 0);
        assert_eq!(place.names(), wanted, "{option}");
    }
}
#[test]
fn a_server_of_ftp_that_is_busy_gets_another_try() {
    let (origin, server) = server(|said| said.contains("RETR").then_some("450 busy"));
    let place = Place::new("busy");
    let dir = format!("-P{}", place.path(""));
    let url = format!("ftp://{origin}/f");
    let args = ["-q", "-t2", "-T4", "--waitretry=0", &dir, &url];
    assert_eq!(wget(&args), 4);
    for _ in 0..2 {
        let said = server.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(said.ends_with("RETR f\r\n"), "{said}");
    }
    assert!(place.names().is_empty());
}
#[test]
fn a_server_of_ftp_without_list_a_shows_every_directory() {
    const ROWS: &str = "drwxr-xr-x 1 0 0 4 Jan 01 2025 d\r\n";
    // It refuses LIST -a, and the directory in the first one is not lost.
    let (origin, _) = server(|said| {
        let below = said.contains("CWD /d");
        match said.lines().last().unwrap() {
            "SYST" => Some("215 Windows_NT"),
            "LIST -a" => Some("500 what"),
            "LIST" if below => Some("-rw-r--r-- 1 0 0 4 Jan 01 2025 in\r\n"),
            "LIST" => Some(ROWS),
            _ => None,
        }
    });
    let place = Place::new("odd");
    let dir = format!("-P{}", place.path(""));
    let args = ["-qr", "-nH", "-t2", "-T4", "--waitretry=0", &dir];
    let url = format!("ftp://{origin}/");
    assert_eq!(wget(&[&args[..], &[&url]].concat()), 0);
    assert_eq!(place.read("d/in"), "file");
    // LIST -a brings nothing, and LIST alone is refused.
    let busy = |said: &str| match said.lines().last().unwrap() {
        "SYST" => Some("215 Windows_NT"),
        "LIST -a" => Some(""),
        "LIST" => Some("450 busy"),
        _ => None,
    };
    let gone = |said: &str| match said.lines().last().unwrap() {
        "SYST" => Some("215 Windows_NT"),
        "LIST -a" => Some(""),
        "LIST" => Some("550 gone"),
        _ => None,
    };
    for (own, code) in [(busy as fn(&str) -> Option<&'static str>, 4), (gone, 8)] {
        let url = format!("ftp://{}/", server(own).0);
        assert_eq!(wget(&[&args[..], &[&url]].concat()), code);
    }
}
#[test]
fn a_listing_in_an_unknown_form_gives_a_page_without_links() {
    let (origin, _) = server(|said| match said.lines().last().unwrap() {
        "SYST" => Some("215 OS/400 is the remote operating system."),
        _ => listed(said, "QSYS  197  03/02/26 10:00:00 *STMF  b.txt\r\n"),
    });
    let place = Place::new("form");
    let dir = format!("-P{}", place.path(""));
    let url = format!("ftp://{origin}/");
    assert_eq!(wget(&["-q", "-t1", "-T4", &dir, &url]), 0);
    let page = place.read("index.html");
    assert!(
        page.contains("Index of") && !page.contains("b.txt"),
        "{page}"
    );
    // There is nothing to follow, so a whole tree cannot come, or the files of a pattern.
    assert_eq!(wget(&["-qr", "-t1", "-T4", &dir, &url]), 8);
    let some = format!("{url}*.txt");
    for option in ["-qr", "-qN", "-q"] {
        assert_eq!(wget(&[option, "-t1", "-T4", &dir, &some]), 8, "{option}");
    }
}
#[test]
fn a_proxy_gets_the_login_of_a_url_of_ftp() {
    let site = Site::new(|line, _| text(line));
    let place = Place::new("proxied");
    let proxy = format!("-eftp_proxy=http://{}/", site.origin);
    let file = format!("-O{}", place.path("f"));
    assert_eq!(wget(&["-q", &proxy, &file, "ftp://u:p@h.test/f"]), 0);
    assert_eq!(place.read("f"), "GET ftp://u:p@h.test/f");
}
#[test]
fn an_older_reply_without_a_size_replaces_no_file() {
    let site = Site::new(|_, _| {
        let date = "Last-Modified: Wed, 01 Jan 2020 00:00:00 GMT\r\nConnection: close";
        format!("HTTP/1.1 200 OK\r\n{date}\r\n\r\nnew")
    });
    let place = Place::new("sizeless");
    place.put("f", "mine");
    let dir = format!("-P{}", place.path(""));
    let url = format!("http://{}/f", site.origin);
    assert_eq!(wget(&["-qN", &dir, &url]), 0);
    assert_eq!(place.read("f"), "mine");
}
#[test]
fn a_link_over_ftp_is_made_or_followed_and_never_written_through() {
    const ROWS: &str = "lrwxrwxrwx 1 0 0 3 Jan 01 2025 link -> own\r\n";
    let (origin, _) = server(|said| listed(said, ROWS));
    let place = Place::new("links");
    let dir = format!("-P{}", place.path(""));
    let url = format!("ftp://{origin}/");
    let link = PathBuf::from(place.path("link"));
    place.put("own", "mine");
    for _ in 0..2 {
        let args = ["-qr", "-nH", "-T4", "--no-retr-symlinks", &dir, &url];
        assert_eq!(wget(&args), 0);
        assert_eq!(std::fs::read_link(&link).unwrap(), PathBuf::from("own"));
    }
    // The file of the server takes the place of the link.
    assert_eq!(wget(&["-qr", "-nH", "-T4", &dir, &url]), 0);
    assert!(!link.is_symlink());
    assert_eq!(
        (place.read("link"), place.read("own")),
        ("file".into(), "mine".into())
    );
}

#[test]
fn a_link_over_ftp_takes_no_file_away() {
    const ROWS: &str = "-rw-r--r-- 1 0 0 4 Jan 01 2025 a\r\n\
                        lrwxrwxrwx 1 0 0 3 Jan 01 2025 link -> own\r\n\
                        -rw-r--r-- 1 0 0 4 Jan 01 2025 z\r\n";
    let (origin, _) = server(|said| listed(said, ROWS));
    let url = format!("ftp://{origin}/");
    let usual = ["-qr", "-nH", "-T4", "--no-retr-symlinks", &url];
    let run = |place: &Place, args: &[&str]| {
        let dir = format!("-P{}", place.path(""));
        wget(&[&usual[..], args, &[&dir]].concat())
    };
    let place = Place::new("linked-over");
    place.put("link", "mine");
    assert_eq!(run(&place, &["--backups=1"]), 0);
    assert_eq!(place.read("link.1"), "mine");
    assert!(PathBuf::from(place.path("link")).is_symlink());
    // What this run writes to is there in the end, and is where it should be.
    let place = Place::new("owned");
    let link = place.path("link");
    for option in ["-O", "--save-cookies=", "-o", "--rejected-log="] {
        assert_eq!(run(&place, &[&format!("{option}{link}")]), 3, "{option}");
        assert!(!PathBuf::from(&link).is_symlink(), "{option}");
        assert!(!place.names().contains(&"own".to_owned()), "{option}");
        if option == "-O" {
            assert_eq!(place.read("link"), "filefile");
        }
        let _ = std::fs::remove_file(&link);
    }
    // A file with the name of one of the run is not saved over it.
    let log = format!("-o{}", place.path("z"));
    place.put("z", "a log");
    assert_eq!(run(&place, &[&log]), 3);
    assert_eq!(place.read("z"), "a log");
}

#[test]
fn a_server_hides_no_file_and_moves_no_cursor() {
    let site = Site::new(|line, _| match line {
        "GET /named" => status(
            "200 \u{9b}2J",
            "Content-Disposition: attachment; filename=.wgetrc\r\n\
             Content-Type: a/\u{9b}31m\r\n",
        ),
        _ => status("302 Found", "Location: no://\u{9b}2J/\r\n"),
    });
    let place = Place::new("hidden");
    let dir = format!("-P{}", place.path(""));
    let log = place.path("log");
    let url = format!("http://{}/", site.origin);
    let named = format!("{url}named");
    let args = [
        "-St1",
        "--content-disposition",
        "-o",
        &log,
        &dir,
        &named,
        &url,
    ];
    let (mut opt, urls) = Options::parse(args.iter().map(OsString::from)).unwrap();
    opt.open_log().unwrap();
    opt.always(format_args!("\x1b]0;T\x07\n"));
    Job::new(&opt).run(urls).unwrap();
    assert_eq!(place.names(), ["%2Ewgetrc", "log"]);
    let text = place.read("log");
    let bad = |c: char| c.is_control() && c != '\n';
    assert!(!text.contains(bad), "{text:?}");
    assert!(text.contains(r"\033]0;T\a"), "{text}");
}

#[test]
fn the_hsts_file_keeps_what_others_learned() {
    let place = Place::new("hsts");
    let now = now();
    let row = |host: &str, port: u16| format!("{host}\t{port}\t0\t{now}\t1000\n");
    let file = format!("--hsts-file={}", place.path("known"));
    let args = [&*file, "http://a.test/"].map(OsString::from);
    let (opt, _) = Options::parse(args.into_iter()).unwrap();
    place.put("known", &(row("a.test", 0) + &row("a.test", 8443)));
    opt.open_hsts();
    let secured = |url: &str| opt.secured(&mut Url::parse(url.as_bytes()).unwrap());
    assert!(secured("http://a.test/") && secured("http://a.test:8443/"));
    // Another run writes the file in the meantime.
    place.put(
        "known",
        &(row("a.test", 0) + &row("a.test", 8443) + &row("b.test", 0)),
    );
    let reply = b"HTTP/1.1 200 OK\r\nStrict-Transport-Security: max-age=0\r\n\r\n";
    let reply = bu_http::Response::read_raw(&mut &reply[..], false, &mut Vec::new()).unwrap();
    opt.learn(&Url::parse(b"https://a.test/").unwrap(), &reply);
    assert!(!secured("http://a.test/") && secured("http://a.test:8443/"));
    opt.save_hsts();
    let text = place.read("known");
    let mut rows: Vec<_> = text.lines().filter(|row| !row.starts_with('#')).collect();
    rows.sort();
    let want = row("a.test", 8443) + &row("b.test", 0);
    assert_eq!(rows, want.lines().collect::<Vec<_>>());
    assert_eq!(place.names(), ["known"]);
}

#[test]
fn a_question_about_a_kept_file_uses_tls_too() {
    // Take the first byte of each connection, and hang up.
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (say, heard) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut first = [0];
            stream.unwrap().read_exact(&mut first).unwrap();
            say.send(first[0]).unwrap();
        }
    });
    let place = Place::new("asks");
    place.put("known", &format!("localhost\t{port}\t0\t{}\t1000\n", now()));
    std::fs::create_dir(place.0.join("docs")).unwrap();
    place.put("docs/index.html", "<a href=one>1</a>");
    // The host itself, and one that leads to it.
    let leads = format!("Location: http://localhost:{port}/docs\r\n");
    let site = Site::new(move |_, _| status("302 Found", &leads));
    for host in [format!("localhost:{port}"), site.origin.clone()] {
        let file = format!("--hsts-file={}", place.path("known"));
        let dir = format!("-P{}", place.0.display());
        let url = format!("http://{host}/docs");
        let login = ["--user=u", "--password=p", "--auth-no-challenge"];
        let args = ["-qr", "-nc", "-nH", "-4", "-t1", &file, &dir, &url];
        let args = [&login[..], &args].concat();
        let (opt, urls) = Options::parse(args.iter().map(OsString::from)).unwrap();
        let mut job = Job::new(&opt);
        let _ = job.run(urls);
        assert_ne!(job.status, 0, "{host}");
        // 22 begins a handshake, and "H" or "G" a request that anyone can read.
        assert_eq!(heard.try_iter().collect::<Vec<_>>(), [22, 22], "{host}");
    }
    assert_eq!(site.lines(), ["HEAD /docs", "GET /docs"]);
}

/// Whom --ca-certificate and --ca-directory leave to vouch for a server.
#[test]
fn a_directory_without_authorities_does_not_bring_back_those_of_the_system() {
    let place = Place::new("roots");
    place.put("junk", "no certificate");
    std::fs::create_dir(place.0.join("empty")).unwrap();
    std::fs::create_dir(place.0.join("other")).unwrap();
    place.put("other/junk.pem", "no certificate");
    let file = |name: &str| format!("--ca-certificate={}", place.path(name));
    let from = |name: &str| format!("--ca-directory={}", place.path(name));
    for (args, system) in [
        (vec![], true),
        (vec![file("junk")], true),
        (vec![from("empty")], false),
        (vec![from("other")], false),
        (vec![from("gone")], false),
        (vec![from("junk")], false),
        (vec!["--ca-directory=".into()], false),
        (vec![file("junk"), from("empty")], false),
    ] {
        let given = args.iter().map(OsString::from);
        let given = given.chain(["-q", "https://a.test/"].map(OsString::from));
        let (opt, _) = Options::parse(given).unwrap();
        assert_eq!(opt.security.authorities(&opt).is_none(), system, "{args:?}");
    }
}

#[test]
fn runs_at_the_same_time_share_the_hsts_file() {
    let place = Place::new("shared");
    let name = place.path("known");
    let row = |host: &str| format!("{host}\t0\t0\t{}\t1000\n", now());
    place.put("known", &row("old.test"));
    let runs = 24;
    let start = std::sync::Barrier::new(runs);
    std::thread::scope(|scope| {
        for run in 0..runs {
            let (name, start) = (&name, &start);
            scope.spawn(move || {
                let args = [&*format!("--hsts-file={name}"), "http://a.test/"];
                let (opt, _) = Options::parse(args.map(OsString::from).into_iter()).unwrap();
                opt.open_hsts();
                start.wait();
                // The first run hears that a host wants no TLS any more.
                let (host, age) = match run {
                    0 => ("old".into(), 0),
                    _ => (format!("h{run}"), 1000),
                };
                let field = format!("Strict-Transport-Security: max-age={age}\r\n");
                let reply = status("200 OK", &field);
                let reply =
                    bu_http::Response::read_raw(&mut reply.as_bytes(), false, &mut Vec::new());
                let url = Url::parse(format!("https://{host}.test/").as_bytes()).unwrap();
                opt.learn(&url, &reply.unwrap());
                opt.save_hsts();
            });
        }
    });
    let text = place.read("known");
    let hosts = text.lines().filter(|row| !row.starts_with('#'));
    let mut hosts: Vec<_> = hosts.map(|row| row.split('\t').next().unwrap()).collect();
    hosts.sort();
    let mut want: Vec<_> = (1..runs).map(|run| format!("h{run}.test")).collect();
    want.sort();
    assert_eq!(hosts, want);
    assert_eq!(place.names(), ["known"]);
}

#[test]
fn a_silent_address_does_not_hold_up_a_download() {
    // Fill the queue of a listener that never accepts, so that further
    // attempts to connect get no answer.
    let quiet = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let silent = quiet.local_addr().unwrap();
    let mut held = Vec::new();
    let full = |address| TcpStream::connect_timeout(&address, Duration::from_millis(200));
    while let Ok(stream) = full(silent) {
        held.push(stream);
        assert!(held.len() < 10_000);
    }
    let open = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let good = open.local_addr().unwrap();
    let args = ["-q", "-T20", "http://a.test/"].map(OsString::from);
    let (opt, _) = Options::parse(args.into_iter()).unwrap();
    let start = Instant::now();
    assert_eq!(opt.reach(b"a.test", &[silent, good]).unwrap().1, good);
    assert!(start.elapsed() < Duration::from_secs(10));
}

/// A server or a proxy that logs connections in with NTLM. What comes is the
/// number of each request's connection, its target, and the type of its
/// message, which is 0 without one.
fn guarded() -> (String, Arc<Mutex<Vec<(usize, String, u8)>>>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let origin = listener.local_addr().unwrap().to_string();
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    std::thread::spawn(move || {
        for (number, stream) in listener.incoming().enumerate() {
            let seen = seen.clone();
            std::thread::spawn(move || {
                let mut stream = stream.unwrap();
                let mut input = BufReader::new(stream.try_clone().unwrap());
                let mut known = false;
                loop {
                    let mut text = String::new();
                    while !text.ends_with("\r\n\r\n") {
                        if input.read_line(&mut text).unwrap_or(0) == 0 {
                            return;
                        }
                    }
                    let target = text.split(' ').nth(1).unwrap().to_owned();
                    let token = text.split_once("Authorization: NTLM ").map(|(_, end)| {
                        let token = end.lines().next().unwrap();
                        auth::unbase64(token.as_bytes()).unwrap()
                    });
                    let kind = token.map_or(0, |token| token[8]);
                    seen.lock().unwrap().push((number, target, kind));
                    known |= kind == 3;
                    let mut challenge = b"NTLMSSP\0\x02\0\0\0".to_vec();
                    challenge.extend([0; 8]);
                    challenge.extend([2, 2, 8, 0]);
                    challenge.extend([7; 16]);
                    let token = match kind {
                        1 => String::from_utf8(auth::base64(&challenge)).unwrap(),
                        _ => String::new(),
                    };
                    // The answer has to follow a long challenge on its connection.
                    let body = "no".repeat(if kind == 1 { 40_000 } else { 1 });
                    let reply = match known {
                        true => "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nin".into(),
                        false => format!(
                            "HTTP/1.1 401 No\r\nWWW-Authenticate: Basic realm=r\r\n\
                             WWW-Authenticate: NTLM {token}\r\nContent-Length: {}\r\n\r\n{body}",
                            body.len()
                        ),
                    };
                    stream.write_all(reply.as_bytes()).unwrap();
                }
            });
        }
    });
    (origin, log)
}

#[test]
fn a_connection_that_ntlm_logged_in_serves_its_user_alone() {
    let place = Place::new("ntlm");
    let dir = format!("-P{}", place.path(""));
    let run = |args: &[&str], log: &Mutex<Vec<(usize, String, u8)>>| {
        assert_eq!(wget(&[&["-qt1", "-T4", &dir], args].concat()), 0);
        let mut log = log.lock().unwrap();
        let seen = log.iter().map(|(line, target, kind)| {
            let name = target.trim_start_matches("http://");
            format!("{line} {name} {kind}")
        });
        let seen: Vec<_> = seen.collect();
        log.clear();
        seen
    };
    let (origin, log) = guarded();
    let [a, b] = ["a", "b"].map(|name| format!("http://{origin}/{name}"));
    let login = ["--user=u", "--password=p"];
    // The user goes on with it, and an answer needs it also without -c.
    let seen = run(&[&login[..], &[&a, &b]].concat(), &log);
    assert_eq!(seen, ["0 /a 0", "0 /a 1", "0 /a 3", "0 /b 0"]);
    let single = ["--no-http-keep-alive", &a, &b];
    let seen = run(&[&login[..], &single].concat(), &log);
    let want = ["1 /a 0", "2 /a 1", "2 /a 3", "3 /b 0", "4 /b 1", "4 /b 3"];
    assert_eq!(seen, want);
    // Another user of the same server starts over.
    let other = b.replace("//", "//v:q@");
    let seen = run(&[&login[..], &[&a, &other]].concat(), &log);
    let want = ["5 /a 0", "5 /a 1", "5 /a 3", "6 /b 0", "6 /b 1", "6 /b 3"];
    assert_eq!(seen, want);
    // So does the same user for another server behind the same proxy.
    let (proxy, log) = guarded();
    let proxy = format!("-ehttp_proxy=http://{proxy}/");
    let urls = [&*proxy, "http://one.test/a", "http://two.test/b"];
    let seen = run(&[&login[..], &urls].concat(), &log);
    let [one, two] = ["one.test/a", "two.test/b"];
    let one = [0, 1, 3].map(|kind| format!("0 {one} {kind}"));
    let two = [0, 1, 3].map(|kind| format!("1 {two} {kind}"));
    assert_eq!(seen, [one, two].concat());
}
