//! The journal, which has every message with the process that sent it. journalctl(1) reads it.
use crate::output::Message;
use bu_journal::{parts, record::Record, Writer};
use bu_service::Owners;
use std::path::{Path, PathBuf};

pub struct Journal {
    folder: PathBuf,
    writer: Writer,
    owners: Owners,
    /// The last message could not be written.
    failed: bool,
}

impl Journal {
    /// A journal in this folder.
    pub fn new(folder: &Path, sync: bool) -> Self {
        let boot = bu_journal::record::boot(Path::new("/"));
        Self {
            folder: folder.into(),
            writer: Writer::new(folder, boot, sync),
            owners: Owners::new(Path::new("/")),
            failed: false,
        }
    }

    /// Begin a new file with the next message.
    pub fn rotate(&mut self) {
        self.writer.rotate();
    }

    /// Write a message. The first error after a message that could be written is told.
    pub fn keep(&mut self, message: &Message) -> Option<String> {
        let (tag, tag_pid, text) = parts(&message.body);
        let sender = message.sender;
        let service = sender.and_then(|sender| self.owners.of(sender.pid, sender.uid));
        let result = self.writer.put(Record {
            priority: Some(message.priority),
            pid: sender.map(|sender| sender.pid),
            uid: sender.map(|sender| sender.uid),
            service: service.as_deref(),
            host: &message.host,
            tag,
            tag_pid,
            text,
            ..Record::default()
        });
        let before = std::mem::replace(&mut self.failed, result.is_err());
        let error = result.err().filter(|_| !before)?;
        let why = bu_sys::errno::reason(&error);
        Some(format!(
            "{}: {why}; messages are missing in the journal",
            self.folder.display()
        ))
    }
}
