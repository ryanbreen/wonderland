//! The names that a kind of argument can have: getcompletion(), and Tab on the arguments of the
//! commands that :command made. Vim's reference manual, :command-completion and
//! builtin.txt, getcompletion(); the order and the names themselves are measured.
use super::{
    colors::SCHEME_NAMES, endings::Ending, functions::own_names, kinds, known, names,
    plugins::Part, settings, value::Value, Editor, Result,
};
use std::{collections::BTreeSet, io::Write, os::unix::ffi::OsStrExt, path::Path};
use Value::Text;

/// The kinds that have a few words, and those that are known and have nothing here.
const WORDS: &[(&[u8], &[&str])] = &[
    (
        b"history",
        &[
            "/", ":", "=", ">", "?", "@", "all", "cmd", "debug", "expr", "input", "search",
        ],
    ),
    (b"mapclear", &["<buffer>"]),
    (b"messages", &["clear"]),
    (b"behave", &["mswin", "xterm"]),
    (b"breakpoint", &[]),
    (b"cscope", &[]),
    (b"diff_buffer", &[]),
    (b"syntime", &[]),
];
/// What can stand in front of the keys of a mapping.
const MAP_WORDS: [&str; 7] = [
    "<buffer>",
    "<expr>",
    "<nowait>",
    "<script>",
    "<silent>",
    "<special>",
    "<unique>",
];

/// The names of files without their folder and what comes after the point.
fn stems(files: &[std::path::PathBuf]) -> Vec<Vec<u8>> {
    let stem = |file: &std::path::PathBuf| file.file_stem().map(|stem| stem.as_bytes().to_vec());
    let all: BTreeSet<Vec<u8>> = files.iter().filter_map(stem).collect();
    all.into_iter().collect()
}

