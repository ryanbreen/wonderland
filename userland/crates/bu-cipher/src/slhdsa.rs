//! SLH-DSA (FIPS 205): signatures that rest on hashes alone. The addresses, and so the time, depend on
//! the message and on what the signature shows, never on a secret.
use bu_hash::{After, Shake};

/// The parameter sets of table 2: six with SHA-2, and the same six with SHAKE.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kind(u8);
/// The start of the object identifiers of NIST's signatures, to which one number is added.
const OID: [u8; 8] = *b"\x60\x86\x48\x01\x65\x03\x04\x03";
static OIDS: [[u8; 9]; 12] = {
    let mut own = [[0; 9]; 12];
    let mut i = 0;
    while i < 12 {
        let mut j = 0;
        while j < 8 {
            own[i][j] = OID[j];
            j += 1;
        }
        own[i][8] = 20 + i as u8;
        i += 1;
    }
    own
};
impl Kind {
    pub fn all() -> impl Iterator<Item = Self> {
        (0..12).map(Self)
    }
    /// The object identifier (RFC 9909 section 3).
    pub fn oid(self) -> &'static [u8] {
        &OIDS[usize::from(self.0)]
    }
    pub fn of(oid: &[u8]) -> Option<Self> {
        Self::all().find(|own| own.oid() == oid)
    }
    pub fn name(self) -> &'static str {
        [
            "SLH-DSA-SHA2-128s",
            "SLH-DSA-SHA2-128f",
            "SLH-DSA-SHA2-192s",
            "SLH-DSA-SHA2-192f",
            "SLH-DSA-SHA2-256s",
            "SLH-DSA-SHA2-256f",
            "SLH-DSA-SHAKE-128s",
            "SLH-DSA-SHAKE-128f",
            "SLH-DSA-SHAKE-192s",
            "SLH-DSA-SHAKE-192f",
            "SLH-DSA-SHAKE-256s",
            "SLH-DSA-SHAKE-256f",
        ][usize::from(self.0)]
    }
    fn size(self) -> Size {
        let [n, layers, height, high, trees] = [
            [16, 7, 9, 12, 14],
            [16, 22, 3, 6, 33],
            [24, 7, 9, 14, 17],
            [24, 22, 3, 8, 33],
            [32, 8, 8, 14, 22],
            [32, 17, 4, 9, 35],
        ][usize::from(self.0 % 6)];
        Size {
            n,
            layers,
            height,
            high,
            trees,
        }
    }
    /// The bytes of each number that a key is made of. Three of them are its seed.
    pub fn part(self) -> usize {
        self.size().n
    }
    /// The bytes of a public key, of a private one, and of a signature.
    pub fn public(self) -> usize {
        2 * self.part()
    }
    pub fn private(self) -> usize {
        4 * self.part()
    }
    pub fn signature(self) -> usize {
        let own = self.size();
        own.n * (1 + own.trees * (1 + own.high) + own.layers * (own.height + own.chains()))
    }
}
#[derive(Clone, Copy)]
struct Size {
    n: usize,
    /// The trees of the hypertree that are above each other, and the height of each (d and h').
    layers: usize,
    height: usize,
    /// The height and the number of the trees that sign the message (a and k).
    high: usize,
    trees: usize,
}
impl Size {
    /// The chains of a one-time signature (section 5).
    fn chains(self) -> usize {
        2 * self.n + 3
    }
}

/// n bytes, and zeros after them.
type Node = [u8; 32];
/// Where a hash is (section 4.2).
#[derive(Clone, Copy, Default)]
struct Place {
    layer: u8,
    tree: u64,
    kind: u8,
    /// The key pair, the chain or the height, and the hash or the index.
    pair: u32,
    height: u32,
    index: u32,
}
const CHAIN: u8 = 0;
const KEY: u8 = 1;
const TREE: u8 = 2;
const MESSAGE_TREE: u8 = 3;
const ROOTS: u8 = 4;
const CHAIN_START: u8 = 5;
const MESSAGE_LEAF: u8 = 6;
impl Place {
    fn of(self, kind: u8) -> Self {
        Self { kind, ..self }
    }
    fn at(self, height: u32, index: u32) -> Self {
        Self {
            height,
            index,
            ..self
        }
    }
    /// The 22 bytes of section 11.2.
    fn short(self) -> [u8; 22] {
        let mut out = [0; 22];
        out[0] = self.layer;
        out[1..9].copy_from_slice(&self.tree.to_be_bytes());
        out[9] = self.kind;
        let words = [self.pair, self.height, self.index];
        for (out, word) in out[10..].chunks_exact_mut(4).zip(words) {
            out.copy_from_slice(&word.to_be_bytes());
        }
        out
    }
    /// All 32 bytes.
    fn long(self) -> [u8; 32] {
        let short = self.short();
        let mut out = [0; 32];
        out[3] = short[0];
        out[8..16].copy_from_slice(&short[1..9]);
        out[19..].copy_from_slice(&short[9..]);
        out
    }
}

