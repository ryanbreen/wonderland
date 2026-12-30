//! The elements of sets and maps as the kernel has them: a range is an element where it begins and
//! another where it has ended, unless the key has several parts.
use crate::ast::*;
use crate::kx::{Data, Kx};
use crate::make::{self, counting, is_wide, order_of, value_bytes, wide_ends, Maker};
use crate::types::{self, bytes, Order};
use crate::wire::Writer;

/// The set that elements are made for.
pub struct Shape<'a> {
    pub set: &'a Set,
    /// The set begins with these elements.
    pub created: bool,
}

/// A range ends before this element.
pub const END: u32 = 1;
/// The element for every key that no other has.
pub const CATCH_ALL: u32 = 2;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub key: Vec<u8>,
    pub end: Option<Vec<u8>>,
    pub flags: u32,
    pub data: Option<Data>,
    pub object: Option<String>,
    pub timeout: Option<u64>,
    pub expires: Option<u64>,
    pub exprs: Vec<Kx>,
    pub user: Vec<u8>,
    pub at: Span,
}

impl Item {
    pub fn write(&self, w: &mut Writer) {
        w.nest(1, |w| {
            if self.flags != 0 {
                w.u32(3, self.flags);
            }
            if self.flags & CATCH_ALL == 0 {
                w.nest(1, |w| w.bytes(1, &self.key));
            }
            if let Some(end) = &self.end {
                w.nest(10, |w| w.bytes(1, end));
            }
            if let Some(ms) = self.timeout {
                w.u64(4, ms);
            }
            if let Some(ms) = self.expires {
                w.u64(5, ms);
            }
            if !self.user.is_empty() {
                w.bytes(6, &self.user);
            }
            if let Some(data) = &self.data {
                crate::kx::data(w, 2, data);
            }
            if let Some(name) = &self.object {
                w.text(9, name);
            }
            match &self.exprs[..] {
                [] => {}
                [one] => one.write(w, 7),
                many => w.nest(11, |w| many.iter().for_each(|e| e.write(w, 1))),
            }
        });
    }
}

/// The parts of a key with the values that they stand for, read as the types of the set.
pub fn key(maker: &Maker, e: &Expr, ty: &Ty) -> Result<Expr> {
    if matches!(e.node, Node::Any) {
        return Ok(e.clone());
    }
    if ty.0.len() == 1 {
        let value = maker.constant(e, ty.first())?;
        return Ok(value);
    }
    let Node::Concat(parts) = &e.node else {
        let what = match e.node {
            Node::Symbol(_) => format!("invalid data type, expected {}", ty.about()),
            _ => format!("datatype mismatch, expected {}, expression has type integer", ty.about()),
        };
        return Err(Trouble::new(e.at, what));
    };
    if let Some(Expr { node: Node::Symbol(_), at, .. }) = parts.get(ty.0.len()) {
        return Err(Trouble::new(*at, "Could not parse symbolic invalid expression"));
    }
    if parts.len() != ty.0.len() {
        let what = if parts.len() > ty.0.len() { "too many concatenation components" } else { "unexpected concat components" };
        return Err(Trouble::new(e.at, what));
    }
    let parts = parts.iter().zip(&ty.0).map(|(p, t)| maker.constant(p, *t)).collect::<Result<Vec<_>>>()?;
    Ok(Expr { node: Node::Concat(parts), at: e.at, ty: ty.clone() })
}