impl Editor {
    /// The names of a kind that a word can be the start of, or a pattern for. None is for a kind
    /// that nobody knows, and for those that a function makes.
    pub(crate) fn names_of_kind(&self, kind: &[u8], word: &[u8]) -> Option<Vec<Vec<u8>>> {
        let wild = word.iter().any(|b| b"*?[".contains(b));
        let mut pattern = word.to_vec();
        pattern.push(b'*');
        let every: Vec<usize> = (0..pattern.len()).collect();
        let fits = |name: &[u8], any_case: bool| match wild {
            true => names::matches(&pattern, &every, name),
            false => names::starts(name, word, any_case),
        };
        let some = |all: Vec<Vec<u8>>, any_case: bool| {
            let mut all = all;
            all.retain(|name| fits(name, any_case));
            all
        };
        let texts = |all: &[&str]| all.iter().map(|name| (*name).into()).collect::<Vec<_>>();
        let sorted = |mut all: Vec<Vec<u8>>| {
            all.sort_unstable();
            all.dedup();
            all
        };
        if let Some((_, words)) = WORDS.iter().find(|(own, _)| *own == kind) {
            return Some(some(texts(words), false));
        }
        Some(match kind {
            b"menu" => {
                let found = self.menu_endings("menu", word)?.1.into_iter();
                found.map(|ending| ending.text).collect()
            }
            b"keymap" => some(stems(&self.files_for("keymap/*.vim", true)), false),
            b"sign" => self.sign_words(word).1,
            b"language" => {
                let mut all = super::tongues::names();
                all.extend(texts(&["collate", "ctype", "messages", "time"]));
                some(sorted(all), true)
            }
            b"locale" => some(sorted(super::tongues::names()), false),
            b"arglist" => some(self.arguments.clone(), false),
            b"augroup" => some(self.group_names(), false),
            b"buffer" => {
                let found = self.buffer_endings(word).into_iter();
                found.map(|ending| ending.name).collect()
            }
            b"color" => {
                let mut all: Vec<Vec<u8>> =
                    SCHEME_NAMES.iter().map(|name| (*name).into()).collect();
                all.extend(stems(&self.files_for("colors/*.vim", true)));
                some(sorted(all), false)
            }
            b"command" => {
                let all = super::endings::command_names().into_iter().map(Vec::from);
                let all = self.own_names().map(<[u8]>::to_vec).chain(all);
                some(sorted(all.collect()), false)
            }
            b"compiler" => some(
                stems(&self.own_files(&["compiler/*.vim"], Part::All)),
                false,
            ),
            b"dir" | b"file" => self.file_names(word, kind == b"dir"),
            b"dir_in_path" | b"file_in_path" => {
                let mut all = self.file_names(word, kind == b"dir_in_path");
                let option = if kind == b"dir_in_path" {
                    "cdpath"
                } else {
                    "path"
                };
                if !word.starts_with(b"/") && !word.starts_with(b".") {
                    for folder in settings::items(self.value(option)) {
                        if folder.is_empty() || folder == b"." || folder.contains(&b'*') {
                            continue;
                        }
                        let start = [&folder[..], b"/"].concat();
                        let found = self.file_names(&[&start[..], word].concat(), false);
                        let found = found.into_iter();
                        all.extend(
                            found.filter_map(|name| Some(name.strip_prefix(&start[..])?.to_vec())),
                        );
                    }
                }
                sorted(all)
            }
            b"environment" => {
                let all = std::env::vars_os().map(|(name, _)| name.as_bytes().to_vec());
                some(sorted(all.collect()), false)
            }
            b"event" => some(sorted(texts(&super::events::names())), true),
            b"expression" => {
                let (sign, rest) = word.split_first().unwrap_or((&b' ', b""));
                let kind: &[u8] = match sign {
                    b'&' => b"option",
                    b'$' => b"environment",
                    _ => {
                        let mut all = self.names_of_kind(b"function", word)?;
                        all.extend(self.names_of_kind(b"var", word)?);
                        return Some(all);
                    }
                };
                let all = self.names_of_kind(kind, rest)?.into_iter();
                all.map(|name| [&[*sign], &name[..]].concat()).collect()
            }
            b"filetype" | b"syntax" => {
                let mut all: Vec<Vec<u8>> = kinds::names().map(Vec::from).collect();
                all.extend(stems(
                    &self.own_files(&["ftplugin/*.vim", "syntax/*.vim"], Part::All),
                ));
                some(sorted(all), false)
            }
            b"function" => {
                let named = |name: &[u8], most: usize| {
                    [name, if most == 0 { &b"()"[..] } else { b"(" }].concat()
                };
                let own = self.functions.values().filter(|own| {
                    let first = own.name.first().is_some_and(|b| b.is_ascii_uppercase());
                    first || own.name.contains(&b'#') || own.name.starts_with(b"<SNR>")
                });
                let mut all: Vec<_> = own
                    .map(|own| named(&own.name, own.params.len() + usize::from(own.more)))
                    .collect();
                all.extend(known::all().map(|(name, most)| named(name.as_bytes(), most)));
                // Those of a script show when their name is asked for.
                all.retain(|name| !name.starts_with(b"<") || word.starts_with(b"<"));
                some(sorted(all), false)
            }
            b"help" => self.help_offers(word),
            b"highlight" => {
                let mut all: Vec<Vec<u8>> = self.colors.names().map(Into::into).collect();
                all.sort_by_key(|name| name.to_ascii_lowercase());
                some(all, true)
            }
            b"mapping" => {
                let words = MAP_WORDS.iter().map(|name| (*name).into());
                some(words.chain(self.map_names()).collect(), false)
            }
            b"option" => {
                let all = settings::names(word, false).into_iter();
                let all = all.map(Vec::from).collect();
                if wild {
                    some(
                        settings::names(b"", false)
                            .into_iter()
                            .map(Vec::from)
                            .collect(),
                        false,
                    )
                } else {
                    all
                }
            }
            b"packadd" => some(self.package_names(), false),
            b"runtime" => {
                let folder = word
                    .iter()
                    .rposition(|b| *b == b'/')
                    .map_or(&b""[..], |at| &word[..=at]);
                let mut all = Vec::new();
                for base in self.runtime_folders() {
                    let base = [base.as_os_str().as_bytes(), b"/"].concat();
                    let start = [&base[..], word].concat();
                    let found = self.file_names(&start, false).into_iter();
                    let found =
                        found.filter(|name| name.ends_with(b"/") || name.ends_with(b".vim"));
                    all.extend(
                        found.filter_map(|name| Some(name.strip_prefix(&base[..])?.to_vec())),
                    );
                }
                all.retain(|name| name.starts_with(folder));
                sorted(all)
            }
            b"scriptnames" => {
                let all = self
                    .scripts
                    .iter()
                    .map(|name| names::from_home(name.clone()));
                some(all.collect(), false)
            }
            b"shellcmd" => {
                let found = self.shell_endings(word, 0).map(|found| found.1);
                let found = found.unwrap_or_default().into_iter();
                let mut all: Vec<_> = found.map(|ending| ending.name).collect();
                all.sort_unstable();
                all
            }
            b"shellcmdline" => {
                let found = self.shell_endings(word, 0).map(|found| found.1);
                found
                    .unwrap_or_default()
                    .into_iter()
                    .map(|ending| ending.text)
                    .collect()
            }
            b"tag" | b"tag_listfiles" => some(self.tag_names(word), false),
            b"user" => {
                let users = std::fs::read("/etc/passwd").unwrap_or_default();
                let name = |line: &[u8]| line.split(|&b| b == b':').next().map(<[u8]>::to_vec);
                let all = users.split(|&b| b == b'\n').filter_map(name);
                some(sorted(all.filter(|name| !name.is_empty()).collect()), false)
            }
            b"var" => self.variable_names(word, &|name| fits(name, false)),
            _ => return None,
        })
    }
    fn file_names(&self, word: &[u8], folders: bool) -> Vec<Vec<u8>> {
        let found = self.files(word);
        let names = found.names.into_iter();
        let names = names.filter(|name| !folders || name.ends_with(b"/"));
        names
            .map(|name| [&found.folder[..], &name].concat())
            .collect()
    }
    /// The variables that a word can be: those of a scope have its letter in front.
    fn variable_names(&self, word: &[u8], fits: &dyn Fn(&[u8]) -> bool) -> Vec<Vec<u8>> {
        let in_scope = |letter: u8, names: Vec<Vec<u8>>, bare: bool| {
            let whole = names.into_iter().map(move |name| match bare {
                true => name,
                false => [&[letter, b':'], &name[..]].concat(),
            });
            whole.filter(|name| fits(name)).collect::<Vec<_>>()
        };
        let own = |letter: u8, number: usize| {
            let scope = self.scope_of(letter, number);
            let names = scope.items.borrow().keys().cloned().collect::<Vec<_>>();
            names
        };
        match word {
            [letter @ (b'g' | b'b' | b'w' | b't' | b's'), b':', ..] => {
                let number = match letter {
                    b'b' => self.number,
                    b'w' => self.window_id,
                    b't' => self.tab,
                    b's' => self.script,
                    _ => 0,
                };
                let mut names = own(*letter, number);
                if *letter == b'b' {
                    names.insert(0, b"changedtick".to_vec());
                }
                in_scope(*letter, names, false)
            }
            [b'v', b':', ..] => {
                let mut names: Vec<Vec<u8>> = own_names().map(Vec::from).collect();
                names.sort_unstable();
                in_scope(b'v', names, false)
            }
            _ => {
                let mut all = in_scope(b'g', own(b'g', 0), true);
                if !word.is_empty() {
                    return all;
                }
                for (letter, number) in [
                    (b'b', self.number),
                    (b'w', self.window_id),
                    (b't', self.tab),
                ] {
                    all.extend(in_scope(letter, own(letter, number), false));
                }
                all
            }
        }
    }

