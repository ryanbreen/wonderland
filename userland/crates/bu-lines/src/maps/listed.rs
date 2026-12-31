//! The mappings as dictionaries, for scripts that keep one and put it back. Vim's reference
//! manual, builtin.txt, maparg(), maplist(), and mapset(); the modes and their order are
//! measured.
use super::{shown, Mapping, Tables, MODES};
use crate::{
    editing::{dictionary, item},
    value::Value,
    Editor, Result,
};
use std::{cmp::Reverse, collections::BTreeMap};
use Value::{Number, Text};

const MISSING: &str = "E460: Entries missing in mapset() dict argument";

/// What Vim has for each of the modes, in the order of MODES.
const BITS: [i64; 8] = [1, 2, 64, 4, 16, 8, 32, 128];
/// The modes of abbreviations.
const SHORT: &[u8] = b"ic";

/// The modes of some mappings as a listing shows them.
pub(super) fn signs(modes: &[u8]) -> String {
    let has = |mode: u8| modes.contains(&mode);
    let mut out = String::new();
    if b"nxso".iter().all(|mode| has(*mode)) {
        out.push(' ');
    } else {
        out.extend(
            b"no"
                .iter()
                .filter(|mode| has(**mode))
                .map(|b| char::from(*b)),
        );
        match (has(b'x'), has(b's')) {
            (true, true) => out.push('v'),
            (true, _) => out.push('x'),
            (_, true) => out.push('s'),
            _ => {}
        }
    }
    match (has(b'i'), has(b'c')) {
        (true, true) => out.push('!'),
        (true, _) => out.push('i'),
        (_, true) => out.push('c'),
        _ => {}
    }
    out.extend(
        b"lt"
            .iter()
            .filter(|mode| has(**mode))
            .map(|b| char::from(*b)),
    );
    out
}
/// The modes that a text such as that of signs() means.
fn modes_of(signs: &[u8]) -> Vec<u8> {
    let all = |sign: &u8| match sign {
        b' ' => &b"nxso"[..],
        b'v' => b"xs",
        b'!' => b"ic",
        sign => {
            let at = MODES.iter().position(|mode| mode == sign);
            at.map_or(&b""[..], |at| &MODES[at..=at])
        }
    };
    match signs {
        [] => b"nxso".to_vec(),
        signs => signs.iter().flat_map(all).copied().collect(),
    }
}

