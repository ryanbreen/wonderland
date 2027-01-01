//! The rules and variables that -p shows, in the form of a makefile.
use crate::{
    files::{FileId, Recipe, Stamp, State, Status},
    text::Str,
    vars::{Origin, Own, Var},
    Make,
};
use bu_messages::{tr, tr_bytes};
use bu_time::{Timestamp, Zone};
use std::borrow::Cow;

/// The second and nanosecond that a dry run gives to files, as GNU make shows them.
const NEWEST: (i64, u32) = ((1 << 34) - 1, 107_374_182);

fn origin_text(var: &Var) -> Cow<'static, str> {
    match var.origin {
        Origin::Default => tr!("default"),
        Origin::Environment => tr!("environment"),
        Origin::File => tr!("makefile"),
        Origin::EnvironmentOverride => tr!("environment under -e"),
        Origin::Command => tr!("command line"),
        Origin::Override => tr!("'override' directive"),
        Origin::Automatic => tr!("automatic"),
    }
}

fn place_text(file: &[u8], line: u32) -> Vec<u8> {
    tr_bytes!(" (from '%s', line %lu)", file, line.to_string())
}

fn add(out: &mut Vec<u8>, parts: &[&[u8]]) {
    parts.iter().for_each(|part| out.extend_from_slice(part));
    out.push(b'\n');
}

/// A variable, with something in front of its name or of all its lines.
fn variable(out: &mut Vec<u8>, before: &[u8], name: &[u8], var: &Var) {
    let from = var.place.as_ref().filter(|place| !place.file.is_empty()).map(|place| place_text(&place.file, place.line));
    let private: &[u8] = if var.private { b" private" } else { b"" };
    add(out, &[b"# ", origin_text(var).as_bytes(), private, &from.unwrap_or_default()]);
    if var.recursive && var.value.contains(&b'\n') {
        add(out, &[before, b"define ", name]);
        for line in var.value.split(|&byte| byte == b'\n') {
            add(out, &[before, line]);
        }
        add(out, &[before, b"endef"]);
        return;
    }
    let value = if var.recursive { var.value.to_vec() } else { crate::vars::doubled(&var.value) };
    let sign: &[u8] = match (var.append, var.recursive) {
        (true, _) => b" += ",
        (_, true) => b" = ",
        (_, false) => b" := ",
    };
    add(out, &[before, name, sign, &value]);
}

fn recipe_text(out: &mut Vec<u8>, recipe: &Recipe) {
    let from = match &recipe.file {
        Some(file) => tr_bytes!(" (from '%s', line %lu):", file, recipe.first_line().to_string()),
        None => tr_bytes!(" (built-in):"),
    };
    add(out, &[&tr_bytes!("#  recipe to execute"), &from]);
    for line in &recipe.lines {
        add(out, &[b"\t", &line.text]);
    }
}

impl Make {
    pub fn print_database(&mut self) {
        let zone = Zone::load(std::env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc());
        let seconds = crate::tree::now() / 1_000_000_000;
        let date = Timestamp::new(seconds, 0).ok().and_then(|time| zone.format(time, "%a %b %e %H:%M:%S %Y").ok()).unwrap_or_default();
        let mut out = Vec::new();
        for line in self.version_text().split(|&byte| byte == b'\n').filter(|line| !line.is_empty()) {
            add(&mut out, &[b"# ", line]);
        }
        add(&mut out, &[&tr_bytes!("\n# Make data base, printed on %s", date)]);
        self.print_variables(&mut out);
        self.print_directories(&mut out);
        self.print_rules(&mut out);
        self.print_files(&mut out, &zone);
        self.print_paths(&mut out);
        add(&mut out, &[&tr_bytes!("\n# Finished Make data base on %s", date)]);
        out.push(b'\n');
        self.out.write(&out);
    }

    fn print_variables(&self, out: &mut Vec<u8>) {
        add(out, &[&tr_bytes!("\n# Variables\n")]);
        let mut vars: Vec<(&Str, &Var)> = self.vars.iter().collect();
        vars.sort_unstable_by_key(|(name, _)| *name);
        for (name, var) in vars {
            variable(out, b"", name, var);
        }
        add(out, &[&tr_bytes!("\n# Pattern-specific Variable Values")]);
        if self.pattern_vars.is_empty() {
            add(out, &[&tr_bytes!("\n# No pattern-specific variable values.")]);
            return;
        }
        for (pattern, own) in &self.pattern_vars {
            let mut name = Vec::new();
            pattern.fill(b"%", &mut name);
            add(out, &[b"\n", &name, b" :"]);
            for Own { name, var, .. } in own {
                variable(out, b"# ", name, var);
            }
        }
        add(out, &[&tr_bytes!("\n# %u pattern-specific variable values", self.pattern_vars.len().to_string())]);
    }