/// The first and the last key of an element, as bytes.
fn ends(e: &Expr, ty: &Ty, shift: u32, big: bool) -> (Vec<u8>, Vec<u8>) {
    let parts: Vec<&Expr> = match &e.node {
        Node::Concat(parts) => parts.iter().collect(),
        _ => vec![e],
    };
    let (mut low, mut high) = (Vec::new(), Vec::new());
    let is_one = ty.0.len() == 1;
    for (e, part) in parts.iter().zip(&ty.0) {
        let order = if big { Order::Big } else { order_of(*part) };
        let len = if is_one { crate::elems::len(*part, shift) } else { part.len() };
        let (a, b) = match (&e.node, wide_ends(e, *part)) {
            (Node::Text(_, false), _) => {
                let value = value_bytes(e, *part);
                (value.clone(), value)
            }
            (Node::Text(_, true), Some((a, b))) => (bytes(a, len, Order::Big), bytes(b, len, Order::Big)),
            (_, Some((a, b))) => (bytes(a << shift, len, order), bytes(b << shift, len, order)),
            (_, None) => (vec![0; len], vec![0; len]),
        };
        low.extend(a);
        high.extend(b);
        if !is_one {
            low.resize(low.len().next_multiple_of(4), 0);
            high.resize(high.len().next_multiple_of(4), 0);
        }
    }
    (low, high)
}
/// The bytes of a key, which may stand further left than its bits need.
pub fn len(part: Part, shift: u32) -> usize {
    (part.bits + shift).div_ceil(8) as usize
}

fn user(comment: Option<&str>, is_open: bool) -> Vec<u8> {
    let mut out = Vec::new();
    if let Some(comment) = comment {
        out.extend([0, (comment.len() + 1) as u8]);
        out.extend(comment.as_bytes());
        out.push(0);
    }
    if is_open {
        out.extend([1, 4]);
        out.extend(1u32.to_ne_bytes());
    }
    out
}

#[derive(Clone, Debug)]
pub struct Interval {
    pub low: u128,
    pub high: u128,
    pub item: Item,
    pub at: Span,
}

/// The elements that go to the kernel.
pub fn items(maker: &mut Maker, shape: &Shape, elems: &[Elem]) -> Result<Vec<Item>> {
    let (intervals, mut out) = split(maker, shape, elems)?;
    if intervals.is_empty() {
        return Ok(out);
    }
    let ranges = spans(shape.set, intervals)?;
    let catch_all = std::mem::take(&mut out);
    lay_out(shape.set, ranges, shape.set.key_len(), shape.created, &mut out);
    out.extend(catch_all);
    Ok(out)
}

/// The elements as ranges of numbers, and those that are none.
pub fn split(maker: &mut Maker, shape: &Shape, elems: &[Elem]) -> Result<(Vec<Interval>, Vec<Item>)> {
    let set = shape.set;
    let is_interval = set.flags & INTERVAL != 0;
    let is_concat = set.key.0.len() > 1;
    let mut out = Vec::new();
    let mut intervals = Vec::new();
    for elem in elems {
        let e = key(maker, &elem.key, &set.key)?;
        if is_wide(&e) && !is_interval {
            let what = "You must add 'flags interval' to your set declaration if you want to add ";
            let part = match &e.node {
                Node::Concat(parts) => parts.iter().find(|p| is_wide(p)).unwrap_or(&e),
                _ => &e,
            };
            let kind = if matches!(part.node, Node::Range(..)) { "range" } else { "prefix" };
            return Err(Trouble::new(part.at, format!("{what}{kind} elements")));
        }
        let mut item = Item { at: elem.key.at, ..Item::default() };
        item.timeout = elem.timeout;
        item.expires = elem.expires;
        item.exprs = elem.counters.iter().filter_map(|s| counting(&s.act)).collect();
        if item.exprs.is_empty() && shape.created {
            item.exprs = set.with.iter().filter_map(|s| counting(&s.act)).collect();
        }
        if set.is_map {
            data(maker, set, elem, &mut item)?;
        } else if elem.data.is_some() {
            return Err(Trouble::new(elem.key.at, "netlink: Error: set is not a map"));
        }
        let comment = elem.comment.as_deref();
        item.user = user(comment, false);
        if matches!(e.node, Node::Any) {
            item.flags = CATCH_ALL;
            out.push(item);
            continue;
        }
        if is_interval && !is_concat {
            // In a set of ranges, numbers of this machine are turned around to have an order.
            let (low, high) = ends(&e, &set.key, set.shift, true);
            intervals.push(Interval {
                low: types::value_of(&low, Order::Big),
                high: types::value_of(&high, Order::Big) | types::most(set.shift),
                item,
                at: elem.key.at,
            });
            continue;
        }
        let (low, high) = ends(&e, &set.key, set.shift, is_interval);
        item.key = low;
        if is_interval {
            item.end = Some(high);
        }
        out.push(item);
    }
    Ok((intervals, out))
}