    /// What a function of a script offers for a word on a command line.
    pub(crate) fn asked_names(
        &mut self,
        list: bool,
        function: &[u8],
        (word, line, at): (&[u8], &[u8], usize),
        out: &mut dyn Write,
    ) -> Result<Vec<Vec<u8>>> {
        let given = vec![Text(word.to_vec()), Text(line.to_vec()), Value::from(at)];
        let value = self.call_named(function, given, out)?;
        Ok(match value {
            Value::List(all) if list => {
                let all = all.items.borrow();
                all.iter().filter_map(|name| name.text().ok()).collect()
            }
            _ if list => Vec::new(),
            value => {
                // Vim's reference manual, :command-completion-custom: the editor looks for those
                // that fit.
                let text = value.text()?;
                let names = text.split(|&b| b == b'\n').filter(|name| !name.is_empty());
                names
                    .filter(|name| name.starts_with(word))
                    .map(<[u8]>::to_vec)
                    .collect()
            }
        })
    }

    /// getcompletion().
    pub(crate) fn completions(&mut self, given: &[Value], out: &mut dyn Write) -> Result<Value> {
        let (word, kind) = (given[0].text()?, given[1].text()?);
        let comma = kind.iter().position(|b| *b == b',').unwrap_or(kind.len());
        let (name, function) = kind.split_at(comma);
        let texts = |all: Vec<Vec<u8>>| Ok(all.into_iter().map(Text).collect::<Vec<_>>().into());
        self.ensure_colors();
        match name {
            b"custom" | b"customlist" if function.len() > 1 => {
                let function = self.function_name(&function[1..]);
                let list = name == b"customlist";
                texts(self.asked_names(list, &function, (&word, &word, 0), out)?)
            }
            b"cmdline" => {
                let found = self.endings_asked(&word, &word, out)?;
                let found = found.map_or(Vec::new(), |found| found.1).into_iter();
                texts(found.map(|ending| ending.text).collect())
            }
            b"tag" | b"tag_listfiles" if self.tag_files_there().is_empty() => {
                Err("E433: No tags file")
            }
            _ => match self
                .names_of_kind(name, &word)
                .filter(|_| function.is_empty())
            {
                Some(all) => texts(all),
                None => Err(self.blame(&kind, "E475: Invalid argument:")),
            },
        }
    }