/// The functions of sections 11.1 and 11.2, for one public seed.
enum Hashes<'a> {
    Shake(&'a [u8]),
    /// SHA-256, and the hash for longer inputs, after the first block, which has the seed.
    Sha(After, After),
}
struct Scheme<'a> {
    size: Size,
    hashes: Hashes<'a>,
}
impl<'a> Scheme<'a> {
    fn new(kind: Kind, seed: &'a [u8]) -> Self {
        let size = kind.size();
        let hashes = if kind.0 < 6 {
            let after = |bits| {
                let mut block = vec![0; if bits == 512 { 128 } else { 64 }];
                block[..seed.len()].copy_from_slice(seed);
                After::new(bits, &block)
            };
            Hashes::Sha(after(256), after(wide(size)))
        } else {
            Hashes::Shake(seed)
        };
        Self { size, hashes }
    }
    /// The functions F and PRF, for n bytes.
    fn short(&self, place: Place, input: &[u8]) -> Node {
        self.run(place, input, false)
    }
    /// The functions H and T, for more.
    fn long(&self, place: Place, input: &[u8]) -> Node {
        self.run(place, input, true)
    }
    fn run(&self, place: Place, input: &[u8], long: bool) -> Node {
        let mut out = [0; 32];
        let own = &mut out[..self.size.n];
        match &self.hashes {
            Hashes::Shake(seed) => shake(&[seed, &place.long(), input], own),
            Hashes::Sha(short, more) => {
                let hash = if long { more } else { short };
                hash.of(&[&place.short(), input], own);
            }
        }
        out
    }
    /// Algorithm 5.
    fn chain(&self, place: Place, mut own: Node, steps: std::ops::Range<u32>) -> Node {
        for step in steps {
            let place = Place {
                index: step,
                ..place
            };
            own = self.short(place, &own[..self.size.n]);
        }
        own
    }
    /// The digits of a message and of its checksum (lines 1 to 7 of algorithm 7).
    fn digits(&self, message: &Node) -> Vec<u32> {
        let mut own = digits(message, 4, 2 * self.size.n);
        let sum: u32 = own.iter().map(|digit| 15 - digit).sum();
        own.extend([sum >> 8, sum >> 4 & 15, sum & 15]);
        own
    }
    /// The first value of each chain of a one-time key.
    fn start(&self, secret: &[u8], place: Place, chain: usize) -> Node {
        self.short(place.of(CHAIN_START).at(chain as u32, 0), secret)
    }
    /// Algorithm 6.
    fn leaf(&self, secret: &[u8], place: Place) -> Node {
        let mut ends = Vec::with_capacity(self.size.chains() * self.size.n);
        for chain in 0..self.size.chains() {
            let start = self.start(secret, place, chain);
            let end = self.chain(place.of(CHAIN).at(chain as u32, 0), start, 0..15);
            ends.extend_from_slice(&end[..self.size.n]);
        }
        self.long(place.of(KEY), &ends)
    }
    /// Algorithms 9 and 15: a node of a tree with these leaves.
    fn node(&self, place: Place, height: u32, index: u32, leaf: &dyn Fn(u32) -> Node) -> Node {
        if height == 0 {
            return leaf(index);
        }
        let [a, b] = [0, 1].map(|i| self.node(place, height - 1, 2 * index + i, leaf));
        self.both(place.at(height, index), &a, &b)
    }
    fn both(&self, place: Place, a: &Node, b: &Node) -> Node {
        let n = self.size.n;
        let mut both = [0; 64];
        both[..n].copy_from_slice(&a[..n]);
        both[n..2 * n].copy_from_slice(&b[..n]);
        self.long(place, &both[..2 * n])
    }
    /// The root of a tree from one leaf and the nodes beside its way up.
    fn climb(&self, place: Place, mut index: u32, mut own: Node, beside: &[u8]) -> Node {
        for (height, other) in beside.chunks_exact(self.size.n).enumerate() {
            let other = self.node_of(other);
            let place = place.at(height as u32 + 1, index / 2);
            own = if index.is_multiple_of(2) {
                self.both(place, &own, &other)
            } else {
                self.both(place, &other, &own)
            };
            index /= 2;
        }
        own
    }
    fn node_of(&self, raw: &[u8]) -> Node {
        let mut own = [0; 32];
        own[..self.size.n].copy_from_slice(&raw[..self.size.n]);
        own
    }
    /// Algorithm 11.
    fn above(&self, place: Place, message: &Node, signature: &[u8]) -> Node {
        let (chains, beside) = signature.split_at(self.size.chains() * self.size.n);
        let mut ends = Vec::with_capacity(chains.len());
        let digits = self.digits(message);
        for (i, (own, digit)) in chains.chunks_exact(self.size.n).zip(digits).enumerate() {
            let place = place.of(CHAIN).at(i as u32, 0);
            let end = self.chain(place, self.node_of(own), digit..15);
            ends.extend_from_slice(&end[..self.size.n]);
        }
        let leaf = self.long(place.of(KEY), &ends);
        self.climb(tree(place), place.pair, leaf, beside)
    }
    /// Algorithm 17.
    fn message_key(&self, place: Place, chosen: &[u32], signature: &[u8]) -> Node {
        let n = self.size.n;
        let mut roots = Vec::new();
        let parts = signature.chunks_exact(n * (1 + self.size.high));
        for (i, (chosen, part)) in chosen.iter().zip(parts).enumerate() {
            let index = ((i as u32) << self.size.high) + chosen;
            let place = place.of(MESSAGE_TREE);
            let leaf = self.short(place.at(0, index), &part[..n]);
            let root = self.climb(place, index, leaf, &part[n..]);
            roots.extend_from_slice(&root[..n]);
        }
        self.long(place.of(ROOTS), &roots)
    }
    /// What a message chooses: a leaf of each tree for messages, and the key that signs them (lines 5
    /// to 10 of algorithm 19).
    fn choose(&self, own: &[u8], public: &[u8], message: &[&[u8]]) -> (Vec<u32>, Place) {
        let size = self.size;
        let sizes = [
            size.trees * size.high,
            size.height * (size.layers - 1),
            size.height,
        ];
        let [first, second, third] = sizes.map(|bits| bits.div_ceil(8));
        let mut digest = vec![0; first + second + third];
        let whole: Vec<&[u8]> = [&[own, public], message].concat();
        match self.hashes {
            Hashes::Shake(_) => shake(&whole, &mut digest),
            Hashes::Sha(..) => {
                // MGF1 of RFC 8017 appendix B.2.1.
                let bits = wide(size);
                let hash = hash(bits, &whole);
                for (i, out) in digest.chunks_mut(bits / 8).enumerate() {
                    let count = (i as u32).to_be_bytes();
                    let block = super::joined(&[own, &public[..size.n], &hash, &count]);
                    out.copy_from_slice(&super::hash(bits, &block)[..out.len()]);
                }
            }
        }
        let number = |raw: &[u8], bits: usize| {
            let whole = raw.iter().fold(0, |sum, b| sum << 8 | u64::from(*b));
            whole & u64::MAX >> (64 - bits)
        };
        let place = Place {
            tree: number(&digest[first..][..second], sizes[1]),
            pair: number(&digest[first + second..], sizes[2]) as u32,
            ..Place::default()
        };
        (digits(&digest, size.high, size.trees), place)
    }
    /// The places of the keys that sign, from the lowest layer up.
    fn layers(&self, first: Place) -> impl Iterator<Item = Place> {
        let height = self.size.height as u32;
        let next = move |last: &Place| {
            Some(Place {
                layer: last.layer + 1,
                tree: last.tree >> height,
                pair: (last.tree & ((1 << height) - 1)) as u32,
                ..*last
            })
        };
        std::iter::successors(Some(first), next).take(self.size.layers)
    }
}
/// The place of a tree, which leaves out the key pair.
fn tree(place: Place) -> Place {
    Place { pair: 0, ..place }.of(TREE)
}
/// The hash for longer inputs (section 11.2).
fn wide(size: Size) -> usize {
    if size.n == 16 {
        256
    } else {
        512
    }
}
fn shake(parts: &[&[u8]], out: &mut [u8]) {
    let mut own = Shake::new(256);
    parts.iter().for_each(|part| own.update(part));
    own.read(out);
}
fn hash(bits: usize, parts: &[&[u8]]) -> Vec<u8> {
    let mut own = bu_hash::new("sha2", Some(bits)).unwrap();
    parts.iter().for_each(|part| own.update(part));
    own.finish()
}
/// Algorithm 4.
fn digits(raw: &[u8], bits: usize, count: usize) -> Vec<u32> {
    let (mut waiting, mut held) = (0u32, 0);
    let mut raw = raw.iter();
    let next = |_| {
        while held < bits {
            waiting = waiting << 8 | u32::from(*raw.next().unwrap_or(&0));
            held += 8;
        }
        held -= bits;
        waiting >> held & ((1 << bits) - 1)
    };
    (0..count).map(next).collect()
}