/// Put ranges in order, and join those that touch where the set allows it.
pub fn spans(set: &Set, mut all: Vec<Interval>) -> Result<Vec<Interval>> {
    let joins = !set.is_map && (set.merge || set.flags & ANONYMOUS != 0);
    all.sort_by_key(|a| a.low);
    let mut out: Vec<Interval> = Vec::new();
    for next in all {
        let Some(last) = out.last_mut() else {
            out.push(next);
            continue;
        };
        let overlaps = next.low <= last.high;
        if joins && (overlaps || last.high.checked_add(1) == Some(next.low)) {
            last.high = last.high.max(next.high);
            continue;
        }
        if overlaps {
            if last.low == next.low && last.high == next.high && last.item.data == next.item.data {
                // The kernel would have the later time.
                (last.item.timeout, last.item.expires) = (next.item.timeout, next.item.expires);
                last.at = next.at;
                continue;
            }
            if (last.low, last.high) != (next.low, next.high) {
                return Err(Trouble::with(next.at, last.at, "conflicting intervals specified"));
            }
            // The kernel refuses two values for one range.
        }
        out.push(next);
    }
    Ok(out)
}

/// The elements of ranges that are in order. In a map, a range that begins where another ends
/// is its end.
pub fn lay_out(set: &Set, ranges: Vec<Interval>, len: usize, created: bool, out: &mut Vec<Item>) {
    // A field that is moved to the right end first fills whole bytes.
    let is_moved = set.flags & ANONYMOUS != 0 && !set.is_map && set.key_of.as_ref().is_some_and(|e| match &make::bottom(e).node {
        Node::Payload(Payload { at, bits, .. }) | Node::Exthdr(Exthdr { at, bits, .. }) => (at + bits) % 8 != 0,
        _ => false,
    });
    // The largest value that the key can have, as it stands in the set. A value that is moved to
    // the left may fill the bytes.
    let has_bits = set.key.0.len() == 1 && !is_moved && !set.key_of.as_ref().is_some_and(moves_left);
    let most = types::most(if has_bits { set.key.first().bits + set.shift } else { len as u32 * 8 });
    let end = |n: u128| Item { key: bytes(n, len, Order::Big), flags: END, ..Item::default() };
    if created && ranges.first().is_some_and(|r| r.low > 0) {
        out.push(end(0));
    }
    let mut ranges = ranges.into_iter().peekable();
    while let Some(mut range) = ranges.next() {
        range.item.key = bytes(range.low, len, Order::Big);
        if range.high >= most {
            let open = user(None, true);
            if !range.item.user.ends_with(&open) {
                range.item.user.extend(open);
            }
            out.push(range.item);
            continue;
        }
        out.push(range.item);
        if !set.is_map || set.flags & ANONYMOUS == 0 || ranges.peek().is_none_or(|n| n.low != range.high + 1) {
            out.push(end(range.high + 1));
        }
    }
}

/// Whether a value is moved to the left before a set is asked.
fn moves_left(e: &Expr) -> bool {
    matches!(&e.node, Node::Binary(op, a, _) if *op == Op::Left || moves_left(a))
}

/// What a map gives for an element.
fn data(maker: &mut Maker, set: &Set, elem: &Elem, item: &mut Item) -> Result<()> {
    let Some(value) = &elem.data else {
        // The kernel says that the value is missing.
        return Ok(());
    };
    if set.object != 0 {
        item.object = match &value.node {
            Node::Text(name, _) | Node::Symbol(name) => Some(name.clone()),
            _ => return Err(Trouble::new(value.at, "invalid object name")),
        };
        return Ok(());
    }
    let ty = set.data.clone().unwrap_or_default();
    if ty.is_verdict() {
        item.data = Some(Data::Verdict(maker.verdict_of(value)?));
        return Ok(());
    }
    if matches!(value.node, Node::Verdict(..)) {
        let what = format!("datatype mismatch, expected {}, expression has type netfilter verdict", ty.about());
        return Err(Trouble::new(value.at, what));
    }
    let value = key(maker, value, &ty)?;
    if is_wide(&value) && !set.data_ranges {
        return Err(Trouble::new(value.at, "Data expression cannot be a range or a prefix here"));
    }
    let (mut low, high) = ends(&value, &ty, 0, false);
    if set.data_ranges {
        low.resize(low.len().next_multiple_of(4), 0);
        low.extend(high);
        low.resize(low.len().next_multiple_of(4), 0);
    }
    item.data = Some(Data::Value(low));
    Ok(())
}

