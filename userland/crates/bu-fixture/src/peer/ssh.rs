//! The SSH server of curl's cases, with SFTP and scp. Its files last for one case.
use bu_ssh::{
    fixture::{known_key, serve, Node, Site},
    key, Kind,
};
use std::{
    io,
    net::{TcpListener, TcpStream},
    sync::Arc,
    thread,
};

/// The public halves of the keys in the fixture service-ssh.json, which let the user in.
const LETS: [&str; 2] = [
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIBLb16vz7POurHyf5kinH+35oem3s40LHyVtmjGvetDp",
    "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAAAgQC/MlYeSTTC5gXL2bQVEhG/dkUhKrcaX2qhgKscaRW7\
     hPxBA5bdkd/DQJA42RUtHY5iAaSAP/2BuHs6bZRC2Ngnt/ymVrUQoC2UTChGfN2cJx9bEG4114hHMVtv\
     Ja5mN88fYSbnhd9GCJsSJh81yI4tRtTPYxbfC7RrquKWiPrkfQ==",
];

fn site(id: &str) -> Site {
    let kinds = [Kind::Ed25519, Kind::P256];
    let mut site = Site::new(kinds.into_iter().filter_map(known_key).collect());
    let lines = LETS.into_iter();
    site.lets = lines
        .filter_map(|line| key::line(line.as_bytes()))
        .collect();
    if id.starts_with("sftp-asked") {
        site.methods = "keyboard-interactive";
    }
    site.paths = !id.starts_with("sftp-pathless");
    site.handles = !id.starts_with("sftp-handleless");
    site.sizes = !id.starts_with("sftp-sizeless");
    let numbers: String = (0..20_000).map(|n| format!("{n}\n")).collect();
    for (path, node, mode) in [
        ("etc", Node::Dir, 0o755),
        ("etc/motd", Node::File(b"outside\n".to_vec()), 0o644),
        ("home/user/a.txt", Node::File(b"hello\n".to_vec()), 0o600),
        ("home/user/big", Node::File(numbers.into_bytes()), 0o644),
        ("home/user/dangling", Node::Link(b"nowhere".to_vec()), 0o777),
        ("home/user/dir", Node::Dir, 0o755),
        (
            "home/user/dir/b.txt",
            Node::File(b"one\ntwo\n".to_vec()),
            0o644,
        ),
        ("home/user/empty", Node::File(Vec::new()), 0o644),
        (
            "home/user/it's a file",
            Node::File(b"space\n".to_vec()),
            0o644,
        ),
        ("home/user/link", Node::Link(b"a.txt".to_vec()), 0o777),
        ("home/user/locked", Node::File(b"no\n".to_vec()), 0o000),
    ] {
        site.put(path.as_bytes(), node, mode);
    }
    site
}

/// Serve the connections of a case at once, until one ends before it says anything.
pub(super) fn sessions(listener: &TcpListener, id: &str) -> io::Result<()> {
    let site = Arc::new(site(id));
    let mut workers = Vec::new();
    loop {
        let (stream, _) = listener.accept()?;
        stream.set_read_timeout(Some(super::TIME))?;
        stream.set_write_timeout(Some(super::TIME))?;
        if !matches!(stream.peek(&mut [0]), Ok(1..)) {
            break;
        }
        let site = site.clone();
        workers.push(thread::spawn(move || session(stream, &site)));
    }
    for worker in workers {
        worker
            .join()
            .map_err(|_| io::Error::other("fixture panicked"))??;
    }
    Ok(())
}
fn session(stream: TcpStream, site: &Site) -> io::Result<()> {
    use io::ErrorKind::{BrokenPipe, ConnectionReset, NotConnected};
    match serve(stream, site) {
        // A client that trusts no one, or has what it needs, can leave at any time.
        Err(bu_ssh::Error::Io(error))
            if matches!(error.kind(), BrokenPipe | ConnectionReset | NotConnected) =>
        {
            Ok(())
        }
        result => result.map_err(|error| io::Error::other(error.to_string())),
    }
}
