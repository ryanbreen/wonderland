//! What only the device itself can answer: strings, reports, and status.
//! Every request reads. A device that cannot be opened answers nothing.
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    io,
    os::{fd::AsFd, unix::fs::FileTypeExt},
    path::Path,
};

/// Request types of USB 2.0 table 9-2 that read from the device, from a
/// class or a vendor of device, from an interface, and from a hub's port.
pub const DEVICE: u8 = 0x80;
pub const INTERFACE: u8 = 0x81;
pub const HUB: u8 = 0xa0;
pub const PORT: u8 = 0xa3;
pub const VENDOR: u8 = 0xc0;
/// GET_STATUS and GET_DESCRIPTOR of USB 2.0 table 9-4.
pub const STATUS: u8 = 0;
pub const DESCRIPTOR: u8 = 6;

enum Source {
    Node(File),
    Closed,
    #[cfg(test)]
    Table(HashMap<[u8; 6], Vec<u8>>),
}

pub struct Control {
    source: Source,
    language: Option<u16>,
    strings: HashMap<u8, Vec<u8>>,
}

/// Why a report did not come.
pub enum Missing {
    Unavailable,
    Failed(io::Error),
}

impl Control {
    /// Open a device's node. Only a character device answers requests.
    pub fn open(node: &Path) -> Control {
        let is_device = std::fs::metadata(node).is_ok_and(|m| m.file_type().is_char_device());
        let file = is_device
            .then(|| OpenOptions::new().read(true).write(true).open(node).ok())
            .flatten();
        Control::with(file.map_or(Source::Closed, Source::Node))
    }

    fn with(source: Source) -> Control {
        Control {
            source,
            language: None,
            strings: HashMap::new(),
        }
    }

    #[cfg(test)]
    pub fn table(answers: HashMap<[u8; 6], Vec<u8>>) -> Control {
        Control::with(Source::Table(answers))
    }

    pub fn is_open(&self) -> bool {
        !matches!(self.source, Source::Closed)
    }

    /// Up to `length` bytes of the answer to one request.
    pub fn read(
        &self,
        kind: u8,
        request: u8,
        value: u16,
        index: u16,
        length: usize,
    ) -> io::Result<Vec<u8>> {
        let ([v0, v1], [i0, i1]) = (value.to_le_bytes(), index.to_le_bytes());
        match &self.source {
            Source::Node(file) => {
                let mut answer = vec![0; length];
                let setup = [kind, request, v0, v1, i0, i1, 0, 0];
                let got = bu_sys::usb::control_read(file.as_fd(), setup, &mut answer)?;
                answer.truncate(got);
                Ok(answer)
            }
            Source::Closed => Err(io::ErrorKind::NotConnected.into()),
            #[cfg(test)]
            Source::Table(answers) => answers
                .get(&[kind, request, v0, v1, i0, i1])
                .map(|a| a[..a.len().min(length)].to_vec())
                .ok_or_else(|| io::ErrorKind::BrokenPipe.into()),
        }
    }

    /// A string descriptor in the first language that the device has. Its
    /// characters outside ASCII show as `?`, as usbutils shows them.
    pub fn string(&mut self, index: u8) -> &[u8] {
        if index == 0 || !self.is_open() {
            return b"";
        }
        if !self.strings.contains_key(&index) {
            let text = self
                .fetch_string(index)
                .unwrap_or_else(|| b"(error)".to_vec());
            self.strings.insert(index, text);
        }
        &self.strings[&index]
    }

    fn fetch_string(&mut self, index: u8) -> Option<Vec<u8>> {
        let get = |index: u8, language, length| {
            self.read(
                DEVICE,
                DESCRIPTOR,
                0x300 | u16::from(index),
                language,
                length,
            )
            .ok()
            .filter(|a| a.len() >= 2 && a[1] == 3)
        };
        let language = match self.language {
            Some(language) => language,
            None => {
                let list = get(0, 0, 4)?;
                u16::from_le_bytes([*list.get(2)?, *list.get(3)?])
            }
        };
        let answer = get(index, language, 254)?;
        let end = answer.len().min(usize::from(answer[0])).max(2);
        self.language = Some(language);
        Some(
            answer[2..end]
                .chunks_exact(2)
                .map(|unit| {
                    if unit[1] == 0 && unit[0] < 0x80 {
                        unit[0]
                    } else {
                        b'?'
                    }
                })
                .collect(),
        )
    }

    /// The report descriptor of an interface. The kernel answers only when no
    /// driver holds the interface.
    pub fn report(&self, interface: u8, length: usize) -> Result<Vec<u8>, Missing> {
        let read = || {
            self.read(INTERFACE, DESCRIPTOR, 0x2200, u16::from(interface), length)
                .map_err(Missing::Failed)
        };
        match &self.source {
            Source::Closed => Err(Missing::Unavailable),
            Source::Node(file) => {
                let claim = |on| bu_sys::usb::claim_interface(file.as_fd(), interface, on);
                claim(true).map_err(|_| Missing::Unavailable)?;
                let report = read();
                // Closing the node releases it too.
                let _ = claim(false);
                report
            }
            #[cfg(test)]
            Source::Table(_) => read(),
        }
    }
}

/// The name that libusb has for an error, which usbutils prints.
pub fn libusb_name(error: &io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::BrokenPipe => "LIBUSB_ERROR_PIPE",
        io::ErrorKind::TimedOut => "LIBUSB_ERROR_TIMEOUT",
        _ => "LIBUSB_ERROR_IO",
    }
}
