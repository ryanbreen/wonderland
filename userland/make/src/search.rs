//! Finds a pattern rule for a file that has no recipe, and puts the suffix rules among them.
use bu_messages::tr;
use crate::text::seen;
use crate::{
    builtin,
    files::{Dep, FileId, Line, Recipe, Rule},
    reader::{directory_for, fill_behind, search_path, Word},
    text::{find_outside, is_space, slashes_before, split_directory, trim_start, words, Pattern, Str},
    vars::{Automatic, Frame},
    Make, Res,
};
use std::rc::Rc;

/// The rule that a search found, with the rules for the files in between.
pub struct Match {
    rule: usize,
    target: usize,
    stem: Str,
    directory: Str,
    needs: Vec<Need>,
    /// All rules in it, in the order of their numbers.
    rules: Vec<usize>,
}

/// What a search found for a name. It holds for the same name again while the rules in it are
/// free, and those that it had to leave out are not.
pub struct Known {
    found: Rc<Match>,
    avoided: Vec<usize>,
}
struct Need {
    name: Str,
    plain: bool,
    order: bool,
    wait: bool,
    through: Option<Rc<Match>>,
    /// Only an old rule of the search lets it pass.
    vague: bool,
}

/// Which rules can match a name, by the last character of their patterns.
#[derive(Default)]
pub struct Index {
    ends: Vec<Vec<usize>>,
    /// Those that end in the `%`.
    open: Vec<usize>,
    /// How many rules it has. More of them need a new one.
    rules: usize,
}

fn builtin_recipe(text: &str) -> Rc<Recipe> {
    let lines = text.split('\n').map(|line| Line { text: line.as_bytes().into(), number: 0 }).collect();
    Rc::new(Recipe { file: None, lines, prefix: b'\t' })
}

impl Make {
    /// After the makefiles: turn the suffix rules into pattern rules, and add the ones that
    /// everybody has.
    pub fn finish_rules(&mut self) {
        let suffixes: Vec<Str> = match self.names.get(&b".SUFFIXES"[..]).copied() {
            Some(file) => {
                let mut deps = Vec::new();
                for item in &self.files[file].items {
                    if let crate::files::Added::Deps(some) = item {
                        deps.extend(some.iter().map(|dep| self.files[dep.file].name.clone()));
                    }
                }
                deps
            }
            None => Vec::new(),
        };
        self.suffixes = suffixes.clone();
        let places: crate::text::Map<Str, usize> = suffixes.iter().enumerate().rev().map(|(at, name)| (name.clone(), at)).collect();
        // Each is the places of its suffixes, where nothing comes before the first one.
        let mut found: Vec<(usize, usize, Rc<Recipe>)> = Vec::new();
        let mut plain = Vec::new();
        for file in self.files.iter().filter(|file| file.name.starts_with(b".")) {
            let whole = places.get(&file.name).map(|&from| (from, 0));
            let mut pairs = (1..file.name.len()).filter(|&at| file.name[at] == b'.').filter_map(|at| {
                let (&from, &to) = (places.get(&file.name[..at])?, places.get(&file.name[at..])?);
                Some((from, to + 1))
            });
            let Some((from, to)) = whole.or_else(|| pairs.next()) else { continue };
            let bare = file.items.iter().all(|item| matches!(item, crate::files::Added::Deps(deps) if deps.is_empty()));
            let Some(recipe) = &file.recipe else {
                if to > 0 && !bare && !self.posix {
                    self.say_at(None, &tr!("warning: ignoring prerequisites on suffix rule definition"));
                }
                continue;
            };
            // A rule of one suffix loses them without a word.
            if to > 0 && !bare {
                // For POSIX it is a rule for a file with this name, and nothing else.
                if self.posix {
                    plain.push((from, to));
                    continue;
                }
                let place = recipe.place(recipe.first_line());
                self.say_at(Some(&place), &tr!("warning: ignoring prerequisites on suffix rule definition"));
            }
            found.push((from, to, recipe.clone()));
        }
        let own: crate::text::Set<(usize, usize)> = found.iter().map(|&(from, to, _)| (from, to)).chain(plain).collect();
        if !self.options.no_builtin_rules {
            for (from, to, recipe) in builtin::SUFFIX_RULES {
                let Some(&start) = places.get(from.as_bytes()) else { continue };
                let end = if to.is_empty() { Some(0) } else { places.get(to.as_bytes()).map(|at| at + 1) };
                let Some(end) = end else { continue };
                if !own.contains(&(start, end)) {
                    found.push((start, end, builtin_recipe(recipe)));
                }
            }
        }
        found.sort_by_key(|&(from, to, _)| (from, to));
        let mut found = found.into_iter().peekable();
        let simple = |target: Vec<u8>, dep: Option<Vec<u8>>, recipe: Option<Rc<Recipe>>| Rule {
            targets: vec![(target.as_slice().into(), Pattern::new(&target))],
            deps: dep.into_iter().map(|dep| crate::files::RuleDep { text: dep.into(), plain: false, order: false, wait: false }).collect(),
            later: None,
            recipe,
            terminal: false,
            busy: false,
        };
        for (at, suffix) in suffixes.iter().enumerate() {
            let named = [b"%", &suffix[..]].concat();
            // It has no recipe, and says that such a name is of a kind of its own.
            self.add_rule(simple(named.clone(), None, None), false);
            while let Some((_, to, recipe)) = found.next_if(|&(from, ..)| from == at) {
                let target = match to {
                    0 => b"%".to_vec(),
                    to if *suffixes[to - 1] == *b".a" => {
                        self.add_rule(simple(b"(%.o)".to_vec(), Some(named.clone()), Some(recipe.clone())), false);
                        [b"%", &suffixes[to - 1][..]].concat()
                    }
                    to => [b"%", &suffixes[to - 1][..]].concat(),
                };
                self.add_rule(simple(target, Some(named.clone()), Some(recipe)), false);
            }
        }
        if !self.options.no_builtin_rules {
            for (target, terminal, deps, recipe) in builtin::PATTERN_RULES {
                let deps = self.rule_deps(deps.as_bytes());
                let mut rule = simple(target.into(), None, Some(builtin_recipe(recipe)));
                rule.terminal = terminal;
                rule.deps = deps;
                self.add_rule(rule, false);
            }
        }
    }

