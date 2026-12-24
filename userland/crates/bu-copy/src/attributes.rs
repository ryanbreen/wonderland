//! Owner, permissions, extended attributes, and times of a finished copy.
use super::*;

fn reserved(name: &[u8], error: &io::Error) -> bool {
    todo!()
}

impl Engine {
    pub(super) fn attributes(&self, src: &Path, dst: &Path, m: &Metadata) -> io::Result<()> {
        todo!()
    }

    fn permissions(&self, src: &Path, dst: &Path, m: &Metadata, bits: u32) -> io::Result<()> {
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A system refuses only its own attributes without harm to a move.
    #[test]
    fn a_refusal_is_harmless_for_reserved_names_only() {
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        let full = io::Error::from(io::ErrorKind::StorageFull);
        let (own, others): (&[&str], &[&str]) = if cfg!(target_os = "macos") {
            (
                &["com.apple.rootless", "com.apple.macl"],
                &[
                    "com.example.note",
                    "com.apple.FinderInfo",
                    "com.apple.metadata:kMDItemComment",
                    "security.x",
                ],
            )
        } else if cfg!(target_os = "freebsd") {
            (&[], &["user.x"])
        } else {
            (
                &["security.capability"],
                &["user.x", "trusted.x", "com.apple.macl"],
            )
        };
        for name in own {
            assert!(reserved(name.as_bytes(), &denied), "{name}");
            assert!(!reserved(name.as_bytes(), &full), "{name}");
        }
        for name in others {
            assert!(!reserved(name.as_bytes(), &denied), "{name}");
        }
    }
}
