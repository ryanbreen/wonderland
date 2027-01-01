//! The loop filter of VP8, which makes the edges between squares smooth: RFC 6386 section 15.
use super::lossy::Plane;
use bu_sys::lane::Lane;

/// How large the differences at an edge may be for it to be one that the coding made.
#[derive(Clone, Copy)]
struct Limits {
    edge: u8,
    inner: u8,
    high: u8,
}

/// Go over all squares. OF tells for each of them the strength and whether its inner edges count.
pub fn smooth(
    luma: &mut Plane,
    chroma: &mut [Plane; 2],
    across: usize,
    is_simple: bool,
    sharpness: i32,
    of: impl Fn(usize) -> (i32, bool),
) {
    let down = (luma.samples.len() / luma.stride - 1) / 16;
    for y in 0..down {
        for x in 0..across {
            let (level, has_inner) = of(y * across + x);
            if level == 0 {
                continue;
            }
            // Section 15.4.
            let mut inner = level;
            if sharpness > 0 {
                inner = (inner >> if sharpness > 4 { 2 } else { 1 }).min(9 - sharpness);
            }
            let inner = inner.max(1);
            let high = match level {
                40.. => 2,
                15.. => 1,
                _ => 0,
            };
            let limits = |edge: i32| Limits {
                edge: edge as u8,
                inner: inner as u8,
                high,
            };
            let outer = limits((level + 2) * 2 + inner);
            let within = limits(level * 2 + inner);
            let start = luma.at(x * 16, y * 16);
            let stride = luma.stride;
            let small = chroma.each_ref().map(|plane| plane.at(x * 8, y * 8));
            for is_down in [false, true] {
                // How far the next pixel of the edge is, and the next one over the edge.
                let steps = |stride: usize| if is_down { (1, stride) } else { (stride, 1) };
                let (along, over) = steps(stride);
                let mut whole = |at: usize, limits: Limits, kind: Kind| {
                    let start = start + at * over;
                    let starts = [start, start + 8 * along];
                    let halves = starts.map(|start| load(&luma.samples, start, (along, over)));
                    if let Some(new) = change(halves, limits, kind) {
                        for (start, own) in starts.into_iter().zip(new) {
                            store(&mut luma.samples, start, (along, over), own);
                        }
                    }
                };
                let is_outer = if is_down { y > 0 } else { x > 0 };
                let kinds = match is_simple {
                    true => (Kind::Simple, Kind::Simple),
                    false => (Kind::Large, Kind::Small),
                };
                if is_outer {
                    whole(0, outer, kinds.0);
                }
                for at in [4, 8, 12].into_iter().filter(|_| has_inner) {
                    whole(at, within, kinds.1);
                }
                // Both planes of the chroma go together.
                let edges = [(is_outer, 0, outer), (has_inner, 4, within)];
                for (at, limits, kind) in edges.into_iter().zip([kinds.0, kinds.1]).filter_map(
                    |((is_there, at, limits), kind)| {
                        (is_there && !is_simple).then_some((at, limits, kind))
                    },
                ) {
                    let [blue, red] = &mut *chroma;
                    let steps = steps(blue.stride);
                    let starts = small.map(|start| start + at * steps.1);
                    let halves = [
                        load(&blue.samples, starts[0], steps),
                        load(&red.samples, starts[1], steps),
                    ];
                    if let Some([one, other]) = change(halves, limits, kind) {
                        store(&mut blue.samples, starts[0], steps, one);
                        store(&mut red.samples, starts[1], steps, other);
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Only two pixels change: section 15.2.
    Simple,
    /// The edges in a square, and those between two: section 15.3.
    Small,
    Large,
}

/// Rows of eight bytes become columns: three rounds that each change places in larger squares.
#[inline(never)]
fn turn(rows: [u64; 8]) -> [u64; 8] {
    #[inline(always)]
    fn swap(one: u64, other: u64, bits: u32, mask: u64) -> (u64, u64) {
        let change = (one >> bits ^ other) & mask;
        (one ^ change << bits, other ^ change)
    }
    const NEXT: u64 = 0x00ff_00ff_00ff_00ff;
    const TWO: u64 = 0x0000_ffff_0000_ffff;
    const FOUR: u64 = 0x0000_0000_ffff_ffff;
    let [a, b, c, d, e, f, g, h] = rows;
    let ((a, b), (c, d)) = (swap(a, b, 8, NEXT), swap(c, d, 8, NEXT));
    let ((e, f), (g, h)) = (swap(e, f, 8, NEXT), swap(g, h, 8, NEXT));
    let ((a, c), (b, d)) = (swap(a, c, 16, TWO), swap(b, d, 16, TWO));
    let ((e, g), (f, h)) = (swap(e, g, 16, TWO), swap(f, h, 16, TWO));
    let ((a, e), (b, f)) = (swap(a, e, 32, FOUR), swap(b, f, 32, FOUR));
    let ((c, g), (d, h)) = (swap(c, g, 32, FOUR), swap(d, h, 32, FOUR));
    [a, b, c, d, e, f, g, h]
}
/// Half an edge: the four pixels ahead of it and the four behind it, for eight places along it.
type Half = [[u8; 8]; 8];
/// Take eight places of an edge, of which START is the first pixel behind it.
#[inline(always)]
fn load(samples: &[u8], start: usize, (along, over): (usize, usize)) -> Half {
    let (first, step) = (start - 4 * over, along.max(over));
    let samples = &samples[first..first + 7 * step + 8];
    let mut rows = [[0; 8]; 8];
    for (at, row) in rows.iter_mut().enumerate() {
        row.copy_from_slice(&samples[at * step..at * step + 8]);
    }
    match over {
        1 => turn(rows.map(u64::from_le_bytes)).map(u64::to_le_bytes),
        _ => rows,
    }
}
#[inline(always)]
fn store(samples: &mut [u8], start: usize, (along, over): (usize, usize), own: Half) {
    let rows = match over {
        1 => turn(own.map(u64::from_le_bytes)).map(u64::to_le_bytes),
        _ => own,
    };
    let (first, step) = (start - 4 * over, along.max(over));
    let samples = &mut samples[first..first + 7 * step + 8];
    for (at, row) in rows.iter().enumerate() {
        samples[at * step..at * step + 8].copy_from_slice(row);
    }
}

/// Change the pixels at an edge. Nothing means that none needs it.
#[inline(always)]
fn change([one, other]: [Half; 2], limits: Limits, kind: Kind) -> Option<[Half; 2]> {
    let lane = |at: usize| Lane::new(one[at], other[at]);
    let [p3, p2, p1, p0, q0, q1, q2, q3] = std::array::from_fn(lane);
    // Where the pixels change, and where they differ a lot next to the edge.
    let near = p0.far(q0);
    let across = near.plus(near).plus(p1.far(q1).half());
    let mut on = across.is_at_most(Lane::all(limits.edge));
    let mut flat = Lane::all(0);
    if kind != Kind::Simple {
        let next = p1.far(p0).most(q1.far(q0));
        let outer = p3.far(p2).most(q3.far(q2));
        let middle = p2.far(p1).most(q2.far(q1));
        let inner = next.most(outer).most(middle);
        on = on.and(inner.is_at_most(Lane::all(limits.inner)));
        flat = next.is_at_most(Lane::all(limits.high));
    }
    if on.has_none() {
        return None;
    }
    let [a2, a1, a0, b0, b1, b2] = [p2, p1, p0, q0, q1, q2].map(Lane::turned);
    // The common part of all: `common_adjust`.
    let mut taps = a1.take(b1);
    if kind != Kind::Large {
        taps = taps.without(flat);
    }
    let steep = b0.take(a0);
    let sum = taps.add(steep).add(steep).add(steep).and(on);
    // Between two squares the pixels change further away, unless they differ a lot.
    let own = match kind {
        Kind::Large => sum.without(flat),
        _ => sum,
    };
    let mut less = own.add(Lane::all(4)).eighth();
    let mut more = own.add(Lane::all(3)).eighth();
    let mut new = [p2, p1, p0, q0, q1, q2];
    if kind == Kind::Large {
        let wide = sum.and(flat);
        // Only one of both is not 0.
        less = less.or(wide.part(27));
        more = more.or(wide.part(27));
        new[0] = a2.add(wide.part(9)).turned();
        new[1] = a1.add(wide.part(18)).turned();
        new[4] = b1.take(wide.part(18)).turned();
        new[5] = b2.take(wide.part(9)).turned();
    } else if kind == Kind::Small {
        // Half of it, rounded up. It is small enough for the unsigned half.
        let step = less.add(Lane::all(1)).turned().half().take(Lane::all(64));
        let step = step.and(flat).and(on);
        new[1] = a1.add(step).turned();
        new[4] = b1.take(step).turned();
    }
    new[2] = a0.add(more).turned();
    new[3] = b0.take(less).turned();
    let mut out = [one, other];
    for (at, own) in (1..7).zip(new) {
        [out[0][at], out[1][at]] = own.halves();
    }
    Some(out)
}