/// A private key: its two secret numbers, and the public key.
pub struct Private {
    kind: Kind,
    whole: Vec<u8>,
}
impl Drop for Private {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.whole);
    }
}
impl Private {
    /// Algorithm 18. None if the seed has another size than three parts.
    pub fn new(kind: Kind, seed: &[u8]) -> Option<Self> {
        if seed.len() != 3 * kind.part() {
            return None;
        }
        let mut whole = Vec::with_capacity(kind.private());
        whole.extend_from_slice(seed);
        let mut own = Self { kind, whole };
        let root = own.root();
        own.whole.extend_from_slice(&root[..kind.part()]);
        Some(own)
    }
    /// The root of the highest tree.
    fn root(&self) -> Node {
        let n = self.kind.part();
        let scheme = Scheme::new(self.kind, &self.whole[2 * n..3 * n]);
        let place = Place {
            layer: scheme.size.layers as u8 - 1,
            ..Place::default()
        };
        let leaf = |pair| scheme.leaf(&self.whole[..n], Place { pair, ..place });
        scheme.node(tree(place), scheme.size.height as u32, 0, &leaf)
    }
    /// A key as the standard has it. None if it has another size.
    pub fn whole(kind: Kind, raw: &[u8]) -> Option<Self> {
        let whole = raw.to_vec();
        (raw.len() == kind.private()).then_some(Self { kind, whole })
    }
    /// Whether the public key is the one of the secret numbers.
    pub fn is_good(&self) -> bool {
        let n = self.kind.part();
        self.root()[..n] == self.whole[3 * n..]
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
    pub fn bytes(&self) -> &[u8] {
        &self.whole
    }
    pub fn public(&self) -> &[u8] {
        &self.whole[2 * self.kind.part()..]
    }
    /// Algorithm 19. The random number has the size of one part; without it, the same message gets
    /// the same signature.
    pub fn sign(&self, message: &[&[u8]], random: Option<&[u8]>) -> Vec<u8> {
        let n = self.kind.part();
        let public = self.public();
        let [secret, key] = [0, n].map(|at| &self.whole[at..at + n]);
        let random = random.unwrap_or(&public[..n]);
        let scheme = Scheme::new(self.kind, &public[..n]);
        let size = scheme.size;
        let mut out = vec![0; n];
        match scheme.hashes {
            Hashes::Shake(_) => shake(&[&[key, random], message].concat(), &mut out),
            Hashes::Sha(..) => {
                let bits = wide(size);
                let (mut inner, mut outer) = super::pads(bits, key);
                let first = hash(bits, &[&[&inner, random], message].concat());
                out.copy_from_slice(&hash(bits, &[&outer, &first])[..n]);
                bu_sys::wipe(&mut inner);
                bu_sys::wipe(&mut outer);
            }
        }
        let (chosen, first) = scheme.choose(&out, public, message);
        // Algorithm 16.
        let trees = first.of(MESSAGE_TREE);
        let start = |index| scheme.short(first.of(MESSAGE_LEAF).at(0, index), secret);
        let leaf = |index| scheme.short(trees.at(0, index), &start(index)[..n]);
        for (i, chosen) in chosen.iter().enumerate() {
            let index = ((i as u32) << size.high) + chosen;
            out.extend_from_slice(&start(index)[..n]);
            for height in 0..size.high as u32 {
                let node = scheme.node(trees, height, index >> height ^ 1, &leaf);
                out.extend_from_slice(&node[..n]);
            }
        }
        let mut below = scheme.message_key(first, &chosen, &out[n..]);
        // Algorithm 12, with algorithms 7 and 10.
        for place in scheme.layers(first) {
            let start = out.len();
            for (chain, digit) in scheme.digits(&below).into_iter().enumerate() {
                let own = scheme.start(secret, place, chain);
                let own = scheme.chain(place.of(CHAIN).at(chain as u32, 0), own, 0..digit);
                out.extend_from_slice(&own[..n]);
            }
            let leaf = |pair| scheme.leaf(secret, Place { pair, ..place });
            for height in 0..size.height as u32 {
                let other = place.pair >> height ^ 1;
                let node = scheme.node(tree(place), height, other, &leaf);
                out.extend_from_slice(&node[..n]);
            }
            below = scheme.above(place, &below, &out[start..]);
        }
        out
    }
}
/// Algorithm 20.
pub fn verify(kind: Kind, public: &[u8], message: &[&[u8]], signature: &[u8]) -> bool {
    if public.len() != kind.public() || signature.len() != kind.signature() {
        return false;
    }
    let n = kind.part();
    let scheme = Scheme::new(kind, &public[..n]);
    let size = scheme.size;
    let (random, rest) = signature.split_at(n);
    let (trees, layers) = rest.split_at(size.trees * (1 + size.high) * n);
    let (chosen, first) = scheme.choose(random, public, message);
    let mut own = scheme.message_key(first, &chosen, trees);
    let layers = layers.chunks_exact((size.height + size.chains()) * n);
    for (place, layer) in scheme.layers(first).zip(layers) {
        own = scheme.above(place, &own, layer);
    }
    own[..n] == public[n..]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bytes;

    /// The vectors that are in the file, or in another one that a variable names.
    #[test]
    fn vectors_of_nist() {
        let text = std::env::var("SLH_ALL").map_or_else(
            |_| include_str!("../tests/data/slhdsa.txt").to_owned(),
            |path| std::fs::read_to_string(path).unwrap(),
        );
        for line in text.lines().filter(|line| !line.starts_with('#')) {
            let parts: Vec<&str> = line.split(' ').collect();
            let kind = Kind::all().find(|own| own.name() == parts[0]).unwrap();
            let [message, random, key] = [1, 2, 3].map(|i| bytes(parts[i]));
            let own = Private::whole(kind, &key).unwrap();
            assert!(own.is_good());
            let (first, rest) = message.split_at(message.len() / 2);
            let mut made = own.sign(&[first, rest], Some(&random));
            assert_eq!(crate::hash(256, &made), bytes(parts[4]), "{}", parts[0]);
            assert!(verify(kind, own.public(), &[&message], &made));
            assert!(!verify(kind, own.public(), &[&message, b"!"], &made));
            assert!(!verify(kind, own.public(), &[&message], &made[1..]));
            // Damage in each of the parts.
            for at in [0, 2 * made.len() / 10, 9 * made.len() / 10, made.len() - 1] {
                made[at] ^= 4;
                assert!(!verify(kind, own.public(), &[&message], &made), "{at}");
                made[at] ^= 4;
            }
        }
    }
    /// The key of RFC 9909 appendix C.2.
    #[test]
    fn published_key() {
        let whole = bytes("a2263bca45860836523160049523d621677fad90d51eb6067a327e0d1e64a5012b8109ec777caa4e1f024ccfcf9497d99180509280f4256af2b07af80289b494");
        let own = Private::new(Kind(0), &whole[..48]).unwrap();
        assert_eq!(own.bytes(), whole);
        let mut other = whole.clone();
        other[63] ^= 1;
        assert!(!Private::whole(Kind(0), &other).unwrap().is_good());
        assert!(Private::whole(Kind(0), &whole[1..]).is_none());
        assert!(Private::new(Kind(0), &whole).is_none());
    }
}
