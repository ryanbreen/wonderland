//! Sessions with a server that says what a test wants.
#![forbid(unsafe_code)]
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// A folder for one test.
struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Self {
        let name = format!("ftp-{name}-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn names(&self) -> Vec<String> {
        let entries = fs::read_dir(&self.0).unwrap();
        let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        let mut names: Vec<_> = names.collect();
        names.sort();
        names
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Run ftp with `input` in a folder. `data` has the transfers: a command, its
/// bytes, and the reply at its end. The results are the transfers and deletions
/// that the server was asked for, and the error output.
fn session(folder: &Path, input: &str, data: &[(&str, &str, &str)]) -> (Vec<String>, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ftp"))
        .args(["-n", "-p", "-i", "127.0.0.1", &port.to_string()])
        .current_dir(folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    drop(stdin);

    let (stream, _) = listener.accept().unwrap();
    let mut out = stream.try_clone().unwrap();
    let mut asked = Vec::new();
    let mut waiting = None;
    let mut place = "/srv/\"a\"";
    out.write_all(b"220 ready\r\n").unwrap();
    for line in BufReader::new(stream).lines().map_while(Result::ok) {
        let verb = line.split(' ').next().unwrap();
        if matches!(verb, "NLST" | "RETR" | "DELE") {
            asked.push(line.clone());
        }
        let reply = match verb {
            "SYST" => "215 UNIX Type: L8".to_string(),
            "PASV" => {
                let data = TcpListener::bind("127.0.0.1:0").unwrap();
                let [high, low] = data.local_addr().unwrap().port().to_be_bytes();
                waiting = Some(data);
                format!("227 there (127,0,0,1,{high},{low})")
            }
            "REST" => "350 go on".to_string(),
            "PWD" => format!("257 \"{}\" is here", place.replace('"', "\"\"")),
            "CWD" => {
                let homes = [
                    ("CWD ~", "/home/me"),
                    ("CWD ~root", "/"),
                    ("CWD ~gone", "/gone"),
                    ("CWD /srv/\"a\"", "/srv/\"a\""),
                ];
                let known = homes.iter().filter(|_| place != "/gone");
                match known.into_iter().find(|(command, _)| *command == line) {
                    Some((_, home)) => {
                        place = home;
                        "250 done".to_string()
                    }
                    None => "550 no such directory".to_string(),
                }
            }
            "NLST" | "RETR" => match data.iter().find(|(command, ..)| *command == line) {
                Some((_, bytes, end)) => {
                    out.write_all(b"150 here it comes\r\n").unwrap();
                    let (mut data, _) = waiting.take().unwrap().accept().unwrap();
                    data.write_all(bytes.as_bytes()).unwrap();
                    end.to_string()
                }
                None => "550 no such file".to_string(),
            },
            _ => "200 done".to_string(),
        };
        out.write_all(format!("{reply}\r\n").as_bytes()).unwrap();
    }
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    (asked, String::from_utf8(result.stderr).unwrap())
}

#[test]
fn mdelete_deletes_no_file_that_it_is_not_certain_of() {
    let folder = Folder::new("mdelete");
    // The server leaves the directory out of the names.
    let lists = [
        ("NLST archive", "ARCHIVE\r\n", "226 done"),
        ("NLST old", "OLD\r\nreport\r\n", "226 done"),
        ("NLST *.txt", "a.txt\r\nB.TXT\r\n", "226 done"),
        ("NLST {old,backup}/", "backup\r\nold/a\r\n", "226 done"),
        ("NLST old/*.c", "a.c\r\nb.txt\r\n", "226 done"),
    ];
    let input = "mdelete archive\nmdelete old\nmdelete *.txt\nmdelete {old,backup}/\n\
                 mdelete old/*.c\n";
    let (asked, err) = session(&folder.0, input, &lists);
    let wanted = [
        "NLST archive",
        "NLST old",
        "DELE old/OLD",
        "DELE old/report",
        "NLST *.txt",
        "DELE a.txt",
        "NLST {old,backup}/",
        "DELE old/a",
        "NLST old/*.c",
        "DELE old/a.c",
    ];
    assert_eq!(asked, wanted);
    let why = "not certain which file this is, so none is deleted";
    let not = "not a name that";
    assert_eq!(
        err,
        format!(
            "ftp: ARCHIVE: {why}\nftp: B.TXT: {why}\n\
             ftp: backup: {not} {{old,backup}}/ stands for\n\
             ftp: b.txt: {not} old/*.c stands for\n"
        )
    );
}

#[test]
fn mget_takes_each_name_that_braces_give() {
    let folder = Folder::new("mget");
    let files = [
        ("NLST {one,two}.txt", "one.txt\r\ntwo.txt\r\n", "226 done"),
        ("RETR one.txt", "1", "226 done"),
        ("RETR two.txt", "2", "226 done"),
    ];
    let (_, err) = session(&folder.0, "mget {one,two}.txt\n", &files);
    assert_eq!(err, "");
    assert_eq!(folder.names(), ["one.txt", "two.txt"]);
    assert_eq!(fs::read(folder.0.join("two.txt")).unwrap(), b"2");
}

// A server names the files of a home by their whole paths.
#[test]
fn patterns_in_a_home_find_its_files() {
    let folder = Folder::new("home");
    let files = [
        (
            "NLST ~/*.txt",
            "/home/me/a.txt\r\n/etc/b.txt\r\n",
            "226 done",
        ),
        ("RETR /home/me/a.txt", "1", "226 done"),
        ("NLST ~/z*", "/home/me/z1\r\n/home/me/z/2\r\n", "226 done"),
        ("NLST ~you/*", "/home/you/c\r\n", "226 done"),
        ("NLST x", "x\r\n", "226 done"),
    ];
    let input = "mget ~/*.txt\nmdelete ~/z*\nmget ~you/*\nmdelete x\n";
    let (asked, err) = session(&folder.0, input, &files);
    let wanted = [
        "NLST ~/*.txt",
        "RETR /home/me/a.txt",
        "NLST ~/z*",
        "DELE /home/me/z1",
        "NLST ~you/*",
        "NLST x",
        "DELE x",
    ];
    assert_eq!(asked, wanted);
    let not = "not a name that";
    assert_eq!(
        err,
        format!(
            "ftp: /etc/b.txt: {not} ~/*.txt stands for\nftp: /home/me/z/2: {not} ~/z* stands for\n\
             ftp: /home/you/c: {not} ~you/* stands for\n"
        )
    );
    assert_eq!(folder.names(), ["a.txt"]);
}

#[test]
fn a_home_can_be_the_root() {
    let folder = Folder::new("root");
    let files = [
        ("NLST ~root/*.txt", "/a.txt\r\n//b.txt\r\n", "226 done"),
        ("NLST ~root", "/c\r\n", "226 done"),
        ("RETR /a.txt", "1", "226 done"),
        ("RETR //b.txt", "2", "226 done"),
        ("RETR /c", "3", "226 done"),
    ];
    let (_, err) = session(&folder.0, "mget ~root/*.txt ~root\n", &files);
    assert_eq!(err, "");
    assert_eq!(folder.names(), ["a.txt", "b.txt", "c"]);
}

// A relative name would mean a file of the home from then on, also in the next command.
#[test]
fn without_a_way_back_from_a_home_nothing_is_deleted() {
    let folder = Folder::new("gone");
    let lists = [
        ("NLST *.tmp", "a.tmp\r\n", "226 done"),
        ("NLST ~gone/*", "/gone/b\r\n", "226 done"),
    ];
    let input = "mdelete *.tmp ~gone/*\ndelete a.tmp\n";
    let (asked, err) = session(&folder.0, input, &lists);
    assert_eq!(asked, ["NLST *.tmp", "NLST ~gone/*"]);
    let why = "cannot go back to /srv/\\\"a\\\" on the server, so the connection ends";
    assert_eq!(err, format!("ftp: {why}\n"));
}

#[test]
fn only_a_typed_name_is_a_command() {
    let folder = Folder::new("names");
    let files = [
        ("RETR dir/|touch ran", "1", "226 done"),
        ("RETR |touch ran", "2", "226 done"),
        ("RETR D/|TOUCH RAN", "3", "226 done"),
        ("RETR -", "4", "226 done"),
        ("RETR typed", "5", "226 done"),
    ];
    let input = "nmap dir/$1 $1\nget \"dir/|touch ran\"\n\
                 nmap\nget \"|touch ran\"\n\
                 case\nntrans d/\nget \"D/|TOUCH RAN\"\nntrans\n\
                 get -\n\
                 runique\nget \"|touch ran\"\nrunique\n\
                 get typed \"|cat > typed\"\n";
    let (_, err) = session(&folder.0, input, &files);
    assert_eq!(err, "");
    assert_eq!(folder.names(), ["-", "typed", "|touch ran", "|touch ran.1"]);
    assert_eq!(fs::read(folder.0.join("|touch ran")).unwrap(), b"3");
}

#[test]
fn a_restart_cuts_the_file_only_at_a_complete_end() {
    let folder = Folder::new("restart");
    let file = folder.0.join("file");
    for (bytes, end, wanted) in [
        ("", "426 broken", "0123456789"),
        ("ab", "426 broken", "01ab456789"),
        ("ab", "226 done", "01ab"),
    ] {
        fs::write(&file, "0123456789").unwrap();
        session(
            &folder.0,
            "restart 2\nget file\n",
            &[("RETR file", bytes, end)],
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), wanted, "{bytes} {end}");
    }
}