    /// Look in the search paths for a file that is not where its name says. The answer is also
    /// whether it stays there, since `GPATH` has the very directory of the search path.
    pub fn search_paths(&mut self, name: &[u8]) -> Option<(Str, bool)> {
        if name.starts_with(b"/") || (self.vpaths.is_empty() && self.general_path.is_empty()) {
            return None;
        }
        let directories: Vec<Str> = self
            .vpaths
            .iter()
            .filter(|(_, pattern, _)| pattern.matches(name))
            .flat_map(|(_, _, directories)| directories.iter().cloned())
            .chain(self.general_path.iter().cloned())
            .collect();
        for directory in directories {
            let path = [&directory[..], name].join(&b'/');
            if self.tree.exists(&path) {
                return Some((path.into(), self.kept_path.contains(&directory)));
            }
        }
        None
    }

    /// Find the file that `-lNAME` stands for, and whether it stays there.
    pub fn library(&mut self, name: &[u8]) -> Option<(Str, bool)> {
        let base = name.strip_prefix(b"-l")?;
        let patterns = self.expand_name(b".LIBPATTERNS").unwrap_or_default();
        for pattern in words(&patterns) {
            let pattern = Pattern::new(pattern);
            if pattern.is_plain() {
                continue;
            }
            let mut file = Vec::new();
            pattern.fill(base, &mut file);
            if self.tree.exists(&file) {
                return Some((file.into(), false));
            }
            if let Some(path) = self.search_paths(&file) {
                return Some(path);
            }
            for directory in [&b"/lib/"[..], b"/usr/lib/", b"/usr/local/lib/"] {
                let path = [directory, &file].concat();
                if self.tree.exists(&path) {
                    return Some((path.into(), false));
                }
            }
        }
        None
    }

    /// The general search path, from the variable `VPATH`.
    pub fn read_general_path(&mut self) -> Res<()> {
        let value = self.expand_name(b"VPATH")?;
        self.general_path = search_path(&value);
        let value = self.expand_name(b"GPATH")?;
        self.kept_path = search_path(&value);
        Ok(())
    }

