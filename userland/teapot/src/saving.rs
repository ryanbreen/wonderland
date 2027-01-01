//! proxy_store and those like it: the answer of another server becomes a file. That has another name
//! until all of the answer is here, and no part of one ever gets its place.
use crate::{
    conf::{Level, Onward, Stored},
    dav::{dress, public, Names, New},
    log::{cause, failure, shown},
    proxy::Head,
    serve::Exchange,
    spool::{new_file, Held, Writer, UNDONE},
};
use std::{fs::File, io, time::SystemTime};

/// An answer on its way into a file.
pub struct Saving {
    /// Where it goes, and what it has there.
    file: Vec<u8>,
    mode: u32,
    time: Option<SystemTime>,
    /// The name that it has until then.
    name: Held,
    writer: Writer,
}

impl Exchange {
    /// The file that an answer goes to. It is in the folder that the configuration names, however the
    /// client spells the request.
    fn stored_file(&mut self, stored: &Stored) -> Option<Vec<u8>> {
        let (file, leads_out) = match stored {
            Stored::Nowhere => return None,
            Stored::Here => {
                let path = self.path.clone();
                let file = self.file_path(&path);
                let leads_out = self.is_outside(&file, &path);
                (file, leads_out)
            }
            Stored::At(value) => {
                let file = self.expand(value);
                let leads_out = self.leads_out(&file, value, b"");
                (file, leads_out)
            }
        };
        if leads_out {
            self.log_outside(&file);
            return None;
        }
        public(self, &file).is_ok().then_some(file)
    }
}
impl Saving {
    /// Begin to keep an answer, if it is one to keep.
    pub fn new(x: &mut Exchange, onward: &Onward, head: &Head) -> Option<Self> {
        if head.status != 200 || !onward.has_store() {
            return None;
        }
        let file = x.stored_file(&onward.store)?;
        let folder = &onward.temp_path.0;
        let names = x.config.memory.names.clone();
        let (new, name) = match new_file(&[folder, &b"/"[..], UNDONE].concat(), Some(&names)) {
            Ok(new) => new,
            Err(error) => {
                x.log(Level::Crit, &failure("open()", folder, &error));
                return None;
            }
        };
        Some(Self {
            file,
            mode: onward.store_access,
            time: head.field("last-modified").and_then(crate::dav::time),
            name,
            writer: Writer::new(new, Vec::new()),
        })
    }
    pub fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.writer.put(bytes)
    }
    /// The file with all of the answer so far, and how much that is.
    pub fn whole(&mut self) -> io::Result<(&File, u64)> {
        self.writer.flush()?;
        Ok(self.writer.whole())
    }
    /// All of the answer is here. Where a client has the turn to change files, a thread waits for it.
    pub fn finish(mut self, x: &Exchange) {
        let names = x.config.memory.names.clone();
        let (own, tail) = (names.clone(), x.tail());
        let wake = x.link.crews.waker(x.link.token.get());
        names.soon(move || {
            let from = shown(self.name.path().as_os_str().as_encoded_bytes());
            if let Err(error) = self.place(&own) {
                let (to, cause) = (shown(&self.file), cause(&error));
                let text = format!("rename() \"{from}\" to \"{to}\" failed ({cause})");
                own.say(text + " while reading upstream" + &tail);
                wake();
            }
        });
    }
    fn place(&mut self, names: &Names) -> io::Result<()> {
        self.writer.flush()?;
        let (from, _) = self.writer.whole();
        dress(from, self.mode, self.time)?;
        let new = New {
            file: &self.file,
            mode: self.mode,
            time: self.time,
            has_folders: true,
        };
        let copy = |to: &File| self.writer.copy_to(to);
        new.place(names, Some(self.name.take()), copy)?;
        Ok(())
    }
}
