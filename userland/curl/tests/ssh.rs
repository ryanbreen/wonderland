//! Keys that a passphrase locks, and a server of SFTP that tells the size of a path, but not of an open file, while
//! another client puts a file in the place of the open one. No part may go missing
//! without a word. The original leaves parts out here, so the safe results are
//! written by hand.
use bu_ssh::{
    fixture::{known_key, serve, Node, Site},
    Kind,
};
use std::{
    net::{Ipv4Addr, TcpListener},
    process::{Command, Stdio},
    sync::Arc,
    thread,
};

const OLD: &[u8] = b"hello\n";

/// A server whose file `a` gives way to `swap` as soon as it is open.
fn site(swap: Option<&[u8]>) -> (Arc<Site>, String) {
    let mut site = Site::new(vec![known_key(Kind::Ed25519).unwrap()]);
    site.handles = false;
    *site.swap.lock().unwrap() = swap.map(<[u8]>::to_vec);
    reach(site)
}
fn reach(site: Site) -> (Arc<Site>, String) {
    site.put(b"home/user/a", Node::File(OLD.to_vec()), 0o644);
    let site = Arc::new(site);
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let own = site.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            // A client can leave at any time.
            let _ = serve(stream.unwrap(), &own);
        }
    });
    (site, format!("sftp://user:secret@127.0.0.1:{port}/~/a"))
}
/// Transfer with a local file. The result is the status, what the file holds then, and
/// what went to standard output.
fn curl(name: &str, local: &[u8], args: &[&str]) -> (Option<i32>, Vec<u8>, Vec<u8>) {
    let dir = std::env::temp_dir().join(format!("curl-ssh-{name}-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("f"), local).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_curl"))
        .args(["-q", "-sS", "-k", "-m", "8"])
        .args(args)
        .env_clear()
        .current_dir(&dir)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let after = std::fs::read(dir.join("f")).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    (out.status.code(), after, out.stdout)
}
fn held(site: &Site, path: &[u8]) -> Vec<u8> {
    match site.disk().get(path).map(|item| &item.node) {
        Some(Node::File(bytes)) => bytes.clone(),
        _ => b"(absent)".to_vec(),
    }
}

#[test]
fn an_upload_goes_on_only_where_the_open_file_ends() {
    let local = b"0123456789";
    let (server, url) = site(Some(b"a longer one\n"));
    let args = ["-C", "-", "-T", "f", &url];
    assert_eq!(curl("swapped", local, &args).0, Some(79));
    // The fixture keeps the open file under this name.
    assert_eq!(held(&server, b"home/user/a\0"), OLD);
    assert_eq!(held(&server, b"home/user/a"), b"a longer one\n");
    let (server, url) = site(None);
    let args = ["-C", "-", "-T", "f", &url];
    assert_eq!(curl("still", local, &args).0, Some(0));
    assert_eq!(held(&server, b"home/user/a"), b"hello\n6789");
}

/// The answer about an open file has other things, but no size.
#[test]
fn an_upload_goes_on_without_the_size_of_the_open_file() {
    let mut server = Site::new(vec![known_key(Kind::Ed25519).unwrap()]);
    server.open_sizes = false;
    let (server, url) = reach(server);
    let args = ["-C", "-", "-T", "f", &url];
    assert_eq!(curl("sizeless", b"0123456789", &args).0, Some(0));
    assert_eq!(held(&server, b"home/user/a"), b"hello\n6789");
}