    fn index_rules(&mut self) {
        if self.index.rules == self.rules.len() && !self.index.ends.is_empty() {
            return;
        }
        let mut index = Index { ends: vec![Vec::new(); 256], open: Vec::new(), rules: self.rules.len() };
        for (at, rule) in self.rules.iter().enumerate() {
            for (_, pattern) in &rule.targets {
                let list = match pattern.after.as_ref().and_then(|after| after.last()) {
                    Some(&last) => &mut index.ends[usize::from(last)],
                    None => &mut index.open,
                };
                if list.last() != Some(&at) {
                    list.push(at);
                }
            }
        }
        self.index = index;
    }

    /// Give a file the recipe and the prerequisites of a pattern rule that fits.
    pub fn search_rule(&mut self, file: FileId, depth: u32) -> Res<bool> {
        self.index_rules();
        self.impossible.clear();
        self.known.clear();
        self.avoided.clear();
        self.sought = Some(file);
        let name = self.files[file].kept_name().clone();
        self.debug(depth, 'i', || tr!("Looking for an implicit rule for '%s'.", seen(&name)));
        let mut found = self.find_rule(&name, depth, 0)?;
        if found.is_none() {
            if let Some((library, member)) = crate::archive::parts(&name) {
                let member = [b"(", member, b")"].concat();
                self.archive = Some(library.into());
                let again = self.find_rule(&member, depth, 0);
                self.archive = None;
                found = again?;
            }
        }
        match found {
            Some(found) => {
                self.debug(depth, 'i', || self.found_text(&found, &name));
                self.apply(file, &found);
                self.known.clear();
                Ok(true)
            }
            None => {
                self.debug(depth, 'i', || tr!("No implicit rule found for '%s'.", seen(&name)));
                Ok(false)
            }
        }
    }

    fn found_text(&self, found: &Match, name: &[u8]) -> bu_messages::Message {
        tr!("Found implicit rule '%s' for '%s'.", seen(self.rule_text(found.rule)), seen(name))
    }

    /// A rule as the makefile would have it, without its recipe.
    pub fn rule_text(&self, at: usize) -> Vec<u8> {
        let rule = &self.rules[at];
        let mut out = Vec::new();
        for (at, (text, _)) in rule.targets.iter().enumerate() {
            if at > 0 {
                out.push(b' ');
            }
            out.extend_from_slice(text);
        }
        out.extend_from_slice(if rule.terminal { b"::" } else { b":" });
        if let Some(later) = &rule.later {
            out.push(b' ');
            out.extend_from_slice(later);
        }
        for dep in rule.deps.iter().filter(|dep| !dep.order) {
            out.push(b' ');
            out.extend_from_slice(&dep.text);
        }
        let mut orders = rule.deps.iter().filter(|dep| dep.order).peekable();
        if orders.peek().is_some() {
            out.extend_from_slice(b" |");
        }
        for dep in orders {
            out.push(b' ');
            out.extend_from_slice(&dep.text);
        }
        out
    }

    fn find_rule(&mut self, name: &[u8], depth: u32, inside: u32) -> Res<Option<Match>> {
        let doubted = std::mem::replace(&mut self.doubted, false);
        let mut found = self.find_rule_with(name, depth, inside, false)?;
        if found.is_none() && self.doubted {
            // Older ones took any name that the makefile has.
            self.debug(depth, 'i', || tr!("Searching for a compatibility rule for '%s'.", seen(name)));
            found = self.find_rule_with(name, depth, inside, true)?;
        }
        self.doubted = doubted;
        Ok(found)
    }