    fn print_directories(&self, out: &mut Vec<u8>) {
        let (files, directories) = self.tree.counts();
        add(out, &[&tr_bytes!("\n# Directories\n"), b"\n"]);
        let directories = directories.to_string();
        add(out, &[&match files {
            0 => tr_bytes!("# No files, no impossibilities in %lu directories.", directories),
            _ => tr_bytes!("# %u files, no impossibilities in %lu directories.", files.to_string(), directories),
        }]);
    }

    fn print_rules(&self, out: &mut Vec<u8>) {
        add(out, &[&tr_bytes!("\n# Implicit Rules")]);
        let mut terminal = 0;
        let mut count = 0;
        for (at, rule) in self.rules.iter().enumerate().filter(|(_, rule)| !rule.targets.is_empty()) {
            count += 1;
            terminal += usize::from(rule.terminal);
            add(out, &[b"\n", &self.rule_text(at)]);
            if let Some(recipe) = &rule.recipe {
                recipe_text(out, recipe);
            }
        }
        if count == 0 {
            add(out, &[&tr_bytes!("\n# No implicit rules.")]);
        } else {
            let share = terminal as f64 / f64::from(count) * 100.0;
            let (count, terminal, share) = (count.to_string(), terminal.to_string(), format!("{share:.1}"));
            add(out, &[&tr_bytes!("\n# %u implicit rules, %u (%.1f%%) terminal.", count, terminal, share)]);
        }
    }

    fn print_files(&self, out: &mut Vec<u8>, zone: &Zone) {
        // A script that reads this by paragraphs finds the files only where GNU make has them.
        let heading = tr_bytes!("\n# Files");
        add(out, &[if self.rules.is_empty() { &heading[..] } else { heading.strip_prefix(b"\n").unwrap_or(&heading) }]);
        for (id, file) in self.files.iter().enumerate().filter(|(_, file)| !file.is_double) {
            if file.double.is_empty() {
                self.print_file(out, id, id, zone);
            } else {
                file.double.iter().for_each(|&one| self.print_file(out, id, one, zone));
            }
        }
        if !self.options.no_builtin_rules {
            for (from, to, recipe) in crate::builtin::SUFFIX_RULES.iter().filter(|(_, to, _)| !to.is_empty()) {
                let name = [from.as_bytes(), to.as_bytes()].concat();
                if self.files.iter().any(|file| *file.name == *name) {
                    continue;
                }
                add(out, &[b"\n", &name, b":"]);
                add(out, &[&tr_bytes!("#  Builtin rule")]);
                add(out, &[&tr_bytes!("#  Implicit rule search has not been done.")]);
                add(out, &[&tr_bytes!("#  Modification time never checked.")]);
                add(out, &[&tr_bytes!("#  File has not been updated.")]);
                add(out, &[&tr_bytes!("#  recipe to execute"), &tr_bytes!(" (built-in):")]);
                add(out, &[b"\t", recipe.as_bytes()]);
            }
        }
    }