#[test]
fn a_download_ends_where_the_open_file_does() {
    for (local, swap) in [(&b"hell"[..], &b"less"[..]), (b"he", b"less"), (OLD, OLD)] {
        let (_, url) = site(Some(swap));
        let done = curl("resumed", local, &["-C", "-", "-o", "f", &url]);
        assert_eq!(done, (Some(0), OLD.to_vec(), Vec::new()));
    }
    // The file at the path can end in front of the place, and so can the open one.
    for (from, want) in [("4", (Some(0), &b"o\n"[..])), ("7", (Some(36), b""))] {
        let (_, url) = site(Some(b"abc"));
        let (status, _, out) = curl("beyond", b"", &["-C", from, &url]);
        assert_eq!((status, &out[..]), want, "{from}");
    }
    // A server that cannot read the file has not said where it ends.
    let mut server = Site::new(vec![known_key(Kind::Ed25519).unwrap()]);
    (server.handles, server.reads) = (false, false);
    let (_, url) = reach(server);
    assert_eq!(curl("unread", b"", &["-r", "-2", &url]).0, Some(79));
    for (part, swap, want) in [
        ("0-5", &b"less"[..], (Some(0), OLD)),
        ("4-", b"less", (Some(0), b"o\n")),
        ("1-2", b"less", (Some(0), b"el")),
        ("-2", b"others", (Some(0), b"o\n")),
        ("-2", b"less", (Some(33), b"")),
        ("-2", b"a longer one\n", (Some(33), b"")),
    ] {
        let (_, url) = site(Some(swap));
        let (status, _, out) = curl("part", b"", &["-r", part, &url]);
        assert_eq!((status, &out[..]), want, "{part}");
    }
}

/// A file of ssh-keygen, whose key needs a program that no computer has to have. The one here gives
/// what bcrypt-pbkdf does for the passphrase `open sesame`, whatever it is asked.
#[test]
fn a_key_in_the_format_of_openssh_opens_with_its_passphrase() {
    let all = include_str!("../../crates/bu-ssh/tests/data/sealed.txt");
    let own = all
        .split("\n\n")
        .find_map(|one| one.trim_start().strip_prefix("aes256-ctr "));
    let (made, text) = own.unwrap().split_once('\n').unwrap();
    let file = bu_ssh::file::File::new(text.as_bytes().to_vec());
    assert!(file.key().is_err());
    let mut site = Site::new(vec![known_key(Kind::Ed25519).unwrap()]);
    site.methods = "publickey";
    site.lets = vec![bu_ssh::file::half(text.as_bytes()).unwrap().0];
    let (_site, url) = reach(site);

    let dir = std::env::temp_dir().join(format!("curl-ssh-sealed-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let dir = std::fs::canonicalize(&dir).unwrap();
    std::fs::write(dir.join("key"), text).unwrap();
    let bytes: String = (0..made.len())
        .step_by(2)
        .map(|at| {
            format!(
                "\\{:03o}",
                u8::from_str_radix(&made[at..at + 2], 16).unwrap()
            )
        })
        .collect();
    let program = dir.join("bcrypt-pbkdf");
    std::fs::write(&program, format!("#!/bin/sh\nprintf '{bytes}'\n")).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode;
    std::fs::set_permissions(&dir, mode(0o755)).unwrap();
    std::fs::set_permissions(&program, mode(0o755)).unwrap();
    let login = |args: &[&str], path: &std::path::Path| {
        let out = Command::new(env!("CARGO_BIN_EXE_curl"))
            .args(["-q", "-sS", "-k", "-m", "8", "--key", "key"])
            .args(args)
            .arg(&url)
            .env_clear()
            .env("PATH", path)
            .current_dir(&dir)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let said = String::from_utf8(out.stderr).unwrap();
        (out.status.code(), out.stdout, said)
    };
    let open = login(&["--pass", "open sesame"], &dir);
    assert_eq!(open, (Some(0), OLD.to_vec(), String::new()));
    let without = login(&[], &dir);
    assert_eq!(
        without,
        (Some(67), Vec::new(), "curl: (67) Login denied\n".into())
    );
    let (status, _, said) = login(&["--pass", "open sesame"], "/nowhere".as_ref());
    assert_eq!(status, Some(67));
    assert!(said.contains("needs the program bcrypt-pbkdf"), "{said}");
    std::fs::remove_dir_all(&dir).unwrap();
}