impl Editor {
    /// What maparg() and maplist() say of a mapping.
    fn map_known(&self, keys: &[u8], to: &Mapping, modes: &[u8], own: bool, short: bool) -> Value {
        let names = if short { SHORT } else { MODES };
        let bits = names.iter().filter(|mode| modes.contains(mode));
        let bits = bits.filter_map(|mode| MODES.iter().position(|known| known == mode));
        let on = |on: bool| Value::from(on);
        dictionary([
            ("lhs", Text(shown(keys))),
            ("lhsraw", Text(keys.to_vec())),
            ("rhs", Text(to.shown())),
            ("silent", on(to.silent)),
            ("noremap", on(!to.again)),
            ("script", on(to.local)),
            ("expr", on(to.expression)),
            ("buffer", on(own)),
            ("nowait", on(to.now)),
            ("abbr", on(short)),
            ("mode", Text(signs(modes).into())),
            ("mode_bits", Number(bits.map(|at| BITS[at]).sum())),
            ("sid", Number(to.script as i64)),
            ("scriptversion", Number(self.language_of(to.script))),
            ("lnum", Number(to.row as i64)),
        ])
    }
    /// All mappings or abbreviations: those of the file first, then those for all files.
    pub(crate) fn maps_known(&self, short: bool) -> Value {
        let names = if short { SHORT } else { MODES };
        let own = self.maps.own.get(&self.number);
        let mut all = Vec::new();
        for (tables, own) in own
            .map(|own| (own, true))
            .into_iter()
            .chain([(&self.maps.all, false)])
        {
            // One command made those of several modes.
            let mut lines: BTreeMap<_, (Vec<u8>, &Mapping)> = BTreeMap::new();
            for (place, table) in tables.of(short).iter().enumerate() {
                for (keys, to) in table {
                    let first = keys.first().filter(|_| !short);
                    let key = (first, Reverse(to.made), keys);
                    let line = lines.entry(key).or_insert((Vec::new(), to));
                    line.0.push(names[place]);
                }
            }
            for ((_, _, keys), (modes, to)) in lines {
                all.push(self.map_known(keys, to, &modes, own, short));
            }
        }
        all.into()
    }
    /// The mapping of a mode as a dictionary, with all modes that the same command made it for.
    pub(crate) fn map_as_dict(&self, mode: u8, keys: &[u8], short: bool) -> Option<Value> {
        let names = if short { SHORT } else { MODES };
        let place = names.iter().position(|own| *own == mode)?;
        let own = self.maps.own.get(&self.number);
        let tables: [(Option<&Tables>, bool); 2] = [(own, true), (Some(&self.maps.all), false)];
        tables.into_iter().find_map(|(tables, own)| {
            let tables = tables?.of(short);
            let to = tables[place].get(keys)?;
            let same = |at: &usize| tables[*at].get(keys).is_some_and(|own| own.made == to.made);
            let modes: Vec<u8> = (0..names.len()).filter(same).map(|at| names[at]).collect();
            Some(self.map_known(keys, to, &modes, own, short))
        })
    }

    /// mapset(): put a mapping back that one of the others gave.
    pub(crate) fn set_map(&mut self, given: &[Value]) -> Result<Value> {
        let (modes, short, dict) = match given {
            [dict @ Value::Dict(_)] => {
                let mode = item(dict, "mode").ok_or(MISSING)?.text()?;
                let short = item(dict, "abbr").ok_or(MISSING)?.is_true()?;
                (mode, short, dict)
            }
            [mode, short, dict @ Value::Dict(_)] => (mode.text()?, short.is_true()?, dict),
            [_, _, _] => return Err("E1206: Dictionary required for argument 3"),
            _ => return Err("E1206: Dictionary required for argument 1"),
        };
        let part = |name: &str| item(dict, name);
        let on = |name: &str| part(name).map_or(Ok(false), |on| on.is_true());
        let (lhs, raw, rhs) = (part("lhs"), part("lhsraw"), part("rhs"));
        let (Some(keys), Some(rhs)) = (raw.clone().or(lhs), rhs) else {
            return Err(MISSING);
        };
        let keys = match raw {
            Some(raw) => raw.text()?,
            None => self.maps.keys(&keys.text()?, self.script),
        };
        if keys.is_empty() {
            return Err(MISSING);
        }
        let script = part("sid").map_or(Ok(0), |sid| sid.number())?.max(0) as usize;
        let rhs = rhs.text()?;
        let to = Mapping {
            keys: match rhs.eq_ignore_ascii_case(b"<nop>") {
                true => Vec::new(),
                false => self.maps.keys(&rhs, script),
            },
            again: !on("noremap")?,
            local: on("script")?,
            silent: on("silent")?,
            expression: on("expr")?,
            now: on("nowait")?,
            script,
            row: part("lnum").map_or(Ok(0), |row| row.number())?.max(0) as usize,
            made: self.maps.made,
        };
        self.maps.made += 1;
        let own = on("buffer")?;
        let names = if short { SHORT } else { MODES };
        let modes = modes_of(&modes);
        let tables = match own {
            true => self.maps.own.entry(self.number).or_default(),
            false => &mut self.maps.all,
        };
        for (place, table) in tables.of_mut(short).iter_mut().enumerate() {
            if modes.contains(&names[place]) {
                table.insert(keys.clone(), to.clone());
            }
        }
        Ok(Number(0))
    }
}