impl Set {
    /// The bytes of the values of a map.
    pub fn data_len(&self) -> usize {
        let Some(data) = &self.data else { return 0 };
        if data.is_verdict() {
            return 0;
        }
        if self.data_ranges { data.len().next_multiple_of(4) * 2 } else { data.len() }
    }
    /// The bytes of a key: as many as it is long, or as many as its parts have together.
    pub fn key_len(&self) -> usize {
        if self.shift == 0 { self.key.len() } else { len(self.key.first(), self.shift) }
    }
}

/// What a set remembers for a listing: the order of its keys, whether ranges are joined, and the
/// expressions behind its types.
pub fn remember(set: &Set) -> Vec<u8> {
    let mut out = Vec::new();
    let word = |out: &mut Vec<u8>, kind: u8, n: u32| {
        out.extend([kind, 4]);
        out.extend(n.to_ne_bytes());
    };
    let is_nameless = set.flags & ANONYMOUS != 0;
    let is_interval = is_nameless && set.flags & INTERVAL != 0;
    word(&mut out, 0, order_number(set.key_of.as_ref(), &set.key, is_interval));
    if set.is_map && set.object == 0 {
        let data = set.data.clone().unwrap_or_default();
        let n = if data.is_verdict() { 0 } else { order_number(set.data_of.as_ref(), &data, false) };
        word(&mut out, 1, n);
    }
    if set.merge && set.flags & INTERVAL != 0 && set.key.0.len() == 1 {
        word(&mut out, 2, 1);
    }
    // A map without a name says nothing of the one field that it is asked with.
    let key_of = set.key_of.as_ref().filter(|_| !(is_nameless && set.is_map && set.key.0.len() == 1));
    if let (Some(Node::Concat(parts)), true) = (key_of.map(|e| &e.node), is_nameless) {
        // What comes after a part whose bytes are turned around first is not described.
        let is_plain = |e: &&Expr| !is_turned(e, set.flags & CONCAT != 0 && !set.is_map);
        let parts: Vec<Expr> = parts.iter().take_while(is_plain).cloned().collect();
        nested(&mut out, 3, &origin(Some(&Expr::typed(Node::Concat(parts), set.key.clone())), &set.key, true));
    } else if set.is_meter && set.key_of.is_none() {
        // A meter does not describe a key that its type says all of.
    } else if !is_nameless || set.is_map || !key_of.is_some_and(|e| is_masked(&e.node)) {
        nested(&mut out, 3, &origin(key_of, &set.key, is_nameless));
    }
    if set.is_map {
        let data = set.data.clone().unwrap_or_default();
        let is_known = is_nameless || data.is_verdict() && set.key_of.is_some();
        nested(&mut out, 4, &origin(set.data_of.as_ref(), &data, is_known));
        word(&mut out, 6, u32::from(set.data_ranges));
    }
    if let Some(comment) = &set.comment {
        out.extend([7, (comment.len() + 1) as u8]);
        out.extend(comment.as_bytes());
        out.push(0);
    }
    out
}
/// The number of the order that a value has: none, that of this machine, or big-endian.
fn order_number(e: Option<&Expr>, ty: &Ty, is_interval: bool) -> u32 {
    let [one] = &ty.0[..] else { return 0 };
    match (one.ty.order, e.map(|e| &e.node)) {
        (Order::Big, _) => 2,
        (Order::Host, _) if is_interval && one.len() == 1 => 2,
        (Order::Host, _) if is_interval && one.len() == 1 => 2,
        (Order::Host, _) => 1,
        (Order::None, None) => 0,
        (Order::None, Some(Node::Payload(_) | Node::Exthdr(_))) => 2,
        (Order::None, Some(Node::Ct(..))) if one.ty.id == 12 => 2,
        (Order::None, Some(_)) => 1 + u32::from(is_interval),
    }
}

