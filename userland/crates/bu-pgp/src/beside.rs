//! A digest that another thread works out where there is much to hash, so that reading, encrypting,
//! and writing do not wait for it.
use crate::pipe::{pipe, Giver};
pub use bu_hash::Digest;
use std::{
    num::NonZero,
    thread::{self, JoinHandle},
};

/// Less than this is done sooner than a thread begins.
const FEW: usize = 1 << 20;
const PIECE: usize = 1 << 17;
/// How many pieces there are.
const MANY: usize = 6;

pub struct Beside {
    /// The digest, while it is here.
    own: Option<Box<dyn Digest>>,
    fed: usize,
    piece: Vec<u8>,
    away: Option<Away>,
}
struct Away {
    to: Giver,
    work: JoinHandle<Box<dyn Digest>>,
}
impl Beside {
    pub fn new(own: Box<dyn Digest>) -> Self {
        Self {
            own: Some(own),
            fed: 0,
            piece: Vec::new(),
            away: None,
        }
    }
    fn begin(&mut self) {
        if thread::available_parallelism().map_or(1, NonZero::get) < 2 {
            return;
        }
        let Some(copy) = self.own.as_ref().and_then(|own| own.twin()) else {
            return;
        };
        let (mut to, from) = pipe(MANY, PIECE);
        let first = to.piece();
        let work = move || {
            let mut own = copy;
            while let Some(Ok(piece)) = from.take() {
                own.update(&piece);
                from.done(piece);
            }
            own
        };
        if let Ok(work) = thread::Builder::new().spawn(work) {
            self.own = None;
            self.piece = first;
            self.away = Some(Away { to, work });
        }
    }
    fn send(&mut self) {
        let Some(away) = &mut self.away else { return };
        // Only a thread that is gone takes nothing, and then there is no digest.
        away.to.give(Ok(std::mem::take(&mut self.piece)));
        self.piece = away.to.piece();
    }
    /// Wait until all is hashed, so that there can be a twin.
    pub fn settle(&mut self) {
        self.send();
        if let Some(own) = self.away.take() {
            drop(own.to);
            self.own = own.work.join().ok();
        }
    }
}
impl Digest for Beside {
    fn update(&mut self, mut data: &[u8]) {
        if let Some(own) = &mut self.own {
            own.update(data);
            let old = self.fed;
            self.fed = old.saturating_add(data.len());
            if old < FEW && self.fed >= FEW {
                self.begin();
            }
            return;
        }
        while !data.is_empty() {
            let size = data.len().min(PIECE - self.piece.len().min(PIECE));
            self.piece.extend(&data[..size]);
            data = &data[size..];
            if self.piece.len() >= PIECE {
                self.send();
            }
        }
    }
    fn finish(mut self: Box<Self>) -> Vec<u8> {
        self.settle();
        self.own.map(|own| own.finish()).unwrap_or_default()
    }
    fn twin(&self) -> Option<Box<dyn Digest>> {
        self.own.as_ref()?.twin()
    }
}

#[test]
fn it_is_the_same_digest() {
    let data: Vec<u8> = (0..5_000_000u32).map(|own| (own * 7 >> 3) as u8).collect();
    let hash = crate::algorithm::Hash::SHA1;
    for size in [1, 1000, 65536, 300_000, 4_000_000] {
        let mut own = Beside::new(hash.start().unwrap());
        // Bytes one by one only around the place where the thread begins.
        let data = if size == 1 { &data[..FEW + 10] } else { &data };
        data.chunks(size).for_each(|piece| own.update(piece));
        own.settle();
        assert_eq!(own.twin().unwrap().finish(), hash.of(&[data]));
        own.update(b"more");
        assert_eq!(Box::new(own).finish(), hash.of(&[data, b"more"]));
    }
}
