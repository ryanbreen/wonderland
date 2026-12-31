//! What a unit needs, wants, and comes after, as a tree.
use super::{lists, manager::Manager, page, status::Paint, Did, Options};
use crate::safe;
use std::collections::{HashMap, HashSet};

/// The properties that are followed, by the options.
fn followed(o: &Options) -> &'static [&'static str] {
    match () {
        () if o.reverse => &[
            "RequiredBy",
            "RequisiteOf",
            "WantedBy",
            "BoundBy",
            "PartOf",
            "UpheldBy",
        ],
        () if o.after => &["After"],
        () if o.before => &["Before"],
        () => &[
            "Requires",
            "Requisite",
            "Wants",
            "ConsistsOf",
            "BindsTo",
            "Upholds",
        ],
    }
}

/// What is known of the units that were looked at.
#[derive(Default)]
struct Known {
    needs: HashMap<String, Vec<String>>,
    states: HashMap<String, [String; 3]>,
}

impl Known {
    fn needs(&mut self, manager: &mut Manager, o: &Options, name: &str) -> Did<Vec<String>> {
        if let Some(known) = self.needs.get(name) {
            return Ok(known.clone());
        }
        let own = match manager.unit_properties(name) {
            Ok(own) => own,
            Err(e) => {
                return super::manager::refused(
                    format!("Failed to get properties of {}", safe(name)),
                    &e,
                )
            }
        };
        let mut found: Vec<String> = Vec::new();
        for property in followed(o) {
            found.extend(own.words(property).into_iter().map(str::to_owned));
        }
        // Targets, which have more below them, come last.
        let key = |name: &String| (name.ends_with(".target"), name.clone());
        found.sort_by_key(key);
        found.dedup();
        let state = ["ActiveState", "SubState", "LoadState"].map(|p| own.text(p).to_owned());
        self.states.insert(name.into(), state);
        self.needs.insert(name.into(), found.clone());
        Ok(found)
    }

    fn state(&mut self, manager: &mut Manager, o: &Options, name: &str) -> [String; 3] {
        if !self.states.contains_key(name) {
            let _ = self.needs(manager, o, name);
        }
        self.states.get(name).cloned().unwrap_or_default()
    }
}

/// All units that one needs, by the options, without itself.
pub fn needed(manager: &mut Manager, o: &Options, name: &str) -> Did<Vec<String>> {
    let mut known = Known::default();
    let mut all = Vec::new();
    let mut rest = vec![name.to_owned()];
    let mut seen: HashSet<String> = rest.iter().cloned().collect();
    while let Some(next) = rest.pop() {
        for name in known.needs(manager, o, &next)? {
            if seen.insert(name.clone()) {
                if o.all || name.ends_with(".target") {
                    rest.push(name.clone());
                }
                all.push(name);
            }
        }
    }
    all.sort_by(|a, b| lists::by_name(a, b));
    Ok(all)
}

struct Tree<'a> {
    o: &'a Options,
    known: Known,
    paint: Paint,
    plain: bool,
    /// The units above the one that is shown.
    above: Vec<String>,
    /// Those whose needs a plain list has already.
    followed: HashSet<String>,
    out: String,
}

impl Tree<'_> {
    fn below(&mut self, manager: &mut Manager, name: &str, edge: &str) -> Did<()> {
        self.above.push(name.into());
        let needs = self.known.needs(manager, self.o, name)?;
        let last = needs.len().saturating_sub(1);
        let mut loops = false;
        for (n, name) in needs.iter().enumerate() {
            // A plain list has each unit once that was followed, and a tree has none below itself.
            if self.above.contains(name) || self.followed.contains(name) {
                loops = true;
                continue;
            }
            let state = self.known.state(manager, self.o, name);
            if !self.wanted(name, &state) {
                continue;
            }
            self.line(name, &state[0], edge, n == last && !loops);
            if self.o.all || name.ends_with(".target") {
                let bars = match (super::unicode(), n == last) {
                    (_, true) => "  ",
                    (true, false) => "│ ",
                    (false, false) => "| ",
                };
                self.below(manager, name, &format!("{edge}{bars}"))?;
            }
        }
        if loops && !self.plain {
            let branch = if super::unicode() {
                "└─..."
            } else {
                "`-..."
            };
            self.out += &format!("  {edge}{branch}\n");
        }
        self.above.pop();
        if self.plain {
            self.followed.insert(name.into());
        }
        Ok(())
    }

    fn wanted(&self, name: &str, state: &[String; 3]) -> bool {
        let kind = name.rsplit('.').next().unwrap_or_default();
        let of = |list: &[String], word: &str| list.iter().any(|one| one == word);
        (self.o.types.is_empty() || of(&self.o.types, kind))
            && (self.o.states.is_empty() || state.iter().any(|s| of(&self.o.states, s)))
    }

    fn line(&mut self, name: &str, active: &str, edge: &str, last: bool) {
        if self.plain {
            self.out += &format!("  {}\n", safe(name));
            return;
        }
        let branch = match (super::unicode(), last) {
            (true, true) => "└─",
            (true, false) => "├─",
            (false, true) => "`-",
            (false, false) => "|-",
        };
        let mark = self.paint.state(active, super::status::mark(active));
        self.out += &format!("{mark} {edge}{branch}{}\n", safe(name));
    }
}

pub fn dependencies(o: &Options, words: &[&str]) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    let names = if words.is_empty() {
        vec!["default.target".to_owned()]
    } else {
        manager.names(o, words, "service")?
    };
    let mut tree = Tree {
        o,
        known: Known::default(),
        paint: Paint::new(),
        plain: o.plain
            || !o.types.is_empty()
            || !o.states.is_empty()
            || o.output.starts_with("json"),
        above: Vec::new(),
        followed: HashSet::new(),
        out: String::new(),
    };
    for (n, name) in names.iter().enumerate() {
        if n > 0 {
            tree.out.push('\n');
        }
        tree.out += &format!("{}\n", safe(name));
        tree.above.clear();
        tree.followed.clear();
        tree.below(&mut manager, name, "")?;
    }
    page(o, &tree.out)?;
    Ok(0)
}