/// Whether the bytes of a part of a key are turned around before the set is asked.
fn is_turned(e: &Expr, is_interval: bool) -> bool {
    match make::bottom(e).node {
        Node::Payload(Payload { at, bits, .. }) if (at + bits) % 8 != 0 => make::place(at, bits).1 > 1,
        _ => {
            let part = e.part();
            is_interval && part.ty.order == Order::Host && part.len() > 1 && !part.ty.is_text()
        }
    }
}
/// Whether a mask stands between the packet and what is compared.
fn is_masked(node: &Node) -> bool {
    match node {
        Node::Binary(..) => true,
        Node::Payload(Payload { at, bits, .. }) | Node::Exthdr(Exthdr { at, bits, .. }) => at % 8 != 0 || bits % 8 != 0,
        _ => false,
    }
}

fn nested(out: &mut Vec<u8>, kind: u8, inside: &[u8]) {
    out.extend([kind, inside.len() as u8]);
    out.extend(inside);
}
fn words(list: &[(u8, u32)]) -> Vec<u8> {
    list.iter().flat_map(|(kind, n)| [&[*kind, 4][..], &n.to_ne_bytes()].concat()).collect()
}

/// The expression that a type came from, as its number and what belongs to it.
fn origin(e: Option<&Expr>, ty: &Ty, set_is_nameless: bool) -> Vec<u8> {
    let node = e.map(|e| &e.node);
    let (id, inside) = match node {
        _ if ty.0.len() > 1 => {
            let parts: Vec<Option<&Expr>> = match node {
                None if set_is_nameless => return origin(None, &Ty::default(), false),
                Some(Node::Concat(parts)) => parts.iter().map(Some).collect(),
                _ => {
                    let mut plain = words(&[(0, 13)]);
                    nested(&mut plain, 1, &[&[0, 0][..], &words(&[(0, 4)]), &[1, 0]].concat());
                    return plain;
                }
            };
            let mut inside = Vec::new();
            for (at, part) in parts.into_iter().map(|p| p.map(make::bottom)).enumerate() {
                let one = part.map(|p| origin(Some(p), &make::plain_type(&p.node), set_is_nameless)).unwrap_or_default();
                nested(&mut inside, at as u8, &one);
            }
            (13, inside)
        }
        Some(node) => match describe(node) {
            Some(found) => found,
            None => (4, Vec::new()),
        },
        None if ty.is_verdict() && set_is_nameless => (1, Vec::new()),
        None => (4, Vec::new()),
    };
    let mut out = words(&[(0, id)]);
    nested(&mut out, 1, &inside);
    out
}

