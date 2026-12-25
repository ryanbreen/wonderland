//! The authorities of the system: the file that holds them all, or if it has none
//! every file of its directory, with one or more of them in DER or PEM (RFC 7468
//! section 5). Follow ordinary links to certificates, but never open a device or
//! pipe as an anchor.
use bu_cipher::pem::blocks;
use std::fs;
#[cfg(any(test, not(target_os = "macos")))]
use std::io;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;

/// Read the certificates of a file. With `only`, those of servers are left out.
pub(crate) fn import(input: &[u8], only: bool, anchors: &mut Vec<Vec<u8>>) {
    let mut insert = |raw: Vec<u8>| {
        if anchors.len() < 2048
            && super::Certificate::parse(&raw).is_some_and(|c| c.ca || !only)
            && !anchors.contains(&raw)
        {
            anchors.push(raw);
        }
    };
    if input.first() == Some(&48) {
        let mut der = super::Der(input);
        while !der.0.is_empty() {
            let start = der.0;
            if der.seq().is_none() {
                break;
            }
            insert(start[..start.len() - der.0.len()].to_vec());
        }
        return;
    }
    for (label, raw) in blocks(input) {
        if let Some(raw) = raw.filter(|_| label == b"CERTIFICATE") {
            insert(raw);
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn anchors() -> io::Result<Vec<Vec<u8>>> {
    let directory = std::path::Path::new("/etc/ssl/certs");
    let mut roots = Vec::new();
    if let Ok(text) = fs::read(directory.join("ca-certificates.crt")) {
        import(&text, true, &mut roots);
        if !roots.is_empty() {
            return Ok(roots);
        }
    }
    let result = load(directory);
    #[cfg(target_os = "breenix")]
    if result.is_err() && !directory.try_exists()? {
        let mut roots = Vec::new();
        import(
            include_bytes!("../../../../../libs/libbreenix/src/x509/ca-certificates.der"),
            true,
            &mut roots,
        );
        if !roots.is_empty() {
            return Ok(roots);
        }
    }
    result
}

/// Read the files of a directory that have a fitting name.
pub(crate) fn collect(
    directory: &std::path::Path,
    only: bool,
    roots: &mut Vec<Vec<u8>>,
    fits: impl Fn(&[u8]) -> bool,
) {
    let mut budget = 8 * 1024 * 1024;
    if let Ok(entries) = fs::read_dir(directory) {
        for entry in entries.take(4096).flatten() {
            let path = entry.path();
            if !fits(entry.file_name().as_bytes()) || !path.is_file() {
                continue;
            }
            let Ok(file) = fs::File::open(path) else {
                continue;
            };
            let mut raw = Vec::new();
            let read = file.take(budget).read_to_end(&mut raw);
            budget -= raw.len() as u64;
            if read.is_ok() {
                import(&raw, only, roots);
            }
            if budget == 0 {
                break;
            }
        }
    }
}
#[cfg(any(test, not(target_os = "macos")))]
fn load(directory: &std::path::Path) -> io::Result<Vec<Vec<u8>>> {
    let mut roots = Vec::new();
    collect(directory, true, &mut roots, |_| true);
    if roots.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "no usable trust anchors in /etc/ssl/certs",
        ));
    }
    Ok(roots)
}

#[test]
fn empty_store_explains_refusal() {
    let path = std::env::temp_dir().join(format!("bu-tls-empty-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let result = load(&path);
    fs::remove_dir(path).unwrap();
    assert_eq!(
        result.unwrap_err().to_string(),
        "no usable trust anchors in /etc/ssl/certs"
    );
}

/// tests/data/generate.sh made these: an RSA, a P-256, and a P-384 authority,
/// and a certificate that is not an authority, which must not become an anchor.
#[test]
fn made_anchors() {
    let mut roots = Vec::new();
    import(
        include_bytes!("../../tests/data/anchors.der"),
        true,
        &mut roots,
    );
    let count = |size| {
        roots
            .iter()
            .filter_map(|der| super::Certificate::parse(der))
            .filter(|root| matches!(root.key, super::Key::Ec(_, key) if key.len() == size))
            .count()
    };
    assert_eq!((roots.len(), count(65), count(97)), (3, 1, 1));
}
