//! Pieces of bytes on their way from one thread to another. The empty ones come back, so that no
//! new memory is asked for again and again.
use std::{
    io,
    sync::mpsc::{sync_channel, Receiver, SyncSender},
};

pub struct Giver {
    to: SyncSender<io::Result<Vec<u8>>>,
    back: Receiver<Vec<u8>>,
    /// How many pieces there may be still.
    left: usize,
    size: usize,
}
pub struct Taker {
    from: Receiver<io::Result<Vec<u8>>>,
    back: SyncSender<Vec<u8>>,
}
/// `many` pieces of a size, all of which may wait for the taker. It may keep a few less than that.
pub fn pipe(many: usize, size: usize) -> (Giver, Taker) {
    let (to, from) = sync_channel(many);
    let (done, back) = sync_channel(many);
    let giver = Giver {
        to,
        back,
        left: many,
        size,
    };
    (giver, Taker { from, back: done })
}
impl Giver {
    /// An empty piece. It waits for one if all are on their way.
    pub fn piece(&mut self) -> Vec<u8> {
        if let Ok(own) = self.back.try_recv() {
            return own;
        }
        if self.left > 0 {
            self.left -= 1;
            return Vec::with_capacity(self.size);
        }
        self.back.recv().unwrap_or_default()
    }
    /// False where nobody takes anything any more.
    pub fn give(&self, own: io::Result<Vec<u8>>) -> bool {
        self.to.send(own).is_ok()
    }
}
impl Taker {
    /// The next piece, or None at the end.
    pub fn take(&self) -> Option<io::Result<Vec<u8>>> {
        self.from.recv().ok()
    }
    /// A piece that nobody needs any longer.
    pub fn done(&self, mut own: Vec<u8>) {
        own.clear();
        // At the end nobody wants it back.
        let _ = self.back.try_send(own);
    }
}