    /// Find a rule for a file in between. A name that many rules need is searched for once.
    fn find_through(&mut self, name: &Str, depth: u32, inside: u32) -> Res<Option<Rc<Match>>> {
        if let Some(known) = self.known.get(name).filter(|_| !self.options.debug.implicit) {
            let busy = |at: &usize| self.rules[*at].busy;
            if known.avoided.iter().all(busy) && !known.found.rules.iter().any(busy) {
                self.avoided.extend(known.avoided.iter().copied());
                return Ok(Some(known.found.clone()));
            }
        }
        let outer = std::mem::take(&mut self.avoided);
        let found = self.find_rule(name, depth, inside)?.map(Rc::new);
        // A rule that this search itself was going through would be left out again.
        let avoided: Vec<usize> = self.avoided.iter().copied().filter(|&at| self.rules[at].busy).collect();
        self.avoided = outer;
        self.avoided.extend(avoided.iter().copied());
        if let Some(found) = &found {
            self.known.insert(name.clone(), Known { found: found.clone(), avoided });
        }
        Ok(found)
    }

    fn find_rule_with(&mut self, name: &[u8], depth: u32, inside: u32, any: bool) -> Res<Option<Match>> {
        let depth = depth + 1;
        // The length of the stem, the rule, and which of its targets fits.
        let mut candidates: Vec<(usize, usize, usize)> = Vec::new();
        let mut special = false;
        let last = name.last().map_or(0, |&last| usize::from(last));
        if inside > 0 && self.options.debug.implicit {
            for at in 0..self.rules.len() {
                if self.rules[at].busy {
                    self.debug(depth, 'i', || tr!("Avoiding implicit rule recursion for rule '%s'.", seen(self.rule_text(at))));
                }
            }
        }
        for &at in self.index.ends[last].iter().chain(&self.index.open) {
            let rule = &self.rules[at];
            if rule.busy {
                self.avoided.insert(at);
                continue;
            }
            for (which, (text, pattern)) in rule.targets.iter().enumerate() {
                let (directory, base) = directory_for(text, name);
                let Some(stem) = pattern.stem(base) else { continue };
                if stem.is_empty() {
                    continue;
                }
                if text[..] != *b"%" {
                    special = true;
                }
                if rule.recipe.is_some() {
                    candidates.push((stem.len() + directory.len(), at, which));
                }
            }
        }
        if special {
            candidates.retain(|&(_, at, which)| self.rules[at].terminal || self.rules[at].targets[which].0[..] != *b"%");
        }
        if candidates.is_empty() {
            return Ok(None);
        }
        candidates.sort_unstable();
        for harder in [false, true] {
            if harder {
                self.debug(depth, 'i', || tr!("Trying harder."));
            }
            for &(_, at, which) in &candidates {
                if harder && self.rules[at].terminal {
                    continue;
                }
                if let Some(found) = self.try_rule(name, at, which, (harder, any), depth, inside)? {
                    return Ok(Some(found));
                }
            }
        }
        Ok(None)
    }