    /// The same as endings(), also where a function of a script says what a word can be. `whole`
    /// is the line with what is after the cursor.
    pub fn endings_asked(
        &mut self,
        line: &[u8],
        whole: &[u8],
        out: &mut dyn Write,
    ) -> Result<Option<(usize, Vec<Ending>)>> {
        let Some((from, name)) = self.own_arguments(line) else {
            return Ok(self.endings(line));
        };
        let known = self
            .own_completes(&name)
            .map(|(kind, call)| (kind.to_vec(), call.to_vec()));
        let Some((kind, function)) = known.filter(|(kind, _)| !kind.is_empty()) else {
            return Ok(None);
        };
        let args = &line[from..];
        let blank = |at: &usize| {
            let quoted = args[..*at]
                .iter()
                .rev()
                .take_while(|b| **b == b'\\')
                .count()
                % 2
                == 1;
            matches!(args[*at], b' ' | b'\t') && !quoted
        };
        let start = (0..args.len()).rev().find(blank).map_or(0, |at| at + 1);
        let word = &args[start..];
        let plain = |name: Vec<u8>| Ending {
            text: name.clone(),
            name,
        };
        let names = match &kind[..] {
            b"custom" | b"customlist" => {
                let list = kind == b"customlist";
                self.asked_names(list, &function, (word, whole, line.len()), out)?
            }
            b"file" | b"dir" | b"buffer" => {
                let command: &[u8] = match &kind[..] {
                    b"file" => b"edit ",
                    b"dir" => b"cd ",
                    _ => b"buffer ",
                };
                let found = self.endings(&[command, word].concat());
                return Ok(found.map(|found| (line.len() - word.len(), found.1)));
            }
            kind => self.names_of_kind(kind, word).unwrap_or_default(),
        };
        let found = names.into_iter().map(plain).collect();
        Ok(Some((line.len() - word.len(), found)))
    }

    /// The packages of opt/ that :packadd loads.
    fn package_names(&self) -> Vec<Vec<u8>> {
        let all = self.packages(true, None).into_iter();
        let name = |path: &Path| path.file_name().map(|name| name.as_bytes().to_vec());
        let all: BTreeSet<_> = all.filter_map(|(_, package)| name(&package)).collect();
        all.into_iter().collect()
    }
}
