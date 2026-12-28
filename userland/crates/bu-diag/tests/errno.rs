//! Provoke errors on the host filesystem without assuming Linux's numbering.
use bu_diag::file_error;
use std::{fs, io, os::unix::fs::symlink};

#[test]
fn path_failures() -> io::Result<()> {
    let dir = std::env::temp_dir().join(format!("bu-diag-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let link = dir.join("loop");
    symlink("loop", &link)?;
    let cycle = fs::metadata(link).unwrap_err();
    let nonempty = fs::remove_dir(&dir).unwrap_err();
    let long = fs::metadata(dir.join("x".repeat(4096))).unwrap_err();
    fs::remove_dir_all(dir)?;
    assert_eq!(file_error(&cycle), "Too many levels of symbolic links");
    assert_eq!(file_error(&nonempty), "Directory not empty");
    assert_eq!(file_error(&long), "File name too long");
    Ok(())
}

#[test]
fn kind_and_custom_message() {
    use io::ErrorKind::DirectoryNotEmpty;
    assert_eq!(file_error(&DirectoryNotEmpty.into()), "Directory not empty");
    let custom = io::Error::new(DirectoryNotEmpty, "cannot replace destination");
    assert_eq!(file_error(&custom), "cannot replace destination");
}

#[cfg(target_os = "macos")]
#[test]
fn unrelated_socket_errors() {
    // EINPROGRESS, EDESTADDRREQ, and EMSGSIZE have the words of intro(2), not
    // those that Linux has for the same numbers, and no number.
    for (n, words) in [
        (36, "Operation now in progress"),
        (39, "Destination address required"),
        (40, "Message too long"),
    ] {
        assert_eq!(file_error(&io::Error::from_raw_os_error(n)), words);
    }
}

#[test]
fn a_failed_write_is_no_success() {
    use std::{io::Write, process::ExitCode};
    struct Full;
    impl Write for Full {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::StorageFull.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut full = bu_diag::Output::new(Full);
    assert!(full.write_all(b"four").is_err());
    assert!(full.flush().is_ok());
    assert_eq!(full.finish("test", 0, 5), ExitCode::from(5));

    // A buffer is written at the end, and another failure keeps its own status.
    let buffered = |status, room: &mut [u8]| {
        let mut out = bu_diag::Output::new(io::BufWriter::new(room));
        out.write_all(b"four").unwrap();
        out.finish("test", status, 5)
    };
    assert_eq!(buffered(0, &mut [0; 3]), ExitCode::from(5));
    assert_eq!(buffered(2, &mut [0; 3]), ExitCode::from(2));
    assert_eq!(buffered(0, &mut [0; 4]), ExitCode::SUCCESS);
}