    /// One rule of a file, which has its variables with its name.
    fn print_file(&self, out: &mut Vec<u8>, named: FileId, id: FileId, zone: &Zone) {
        let file = &self.files[id];
        let flags = file.flags;
        out.push(b'\n');
        for Own { name, var, .. } in &self.files[named].own {
            variable(out, &[&file.name[..], b": "].concat(), name, var);
        }
        if !flags.target {
            add(out, &[&tr_bytes!("# Not a target:")]);
        }
        out.extend_from_slice(&file.name);
        out.extend_from_slice(if file.is_double { b"::" } else { b":" });
        let listed: Vec<crate::files::Dep> = if flags.settled {
            file.deps.clone()
        } else {
            let mut deps = Vec::new();
            for item in &file.items {
                match item {
                    crate::files::Added::Deps(some) => deps.extend(some.iter().copied()),
                    crate::files::Added::Later { text, .. } => {
                        out.push(b' ');
                        out.extend_from_slice(text);
                    }
                }
            }
            deps
        };
        for (order, sign) in [(false, &b""[..]), (true, b" |")] {
            let mut deps = listed.iter().filter(|dep| dep.order == order).peekable();
            if deps.peek().is_some() {
                out.extend_from_slice(sign);
            }
            for dep in deps {
                out.push(b' ');
                out.extend_from_slice(&self.files[dep.file].name);
            }
        }
        out.push(b'\n');
        let mut says = |yes: bool, text: &[u8]| {
            if yes {
                add(out, &[text]);
            }
        };
        let done = file.state == State::Done;
        says(flags.phony, &tr_bytes!("#  Phony target (prerequisite of .PHONY)."));
        says(flags.precious, &tr_bytes!("#  Precious file (prerequisite of .PRECIOUS)."));
        says(flags.goal, &tr_bytes!("#  Command line target."));
        says(flags.searched, &tr_bytes!("#  Implicit rule search has been done."));
        says(!flags.searched, &tr_bytes!("#  Implicit rule search has not been done."));
        if let Some(stem) = file.stem.as_deref().or((flags.started && file.recipe.is_some()).then_some(b"")) {
            says(true, &tr_bytes!("#  Implicit/static pattern stem: '%s'", stem));
        }
        says(flags.intermediate, &tr_bytes!("#  File is an intermediate prerequisite."));
        // What was found without a rule cannot go away either.
        let there = done && file.status == Status::Good && !flags.phony && flags.mentioned && !flags.target && flags.searched;
        says(flags.secondary || there, &tr_bytes!("#  File is secondary (prerequisite of .SECONDARY)."));
        if !file.peers.is_empty() {
            let mut text = tr_bytes!("#  Also makes:");
            for &peer in &file.peers {
                text.push(b' ');
                text.extend_from_slice(&self.files[peer].name);
            }
            says(true, &text);
        }
        // What a dry run would make is as new as a time can be.
        let changed = match file.stamp {
            Stamp::New if self.options.just_print && file.recipe.is_some() => Some(NEWEST),
            _ => crate::tree::changed(file.path(), self.options.links).ok().flatten().map(|time| {
                (time.div_euclid(1_000_000_000), u32::try_from(time.rem_euclid(1_000_000_000)).unwrap_or(0))
            }),
        };
        match file.stamp {
            _ if flags.assumed_old => says(true, &tr_bytes!("#  File is very old.")),
            Stamp::Unknown if !flags.phony => says(true, &tr_bytes!("#  Modification time never checked.")),
            Stamp::Old => says(true, &tr_bytes!("#  File is very old.")),
            _ => match changed.filter(|_| !flags.phony) {
                Some((seconds, part)) => {
                    let stamp = Timestamp::new(seconds, part);
                    let form = if part == 0 { "%Y-%m-%d %H:%M:%S" } else { "%Y-%m-%d %H:%M:%S.%N" };
                    let text = stamp.ok().and_then(|time| zone.format(time, form).ok()).unwrap_or_default();
                    says(true, &tr_bytes!("#  Last modified %s", text));
                }
                None => says(true, &tr_bytes!("#  File does not exist.")),
            },
        }
        says(done, &tr_bytes!("#  File has been updated."));
        says(!done, &tr_bytes!("#  File has not been updated."));
        if done {
            says(
                true,
                &match file.status {
                    Status::Good => tr_bytes!("#  Successfully updated."),
                    Status::Question => tr_bytes!("#  Needs to be updated (-q is set)."),
                    Status::Failed => tr_bytes!("#  Failed to be updated."),
                },
            );
        }
        if flags.started && file.recipe.is_some() {
            let automatic = self.automatic_for(id);
            for letter in *b"@*<+%^?|" {
                let value = self.automatic(&automatic, letter).unwrap_or_else(|| Str::from(&b""[..]));
                add(out, &[b"# ", tr!("automatic").as_bytes(), b"\n# ", &[letter], b" := ", &value]);
            }
        }
        if let Some(recipe) = &file.recipe {
            recipe_text(out, recipe);
        }
    }

    fn print_paths(&self, out: &mut Vec<u8>) {
        add(out, &[&tr_bytes!("\n# VPATH Search Paths\n")]);
        for (pattern, _, directories) in &self.vpaths {
            add(out, &[b"vpath ", pattern, b" ", &directories.join(&b':')]);
        }
        if self.vpaths.is_empty() {
            add(out, &[&tr_bytes!("# No 'vpath' search paths.")]);
        } else {
            add(out, &[&tr_bytes!("\n# %u 'vpath' search paths.", self.vpaths.len().to_string())]);
        }
        if self.general_path.is_empty() {
            add(out, &[&tr_bytes!("\n# No general ('VPATH' variable) search path.")]);
        } else {
            add(out, &[&tr_bytes!("\n# General ('VPATH' variable) search path:\n# "), &self.general_path.join(&b':')]);
        }
    }
}