fn describe(node: &Node) -> Option<(u32, Vec<u8>)> {
    let plain = |header: &crate::proto::Header, field: usize| {
        let ty = header.fields[field].ty;
        ty.is_integer() || header.id == 18 && header.fields[field].name == "flags"
    };
    Some(match node {
        Node::Payload(p) => {
            let mut list = Vec::new();
            match p.header {
                Some((header, field)) => {
                    list.extend([(0, header.id), (1, field as u32 + 1)]);
                    if plain(header, field) {
                        list.push((4, p.bits));
                    }
                }
                None => {
                    list.extend([(0, 0), (1, 0), (2, p.base + 1), (3, p.at), (4, p.bits)]);
                }
            }
            if let Some(tunnel) = p.tunnel {
                list.push((5, tunnel.id));
            }
            (7, words(&list))
        }
        Node::Exthdr(x) => {
            let first = x.extra.map_or(0, |e| e.first);
            let mut index = first + x.field.unwrap_or(0) as u32;
            if let Some(extra) = x.extra.filter(|e| e.group == crate::proto::TCP_OPTION && e.name.starts_with("sack")) {
                index = sack_index(extra.name, extra.fields[x.field.unwrap_or(0)].name);
            }
            if x.group == crate::proto::DCCP_OPTION {
                index = 1;
            }
            let mut list = Vec::new();
            if x.group == crate::proto::IPV6 {
                list.extend([(1, index), (0, x.extra.map_or(0, |e| e.id))]);
            } else {
                list.extend([(1, index), (2, x.group), (0, u32::from(x.kind))]);
            }
            (8, words(&list))
        }
        Node::Meta(key) => (9, words(&[(0, key.number)])),
        Node::Socket(key, _) => (10, words(&[(0, key.number)])),
        Node::Osf { .. } => (11, Vec::new()),
        Node::Ct(key, dir) => (12, words(&[(0, key.number), (1, dir.map_or(u32::MAX, u32::from))])),
        Node::Numgen { random, modulus, offset } => {
            (23, words(&[(0, u32::from(*random)), (1, *modulus), (2, *offset)]))
        }
        Node::Jhash { modulus, seed, offset, of } => {
            let _ = of;
            (24, words(&[(0, 0), (1, *offset), (2, *modulus), (3, seed.unwrap_or(0)), (4, u32::from(seed.is_some()))]))
        }
        Node::Symhash { modulus, offset } => (24, words(&[(0, 1), (1, *offset), (2, *modulus), (3, 0), (4, 0)])),
        Node::Rt(key) => (25, words(&[(0, key.number)])),
        Node::Fib { result, flags, .. } => (26, words(&[(0, *result), (1, *flags)])),
        Node::Ipsec { out, spnum, key } => (27, words(&[(0, *key), (1, *spnum), (2, u32::from(*out))])),
        _ => return None,
    })
}

/// The place of a field of the option `sack` in the kernel's list of them.
fn sack_index(name: &str, field: &str) -> u32 {
    let n = name.strip_prefix("sack").and_then(|n| n.parse::<u32>().ok()).unwrap_or(0);
    match field {
        "kind" => 0,
        "length" => 1,
        "left" => 2 * n + 2,
        _ => 2 * n + 3,
    }
}

/// The ranges that the elements of a set stand for: where each ends, and its element.
pub type Ranges = std::collections::BTreeMap<u128, (u128, Item)>;

/// Read the ranges of a set back from its elements.
pub fn ranges(items: &[Item]) -> Ranges {
    let mut items: Vec<&Item> = items.iter().filter(|i| i.flags & CATCH_ALL == 0).collect();
    // A range that ends where the next begins has its end first.
    items.sort_by(|a, b| a.key.cmp(&b.key).then((b.flags & END).cmp(&(a.flags & END))));
    let mut out = Ranges::new();
    let mut open: Option<&Item> = None;
    let mut close = |start: &Item, high: u128| {
        out.insert(types::value_of(&start.key, Order::Big), (high, start.clone()));
    };
    for item in items {
        if let Some(start) = open.take() {
            close(start, types::value_of(&item.key, Order::Big).wrapping_sub(1));
        }
        if item.flags & END == 0 {
            open = Some(item);
        }
    }
    if let Some(start) = open {
        close(start, types::most(start.key.len() as u32 * 8));
    }
    out
}

impl Set {
    /// Everything of a set but its elements.
    pub fn head(&self) -> Self {
        Self {
            name: self.name.clone(),
            at: self.at,
            is_map: self.is_map,
            flags: self.flags,
            key: self.key.clone(),
            key_of: self.key_of.clone(),
            data: self.data.clone(),
            data_of: self.data_of.clone(),
            data_ranges: self.data_ranges,
            object: self.object,
            timeout: self.timeout,
            gc: self.gc,
            size: self.size,
            policy: self.policy,
            merge: self.merge,
            is_meter: self.is_meter,
            comment: self.comment.clone(),
            with: self.with.clone(),
            handle: self.handle,
            elems: None,
            elems_at: self.elems_at,
            items: Vec::new(),
            body_at: self.body_at,
            shift: self.shift,
        }
    }
}