    fn try_rule(&mut self, name: &[u8], at: usize, which: usize, (harder, any): (bool, bool), depth: u32, inside: u32) -> Res<Option<Match>> {
        let rule = &self.rules[at];
        let (text, pattern) = &rule.targets[which];
        let (directory, base) = directory_for(text, name);
        let stem: Str = pattern.stem(base).unwrap_or(b"").into();
        let directory: Str = directory.into();
        self.debug(depth, 'i', || tr!("Trying pattern rule '%s' with stem '%s'.", seen(self.rule_text(at)), seen(&stem)));
        let mut needs: Vec<Need> = Vec::with_capacity(rule.deps.len());
        for dep in &rule.deps {
            let name = fill_behind(&dep.text, &directory, &stem);
            needs.push(Need { name: name.into(), plain: dep.plain, order: dep.order, wait: dep.wait, vague: false, through: None });
        }
        // What is expanded once more comes word by word, and only as long as all before it is there.
        let later = rule.later.clone();
        let mut rest: &[u8] = later.as_deref().unwrap_or_default();
        let (mut order, mut wait) = (false, false);
        let mut place = 0;
        loop {
            if place == needs.len() {
                rest = trim_start(rest);
                if rest.is_empty() {
                    break;
                }
                let end = find_outside(rest, |at, byte| is_space(byte) && slashes_before(rest, at) % 2 == 0).unwrap_or(rest.len());
                let (word, tail) = rest.split_at(end);
                rest = tail;
                for word in crate::reader::needs(&self.expand_need(name, word, [&directory[..], &stem[..]].concat(), inside == 0)?) {
                    match word {
                        Word::Bar => order = true,
                        Word::Name(word) if word == b".WAIT" => wait = true,
                        Word::Name(word) => {
                            let name = fill_behind(&word, &directory, &stem);
                            let plain = Pattern::new(&word).is_plain();
                            let wait = std::mem::take(&mut wait);
                            needs.push(Need { name: crate::text::without_dot(&name).into(), plain, order, wait, vague: false, through: None });
                        }
                    }
                }
                continue;
            }
            let need = needs[place].name.clone();
            place += 1;
            if self.impossible.contains(&need) {
                self.debug(depth, 'i', || {
                    tr!("Rejecting rule '%s' due to impossible implicit prerequisite '%s'.", seen(self.rule_text(at)), seen(&need))
                });
                return Ok(None);
            }
            let plain = needs[place - 1].plain;
            self.debug(depth, 'i', || match plain {
                true => tr!("Trying rule prerequisite '%s'.", seen(&need)),
                false => tr!("Trying implicit prerequisite '%s'.", seen(&need)),
            });
            let known = self.names.get(&need).copied();
            let explicit = known.is_some_and(|file| {
                // An entry of a double-colon rule stands under no name.
                let own = if inside == 0 { self.sought } else { self.names.get(name).copied() };
                let flags = &self.files[file].flags;
                flags.target || flags.phony || flags.chained || own.is_some_and(|own| self.files[own].names(file))
            });
            if explicit {
                self.debug(depth, 'i', || tr!("'%s' ought to exist.", seen(&need)));
                continue;
            }
            if self.tree.exists(&need) || self.search_paths(&need).is_some() || self.library(&need).is_some() {
                self.debug(depth, 'i', || tr!("Found '%s'.", seen(&need)));
                continue;
            }
            let mentioned = known.is_some_and(|file| self.files[file].flags.mentioned);
            if mentioned && any {
                self.debug(depth, 'i', || tr!("Using compatibility rule '%s' due to '%s'.", seen(self.rule_text(at)), seen(&need)));
                needs[place - 1].vague = true;
                continue;
            }
            if mentioned {
                self.doubted = true;
                self.debug(depth, 'i', || {
                    tr!("Prerequisite '%s' of rule '%s' does not qualify as ought to exist.", seen(&need), seen(self.rule_text(at)))
                });
            }
            if !harder {
                self.debug(depth, 'i', || tr!("Not found '%s'.", seen(&need)));
                return Ok(None);
            }
            self.debug(depth, 'i', || {
                let explicit = known.is_some_and(|file| self.files[file].flags.explicit);
                match explicit {
                    true => tr!("Looking for a rule with explicit file '%s'.", seen(&need)),
                    false => tr!("Looking for a rule with intermediate file '%s'.", seen(&need)),
                }
            });
            self.rules[at].busy = true;
            let through = self.find_through(&need, depth, inside + 1);
            self.rules[at].busy = false;
            let through = through?;
            self.debug(depth, 'i', || match &through {
                Some(found) => self.found_text(found, &need),
                None => tr!("No implicit rule found for '%s'.", seen(&need)),
            });
            let Some(through) = through else {
                if !mentioned {
                    self.impossible.insert(need.clone());
                }
                self.debug(depth, 'i', || {
                    tr!("Rejecting rule '%s' due to impossible prerequisite '%s'.", seen(self.rule_text(at)), seen(&need))
                });
                return Ok(None);
            };
            needs[place - 1].through = Some(through);
        }
        let mut rules = vec![at];
        needs.iter().filter_map(|need| need.through.as_ref()).for_each(|through| rules.extend_from_slice(&through.rules));
        rules.sort_unstable();
        rules.dedup();
        Ok(Some(Match { rule: at, target: which, stem, directory, needs, rules }))
    }

    /// Expand one word of the prerequisites of a rule for this name. Only the file that the search
    /// is for has variables of its own by now.
    fn expand_need(&mut self, name: &[u8], word: &[u8], stem: Vec<u8>, first: bool) -> Res<Vec<u8>> {
        let (at, percent) = self.archive_names(name);
        let automatic = Automatic { at, percent, star: stem.into(), ..Automatic::default() };
        let scope = self.sought.filter(|_| first).and_then(|file| self.files[file].scope.clone());
        self.frames.push(Frame::Target(Box::new(automatic), scope));
        let text = self.expand(word);
        self.frames.pop();
        text
    }

