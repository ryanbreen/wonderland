//! Keys that a protocol on top of TLS 1.3 draws from the connection (RFC 8446 section 7.5).
use super::*;

/// Both sides of a connection draw the same keys, which tell nobody else anything.
#[derive(Clone)]
pub struct Exporter {
    bits: usize,
    secret: Vec<u8>,
}
impl Drop for Exporter {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.secret);
    }
}
impl Exporter {
    /// `log` has the messages up to the server's Finished.
    pub(super) fn new(schedule: &Schedule, log: &[u8]) -> Self {
        let bits = schedule.client.suite.bits;
        let secret = derive(bits, &schedule.master, b"exp master", log);
        Self { bits, secret }
    }
    /// Up to 255 hashes of a key for this label and context.
    pub fn key(&self, name: &str, context: &[u8], size: usize) -> Vec<u8> {
        let secret = derive(self.bits, &self.secret, name.as_bytes(), &[]);
        let context = hash(self.bits, context);
        // HKDF-Expand-Label (section 7.1), which may take more than one block (RFC 5869).
        let mut info = (size as u16).to_be_bytes().to_vec();
        info.push(14);
        info.extend(b"tls13 exporter");
        info.push(context.len() as u8);
        info.extend(context);
        let (mut out, mut block) = (Vec::new(), Vec::new());
        for count in 1..=size.div_ceil(self.bits / 8) {
            block.extend(&info);
            block.push(count as u8);
            block = hmac(self.bits, &secret, &block);
            out.extend(&block);
        }
        out.truncate(size);
        out
    }
}