    /// `$@` and `$%` for a name.
    fn archive_names(&self, name: &[u8]) -> (Str, Str) {
        if let (Some(library), Some(member)) = (&self.archive, name.strip_prefix(b"(").and_then(|name| name.strip_suffix(b")"))) {
            return (library.clone(), member.into());
        }
        match crate::archive::parts(name) {
            Some((library, member)) => (library.into(), member.into()),
            None => (name.into(), Str::from(&b""[..])),
        }
    }

    /// Put what a search found into the file, and into those in between.
    fn apply(&mut self, file: FileId, found: &Match) {
        // With its recipe it is known, also where it is in between for itself.
        let recipe = self.rules[found.rule].recipe.clone();
        self.files[file].recipe = recipe;
        let mut deps = Vec::with_capacity(found.needs.len());
        for need in &found.needs {
            let dep = self.file(&need.name);
            if let Some(through) = &need.through {
                let file = &mut self.files[dep];
                (file.flags.searched, file.flags.chained) = (true, true);
                file.flags.mentioned |= need.plain;
                file.flags.explicit |= need.plain;
                file.flags.settled |= file.items.is_empty();
                if self.files[dep].recipe.is_none() {
                    self.apply(dep, through);
                }
                let flags = &mut self.files[dep].flags;
                flags.intermediate |= !flags.explicit && !flags.target && !flags.not_intermediate && !self.none_intermediate;
                flags.secondary |= self.all_secondary && !need.plain;
            } else if need.vague {
                let flags = &mut self.files[dep].flags;
                flags.intermediate |= !flags.explicit && !flags.target && !flags.not_intermediate && !self.none_intermediate;
            }
            deps.push(Dep { file: dep, order: need.order, wait: need.wait, newer: false, hidden: false, joined: false });
        }
        let rule = &self.rules[found.rule];
        let pattern = rule.targets[found.target].0.clone();
        let mut peers = Vec::new();
        if rule.targets.len() > 1 {
            for (at, (text, pattern)) in rule.targets.iter().enumerate().rev().filter(|&(at, _)| at != found.target) {
                debug_assert!(at != found.target);
                let mut name = if text.contains(&b'/') { Vec::new() } else { found.directory.to_vec() };
                pattern.fill(&found.stem, &mut name);
                peers.push((name, text.clone()));
            }
        }
        let stem: Str = [&found.directory[..], &found.stem[..]].concat().into();
        // Those of a search for another target were a guess.
        self.files[file].peers.clear();
        let mut precious_peers = Vec::new();
        for (name, pattern) in peers {
            let peer = self.file(&name);
            precious_peers.push((peer, pattern));
            self.files[file].peers.push(peer);
            self.files[file].flags.peered = true;
            if self.files[peer].recipe.is_none() {
                self.files[peer].peers.push(file);
                self.files[peer].flags.peered = true;
            }
        }
        // A file has the marks that special targets give to the pattern of its rule.
        let (precious, kept) = (self.precious_patterns.contains(&pattern), self.not_intermediate_patterns.contains(&pattern));
        for (peer, pattern) in precious_peers {
            self.files[peer].flags.precious |= self.precious_patterns.contains(&pattern);
        }
        let file = &mut self.files[file];
        file.flags.precious |= precious;
        file.flags.not_intermediate |= kept;
        deps.append(&mut file.deps);
        file.deps = deps;
        file.stem = Some(stem);
        file.pattern = Some(pattern);
    }

    /// The stem of a target that an explicit rule makes: its name without a known suffix.
    pub fn plain_stem(&self, name: &[u8]) -> Str {
        let base = split_directory(name).1.len();
        let known = |suffix: &&Str| suffix.len() < base && name.ends_with(suffix);
        if let Some(suffix) = self.suffixes.iter().find(known) {
            return name[..name.len() - suffix.len()].into();
        }
        Str::from(&b""[..])
    }
}
