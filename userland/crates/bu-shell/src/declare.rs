//! The built-ins of bash(1) that make and describe variables: `declare`,
//! `typeset`, `local`, `export`, `readonly`, and `unset`.
use crate::{
    ast::{Assigned, Bytes, Kind},
    builtins::{failed, usage, write_out},
    input::Input,
    operations::with_letters,
    options,
    parser::{is_name, Parser},
    shell::{Flow, Opt, Shell, Unwind, Value, Variable},
    toggles::Toggle,
    variables::{
        outside, split_reference, Item, Key, Letters, Own, Place, CIRCULAR, MOST_REFERENCES,
    },
};

/// What the letters ask for.
#[derive(Default)]
struct Wanted {
    on: Bytes,
    off: Bytes,
    /// Whether a name belongs to the function that runs.
    local: bool,
    /// The built-in's own name, for messages.
    command: String,
}

impl Wanted {
    fn has(&self, letter: u8) -> bool {
        self.on.contains(&letter)
    }
    fn drops(&self, letter: u8) -> bool {
        self.off.contains(&letter)
    }
    fn says(&self, shell: &Shell, name: &[u8], reason: &str) {
        shell.error_about(&[self.command.as_bytes(), b": ", name].concat(), reason);
    }
    /// What becomes of the letters of a variable. Two at once are none.
    fn letters(&self, old: Option<Letters>) -> Option<Letters> {
        let cases = [
            (b'l', Letters::Lower),
            (b'u', Letters::Upper),
            (b'c', Letters::Capital),
        ];
        let mut chosen = cases.iter().filter(|(letter, _)| self.has(*letter));
        let letters = match chosen.next() {
            Some((_, letters)) => chosen.next().is_none().then_some(*letters),
            None => old,
        };
        let mut dropped = cases.iter().filter(|(letter, _)| self.drops(*letter));
        letters.filter(|letters| !dropped.any(|(_, own)| own == letters))
    }
}

/// The value of an operand.
enum Given {
    Nothing,
    Text(Bytes),
    List(Vec<Item>),
}

struct Operand {
    name: Bytes,
    subscript: Option<Bytes>,
    append: bool,
    value: Given,
}

/// Take an operand apart, or nothing if its name is not one.
fn operand(shell: &mut Shell, word: &[u8]) -> Option<Operand> {
    let (target, append, value) = if let Some(end) = word.iter().position(|&b| b == 0) {
        // `simple` left the elements in a list of the shell.
        let place = &word[end + 1..];
        let append = place.starts_with(b"+");
        let place = std::str::from_utf8(&place[usize::from(append)..]).ok()?;
        let items = shell.compounds.get_mut(place.parse::<usize>().ok()?)?;
        (&word[..end], append, Given::List(std::mem::take(items)))
    } else {
        let open = word.iter().position(|&b| b == b'[');
        let mut equals = word.iter().position(|&b| b == b'=');
        if let Some(open) = open.filter(|&open| equals.is_none_or(|equals| open < equals)) {
            let after = |mark: &[u8]| word[open..].windows(mark.len()).position(|w| w == mark);
            let end = match (after(b"]="), after(b"]+=")) {
                (Some(a), Some(b)) => Some(a.min(b + 1)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b + 1),
                (None, None) => None,
            };
            equals = end.map(|end| open + end + 1);
        }
        match equals {
            None => (word, false, Given::Nothing),
            Some(equals) => {
                let append = equals > 0 && word[equals - 1] == b'+';
                let value = word[equals + 1..].to_vec();
                let target = &word[..equals - usize::from(append)];
                (target, append, Given::Text(value))
            }
        }
    };
    let (name, subscript) = split_reference(target)?;
    Some(Operand {
        name: name.to_vec(),
        subscript: subscript.map(<[u8]>::to_vec),
        append,
        value,
    })
}

/// Read the letters. Those after a plus sign take an attribute away.
fn options<'a>(
    shell: &Shell,
    args: &'a [Bytes],
    known: &[u8],
    removes: &[u8],
    synopsis: &str,
) -> Result<(Wanted, &'a [Bytes]), i32> {
    let mut wanted = Wanted {
        command: String::from_utf8_lossy(&args[0]).into_owned(),
        ..Wanted::default()
    };
    let mut rest = &args[1..];
    while let Some(word) = rest.first() {
        if word == b"--" {
            rest = &rest[1..];
            break;
        }
        let (letters, known, into) = match word.split_first() {
            Some((b'-', letters)) => (letters, known, &mut wanted.on),
            Some((b'+', letters)) if !removes.is_empty() => (letters, removes, &mut wanted.off),
            _ => break,
        };
        if letters.is_empty() {
            break;
        }
        into.extend(letters);
        if let Some(bad) = letters.iter().find(|letter| !known.contains(letter)) {
            let reason = [b": ", &word[..1], &[*bad], b": invalid option"].concat();
            shell.error(&[&args[0][..], &reason].concat());
            return Err(usage(shell, &wanted.command, synopsis));
        }
        rest = &rest[1..];
    }
    // `+p` shows as `-p` does. After a plus sign, the letters that say where
    // to look leave the usual place.
    if wanted.off.contains(&b'p') {
        wanted.on.push(b'p');
    }
    wanted.off.retain(|letter| !b"fFgIp".contains(letter));
    Ok((wanted, rest))
}

/// `declare`, `typeset`, and `local`.
pub fn declare(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let local = args[0] == b"local";
    let synopsis = if local {
        "[option] name[=value] ..."
    } else {
        "[-aAfFgiIlnrtux] [name[=value] ...] or declare -p [-aAfFilnrtux] [name ...]"
    };
    let (mut wanted, names) = match options(
        shell,
        args,
        b"aAcfFgiIlnprtux",
        b"aAcfFgiIlnprtux",
        synopsis,
    ) {
        Ok(found) => found,
        Err(status) => return Ok(status),
    };
    if local && shell.frames.is_empty() {
        shell.error(b"local: can only be used in a function");
        return Ok(1);
    }
    if wanted.has(b'f') || wanted.has(b'F') {
        return functions(shell, &wanted, names);
    }
    if wanted.has(b'p') && !names.is_empty() {
        return describe(shell, &wanted, names);
    }
    if names.is_empty() {
        let attributes = |b: &u8| !b"pgI".contains(b);
        let plain = !wanted.on.iter().any(attributes);
        if plain && local {
            return list_local(shell);
        }
        if plain && !wanted.has(b'p') {
            return options::list_all(shell, "declare");
        }
        return list(shell, &wanted, "declare");
    }
    wanted.local = !shell.frames.is_empty() && !wanted.has(b'g');
    let mut status = 0;
    for word in names {
        if local && word == b"-" {
            let options = shell.options;
            if let Some(frame) = shell.frames.last_mut() {
                frame.options.get_or_insert(options);
            }
            continue;
        }
        let set = if wanted.has(b'g') {
            let end = word.iter().take_while(|b| !b"[+=\0".contains(b)).count();
            shell.at_global(&word[..end], |shell| apply(shell, &wanted, word))?
        } else {
            apply(shell, &wanted, word)?
        };
        status |= i32::from(!set);
    }
    Ok(status)
}

pub fn export(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let synopsis = "[-fn] [name[=value] ...] or export -p";
    let (mut wanted, names) = match options(shell, args, b"fnp", b"", synopsis) {
        Ok(found) => found,
        Err(status) => return failed(shell, status as u8),
    };
    let remove = wanted.has(b'n');
    let of_functions = wanted.has(b'f');
    let letters = std::mem::take(&mut wanted.on);
    let into = if remove {
        &mut wanted.off
    } else {
        &mut wanted.on
    };
    into.push(b'x');
    if of_functions {
        wanted
            .on
            .extend([b'f', b'p'].iter().filter(|b| letters.contains(b)));
        return functions(shell, &wanted, names);
    }
    attribute(shell, &wanted, names)
}

pub fn readonly(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let synopsis = "[-aAf] [name[=value] ...] or readonly -p";
    let (mut wanted, names) = match options(shell, args, b"aAfp", b"", synopsis) {
        Ok(found) => found,
        Err(status) => return failed(shell, status as u8),
    };
    wanted.on.push(b'r');
    if wanted.has(b'f') {
        return functions(shell, &wanted, names);
    }
    wanted.on.retain(|&b| b != b'p');
    attribute(shell, &wanted, names)
}

/// `export` and `readonly` with their letters as those of `declare`.
fn attribute(shell: &mut Shell, wanted: &Wanted, names: &[Bytes]) -> Flow<i32> {
    if names.is_empty() {
        let command = if shell.lenient() {
            "declare"
        } else {
            &wanted.command
        };
        return list(shell, wanted, command);
    }
    let mut valid = true;
    for word in names {
        // `simple` has traced a list, and refused an element of an array.
        if shell.bash && !word.contains(&0) && !announce(shell, wanted, word)? {
            valid = false;
            continue;
        }
        valid &= apply(shell, wanted, word)?;
    }
    settle(shell, valid)
}

/// Trace the assignment of an operand, or refuse an element of an array.
fn announce(shell: &mut Shell, wanted: &Wanted, word: &[u8]) -> Flow<bool> {
    let Some(own) = operand(shell, word) else {
        return Ok(true);
    };
    if own.subscript.is_some() {
        let end = word.windows(2).position(|w| w == b"]=" || w == b"]+");
        let target = &word[..end.map_or(word.len(), |end| end + 1)];
        let start = [wanted.command.as_bytes(), b": `", target].concat();
        shell.error(&[&start[..], b"': not a valid identifier"].concat());
        return Ok(false);
    }
    if let (Given::Text(value), true) = (&own.value, shell.option(Opt::XTrace)) {
        if !wanted.has(b'a') && !wanted.has(b'A') {
            let sign: &[u8] = if own.append { b"+=" } else { b"=" };
            let text = [&own.name[..], sign, &shell.assigned(value)].concat();
            shell.trace(&text)?;
        }
    }
    Ok(true)
}

/// The end of a special built-in that tried each operand. Only in psh does
/// one that was not valid end a script.
fn settle(shell: &mut Shell, valid: bool) -> Flow<i32> {
    if valid || shell.bash {
        Ok(i32::from(!valid))
    } else {
        failed(shell, 1)
    }
}

/// List the variables that have one of the attributes.
fn list(shell: &mut Shell, wanted: &Wanted, command: &str) -> Flow<i32> {
    let given = shell.given.command;
    let text = shell.without_given(given, |shell| listed(shell, wanted, command));
    write_out(shell, wanted.command.as_bytes(), &text)
}

fn listed(shell: &Shell, wanted: &Wanted, command: &str) -> Bytes {
    let letters: Vec<_> = wanted.on.iter().filter(|b| !b"pgI".contains(b)).collect();
    let mut names: Vec<_> = if wanted.command == "local" {
        shell.local_names()
    } else {
        shell.names().cloned().collect()
    };
    names.sort_unstable();
    let mut text = Vec::new();
    for name in names {
        let (attributes, line) = shell.declaration(&name, command).unwrap_or_default();
        if letters.is_empty() || letters.iter().any(|b| attributes.as_bytes().contains(b)) {
            text.extend(line);
            text.push(b'\n');
        }
    }
    text
}

/// `local` without names.
fn list_local(shell: &mut Shell) -> Flow<i32> {
    let mut names = shell.local_names();
    names.sort_unstable();
    let mut text = Vec::new();
    if (shell.frames.last()).is_some_and(|frame| frame.options.is_some()) {
        text.extend(b"local -\n");
    }
    for name in names {
        let line = shell.declaration(&name, "declare");
        text.extend(line.into_iter().flat_map(|(_, line)| line));
        text.push(b'\n');
    }
    write_out(shell, b"local", &text)
}

/// `declare -p` with names.
fn describe(shell: &mut Shell, wanted: &Wanted, names: &[Bytes]) -> Flow<i32> {
    let mut status = 0;
    let mut text = Vec::new();
    for name in names {
        match shell.declaration(name, "declare") {
            Some((_, line)) => text.extend([&line[..], b"\n"].concat()),
            None => {
                // The messages come in the order of the names.
                write_out(shell, wanted.command.as_bytes(), &std::mem::take(&mut text))?;
                wanted.says(shell, name, "not found");
                status = 1;
            }
        }
    }
    Ok(write_out(shell, wanted.command.as_bytes(), &text)?.max(status))
}

/// Whether a word gives a variable a value.
fn is_assignment(word: &[u8]) -> bool {
    let mut parts = word.splitn(2, |&b| b == b'=');
    let name = parts.next().unwrap_or_default();
    parts.next().is_some() && is_name(name.strip_suffix(b"+").unwrap_or(name))
}

/// `declare -f`, `declare -F`, `export -f`, and `readonly -f`.
fn functions(shell: &mut Shell, wanted: &Wanted, names: &[Bytes]) -> Flow<i32> {
    if let Some(&letter) = b"aAi".iter().find(|&&letter| wanted.has(letter)) {
        let message = format!(
            "{}: -{}: invalid option",
            wanted.command,
            char::from(letter)
        );
        shell.error(message.as_bytes());
        return Ok(1);
    }
    let attributes = |b: &u8| b"rtx".contains(b);
    let changes = wanted.on.iter().any(attributes) || wanted.off.iter().any(attributes);
    let only_names = wanted.has(b'F');
    let places = shell.toggles.is(Toggle::ExtDebug);
    let line = |name: &[u8], function: &crate::shell::Function| {
        let letters = [
            (function.readonly, 'r'),
            (function.trace, 't'),
            (function.export, 'x'),
        ];
        let letters = letters.into_iter().filter(|(on, _)| *on);
        let letters: String = letters.map(|(_, letter)| letter).collect();
        [b"declare -f", letters.as_bytes(), b" ", name, b"\n"].concat()
    };
    let plain = |function: &crate::shell::Function| {
        !function.readonly && !function.trace && !function.export
    };
    let mut text = Vec::new();
    if names.is_empty() {
        let mut names: Vec<_> = shell.functions.keys().cloned().collect();
        names.sort_unstable();
        for name in names {
            let function = &shell.functions[&name];
            let chosen = !changes
                || function.export && wanted.has(b'x')
                || function.readonly && wanted.has(b'r')
                || function.trace && wanted.has(b't');
            if !chosen {
                continue;
            }
            if !only_names {
                text.extend(shell.function_text(&name));
            }
            if only_names || !plain(function) {
                text.extend(line(&name, function));
            }
        }
        return write_out(shell, wanted.command.as_bytes(), &text);
    }
    let mut status = 0;
    let shows = wanted.has(b'p') && matches!(&wanted.command[..], "declare" | "typeset" | "local");
    for name in names {
        // Only bash has functions whose names look like that.
        let there = shell.functions.contains_key(name);
        if name.contains(&b'=') && there && wanted.command == "export" {
            wanted.says(shell, name, "cannot export");
            status = 1;
            continue;
        }
        if is_assignment(name) && !there {
            shell.error_about(
                wanted.command.as_bytes(),
                "cannot use `-f' to make functions",
            );
            return Ok(1);
        }
        let Some(function) = shell.functions.get_mut(name) else {
            if changes && !matches!(&wanted.command[..], "declare" | "typeset" | "local") {
                wanted.says(shell, name, "not a function");
            } else if shows {
                wanted.says(shell, name, "not found");
            }
            status = 1;
            continue;
        };
        if shows && !only_names {
            let line = (!plain(function)).then(|| line(name, function));
            text.extend(shell.function_text(name));
            text.extend(line.unwrap_or_default());
        } else if changes && !shows {
            if function.readonly && wanted.drops(b'r') {
                wanted.says(shell, name, "readonly function");
                status = 1;
                continue;
            }
            for (letter, flag) in [
                (b'x', &mut function.export),
                (b'r', &mut function.readonly),
                (b't', &mut function.trace),
            ] {
                *flag = (*flag || wanted.has(letter)) && !wanted.drops(letter);
            }
        } else if only_names && wanted.has(b'p') {
            text.extend(line(name, function));
        } else if only_names && places {
            let line = function.line.to_string();
            let place = [&name[..], line.as_bytes(), &function.file];
            text.extend([&place.join(&b' ')[..], b"\n"].concat());
        } else if only_names {
            text.extend([&name[..], b"\n"].concat());
        } else {
            text.extend(shell.function_text(name));
        }
    }
    Ok(write_out(shell, wanted.command.as_bytes(), &text)?.max(status))
}

/// Give a variable its attributes and its value. False means that this is an
/// error, whose message is written.
fn apply(shell: &mut Shell, wanted: &Wanted, word: &[u8]) -> Flow<bool> {
    let Some(mut operand) = operand(shell, word) else {
        let word = word.split(|&b| b == 0).next().unwrap_or(word);
        let start = [wanted.command.as_bytes(), b": `", word].concat();
        shell.error(&[&start[..], b"': not a valid identifier"].concat());
        return Ok(false);
    };
    let mut reference = wanted.has(b'n') || wanted.drops(b'n');
    // Where the function has a reference of that name, its target becomes local,
    // and the variable of the caller stays as it is. One that leads to a
    // reference from outside is itself what changes, unless the value is a list
    // for a variable that is there. With `-a`, `-A`, or a list it turns into a
    // local array.
    let mut leads = wanted.local
        && !reference
        && shell.has_own(&operand.name)
        && shell.is_reference(&operand.name);
    let array = wanted.has(b'a') || wanted.has(b'A');
    let list = matches!(operand.value, Given::List(_)) || operand.subscript.is_some();
    let mut itself = leads && shell.leads_outside(&operand.name);
    if itself && list && !array {
        let (target, subscript) = shell.follow(&operand.name);
        let last = shell.variables.get(&target);
        let last = last.filter(|v| subscript.is_none() && !v.reference);
        if last.is_some_and(|v| v.readonly) && matches!(operand.value, Given::List(_)) {
            shell.error_about(&operand.name, "readonly variable");
            return Err(shell.abort());
        }
        itself = last.is_none();
    }
    if itself {
        (reference, leads) = (true, false);
    }
    if leads {
        operand.name = match shell.follow(&operand.name) {
            // One to itself takes the value.
            (target, None) if target.contains(&0) => operand.name,
            (target, None) => target,
            // For an element it is a variable of that whole name.
            (target, Some(subscript)) => [&target[..], b"[", &subscript, b"]"].concat(),
        };
    }
    if operand.name.is_empty() {
        return Ok(false);
    }
    if wanted.local && !shell.make_local(&wanted.command, &operand.name, wanted.has(b'I')) {
        return Ok(false);
    }
    if operand.name == b"BASH_XTRACEFD" && wanted.local && shell.bash {
        if let Given::Nothing = operand.value {
            let value = shell.value(&operand.name);
            shell.move_trace(value.as_deref());
        }
    }
    if !reference && !leads {
        let (name, subscript) = shell.follow(&operand.name);
        operand.name = name;
        operand.subscript = operand.subscript.or(subscript);
    }
    let name = &operand.name;
    if name.is_empty() {
        return Ok(false);
    }
    let stays = (wanted.has(b'x') || wanted.has(b'r')) && !wanted.has(b'g');
    // In `x=1 export x` the value is that of the variable below at once.
    let settled = stays && !wanted.local && shell.settle_given(name)?;
    let changes = !matches!(operand.value, Given::Nothing) || wanted.drops(b'r');
    let readonly = shell.variables.get(name).is_some_and(|v| v.readonly);
    if itself && (array || list) && !(readonly && changes) {
        let variable = shell.variable(name);
        (variable.reference, variable.value) = (false, Value::Unset);
        itself = false;
    }
    let old = shell.variables.get(name);
    let own = old.is_some_and(|v| v.own.is_some());
    if old.is_some_and(|v| v.readonly) && changes {
        if matches!(operand.value, Given::List(_)) {
            // It is the assignment that fails here, and not the built-in.
            shell.error_about(name, "readonly variable");
            return Err(shell.abort());
        }
        if !shell.bash || !matches!(&wanted.command[..], "export" | "readonly") {
            wanted.says(shell, name, "readonly variable");
            return Ok(false);
        }
        // This is the failed assignment itself, which ends a POSIX script.
        // The attribute changes all the same.
        shell.error_about(name, "readonly variable");
        let export = &mut shell.variable(name).export;
        *export = (*export || wanted.has(b'x')) && !wanted.drops(b'x');
        return match shell.abort() {
            Unwind::Discard => Ok(false),
            unwind => Err(unwind),
        };
    }
    if old.is_none() && wanted.command == "export" && wanted.drops(b'x') && !changes {
        return Ok(true);
    }
    let kind = old.map(|v| (v.is_array(), matches!(v.value, Value::Map(_))));
    let reason = match kind {
        Some((true, false)) if wanted.has(b'A') => "cannot convert indexed to associative array",
        Some((true, true)) if wanted.has(b'a') => "cannot convert associative to indexed array",
        Some((true, _)) if wanted.has(b'n') => "reference variable cannot be an array",
        Some((true, _)) if wanted.drops(b'a') || wanted.drops(b'A') => {
            "cannot destroy array variables in this way"
        }
        _ => "",
    };
    if !reason.is_empty() {
        wanted.says(shell, name, reason);
        return Ok(false);
    }
    let targets = wanted.has(b'n') || itself;
    let old = shell.variables.get(name);
    // `-n` takes over neither `-i` nor the letters from before.
    let letters = wanted.letters(old.and_then(|v| v.letters).filter(|_| !wanted.has(b'n')));
    let mut added = None;
    if let (Given::Text(text), true) = (&mut operand.value, targets) {
        if operand.append {
            added = Some(text.clone());
            let before = old.and_then(Variable::text);
            text.splice(0..0, before.cloned().unwrap_or_default());
        }
    }
    if targets && !refers(shell, wanted, &operand, added.as_deref()) {
        return Ok(false);
    }
    if let (Given::Text(text), true, Some(letters)) = (&mut operand.value, targets, letters) {
        let own = with_letters(text, letters, shell.charset());
        let changed = std::mem::replace(text, own) != *text;
        if changed && !refers(shell, wanted, &operand, None) {
            return Ok(false);
        }
    }
    let name = operand.name;
    if matches!(&operand.value, Given::Text(text) if text.starts_with(b"(")) {
        let array = kind.is_some_and(|(array, _)| array);
        if operand.subscript.is_none() && (array || wanted.has(b'a') || wanted.has(b'A')) {
            let map = wanted.has(b'A') || kind == Some((true, true));
            operand.value = compound(shell, &name, operand.value, map)?;
        }
    }
    let inherits = shell.toggles.is(Toggle::LocalInherit);
    let variable = shell.variable(&name);
    let list = operand.subscript.is_some() || matches!(operand.value, Given::List(_));
    let array = list || wanted.has(b'a') || wanted.has(b'A');
    let text = matches!(variable.value, Value::Text(_)) && !variable.readonly;
    if array && wanted.local && text && !inherits && !own {
        // In a function, the text of a variable does not become an element.
        variable.value = if wanted.has(b'A') {
            Value::Map(Default::default())
        } else {
            Value::List(Default::default())
        };
    }
    if !own {
        if wanted.has(b'A') {
            variable.make_array(true);
        } else if wanted.has(b'a') || list {
            variable.make_array(false);
        }
    }
    variable.integer &= !wanted.has(b'n');
    for (letter, flag) in [
        (b'i', &mut variable.integer),
        (b'n', &mut variable.reference),
        (b't', &mut variable.trace),
        (b'x', &mut variable.export),
    ] {
        *flag = (*flag || wanted.has(letter)) && !wanted.drops(letter);
    }
    variable.letters = letters;
    match operand.value {
        Given::Nothing => {}
        Given::Text(text) if targets => variable.value = Value::Text(text),
        Given::Text(mut text) => {
            let integer = variable.integer;
            // The value can use what the subscript changes.
            let place = match &operand.subscript {
                Some(subscript) => {
                    let subscript = shell.subscript_text(&name, subscript)?;
                    // The shell goes on after such an error.
                    let Some(key) = shell.key_or_message(&name, &subscript)? else {
                        return Ok(false);
                    };
                    Place { name: name.clone(), key: Some(key) }
                }
                None => Place {
                    name: name.clone(),
                    key: None,
                },
            };
            if integer {
                let number = shell.evaluate_text(&text, wanted.command.as_bytes())?;
                text = number.to_string().into();
            }
            shell.put(&place, text, operand.append)?;
        }
        Given::List(items) => shell.put_array(&name, items, operand.append)?,
    }
    if wanted.has(b'r') {
        shell.variable(&name).readonly = true;
    }
    let declares = !matches!(&wanted.command[..], "export" | "readonly");
    if stays && (declares || !settled) {
        shell.keep_given(&name, declares);
    }
    Ok(true)
}

/// Whether a value can be the target of a name reference. `added` is what
/// `+=` put at its end.
fn refers(shell: &mut Shell, wanted: &Wanted, operand: &Operand, added: Option<&[u8]>) -> bool {
    let own;
    let target = match &operand.value {
        Given::Text(text) => text,
        Given::List(_) => {
            wanted.says(
                shell,
                &operand.name,
                "reference variable cannot be an array",
            );
            return false;
        }
        Given::Nothing => {
            let variable = shell.variables.get(&operand.name);
            let value = variable.and_then(Variable::text).filter(|v| !v.is_empty());
            let Some(value) = value else { return true };
            own = value.clone();
            &own
        }
    };
    let target = match added {
        // The name itself is refused also where the whole text is another one.
        Some(added) if added == operand.name && !wanted.local => added,
        _ => target,
    };
    let Some((name, _)) = split_reference(target) else {
        let reason: &[u8] = if added.is_some() || target.is_empty() {
            b"': not a valid identifier"
        } else {
            b"': invalid variable name for name reference"
        };
        let written = added.unwrap_or(target);
        let start = [wanted.command.as_bytes(), b": `", written].concat();
        shell.error(&[&start[..], reason].concat());
        return false;
    };
    if name == operand.name {
        if wanted.local {
            let subject = [wanted.command.as_bytes(), b": warning: ", name].concat();
            shell.error_about(&subject, CIRCULAR);
            shell.start_outside(name);
            return true;
        }
        let reason = "nameref variable self references not allowed";
        wanted.says(shell, name, reason);
        return false;
    }
    true
}

/// The elements of text such as `(1 2)`, which `declare -a` reads like the
/// source of an array. A command in it does not run.
fn compound(shell: &mut Shell, name: &[u8], value: Given, map: bool) -> Flow<Given> {
    let Given::Text(text) = value else {
        return Ok(value);
    };
    let mut input = Input::fragment([b"a=", &text[..]].concat(), shell.line);
    let parsed = Parser::new(&mut input, shell).complete_command();
    let ended = input.ended();
    let list = parsed
        .ok()
        .flatten()
        .filter(|list| ended && list.0.len() == 1);
    let command = list.and_then(|mut list| {
        let mut pipeline = list.0.pop()?.and_or.first;
        pipeline.commands.pop()
    });
    let Some(Kind::Simple(mut simple)) = command.map(|command| command.kind) else {
        return Ok(Given::Text(text));
    };
    let alone = simple.words.is_empty() && simple.assignments.len() == 1;
    match simple.assignments.pop().filter(|_| alone).map(|a| a.value) {
        Some(Assigned::Array { elements, .. }) if !crate::variables::any_runs(&elements) => {
            shell.members(name, &elements, map).map(Given::List)
        }
        _ => Ok(Given::Text(text)),
    }
}

/// `unset` as bash has it.
pub fn unset(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let synopsis = "[-f] [-v] [-n] [name ...]";
    let (wanted, names) = match options(shell, args, b"fvn", b"", synopsis) {
        Ok(found) => found,
        Err(status) => return failed(shell, status as u8),
    };
    if wanted.has(b'f') && wanted.has(b'v') {
        shell.error(b"unset: cannot simultaneously unset a function and a variable");
        return failed(shell, 1);
    }
    let mut valid = true;
    for word in names {
        if wanted.has(b'f') {
            valid &= unset_function(shell, word);
            continue;
        }
        let Some((name, subscript)) = split_reference(word) else {
            if !wanted.has(b'v') {
                valid &= unset_function(shell, word);
                continue;
            }
            shell.error(&[b"unset: `", &word[..], b"': not a valid identifier"].concat());
            valid = false;
            continue;
        };
        let mut subscript = subscript.map(<[u8]>::to_vec);
        let mut name = name.to_vec();
        if !wanted.has(b'n') {
            // A reference to the same name goes, and not what it is to.
            if subscript.is_some() || !shell.refers_outside(&name) {
                let (target, own) = shell.follow(&name);
                name = target;
                subscript = own.or(subscript);
            }
        }
        let Some(variable) = shell.variables.get(&name) else {
            if !wanted.has(b'v') && !wanted.has(b'n') && subscript.is_none() {
                valid &= unset_function(shell, word);
            }
            shell.notice(&name);
            continue;
        };
        if variable.readonly {
            let subject = [&args[0][..], b": ", &name].concat();
            shell.error_about(&subject, "cannot unset: readonly variable");
            valid = false;
            continue;
        }
        if variable.own.is_some_and(|own| own.is_fixed().1) {
            shell.error_about(&[&args[0][..], b": ", &name].concat(), "cannot unset");
            valid = false;
            continue;
        }
        let Some(subscript) = subscript else {
            shell.remove_variable(&name);
            continue;
        };
        if let Some(Own::Directories | Own::Aliases | Own::Commands) = variable.own {
            // Only `popd`, `unalias`, and `hash -d` take something away.
            continue;
        }
        let is_array = variable.is_array();
        let every = matches!(&subscript[..], b"@" | b"*");
        if every && is_array && shell.acts_as(51) {
            shell.remove_variable(&name);
            continue;
        }
        if every && is_array && !shell.is_map(&name) {
            shell.variable(&name).value = Value::List(Default::default());
            shell.notice(&name);
            continue;
        }
        if !is_array {
            // It is its own element 0.
            let index = if every {
                None
            } else {
                let subscript = shell.given_subscript(&name, &subscript)?;
                Some(shell.evaluate_text(&subscript, b"")?)
            };
            if index == Some(0) {
                shell.remove_variable(&name);
            } else {
                let subject = [b"unset: ", &name[..]].concat();
                shell.error_about(&subject, "not an array variable");
                valid = false;
            }
            continue;
        }
        let written = subscript;
        let subscript = shell.given_subscript(&name, &written)?;
        let key = if shell.is_map(&name) {
            if shell.bash && subscript.is_empty() {
                let subject = [b"unset: [", &written[..], b"]"].concat();
                shell.error_about(&subject, "bad array subscript");
                valid = false;
                continue;
            }
            shell.key(&name, &subscript)?
        } else {
            let index = shell.evaluate_text(&subscript, b"")?;
            let Some(index) = shell.index(&name, index) else {
                let subject = [b"unset: [", &subscript[..], b"]"].concat();
                shell.error_about(&subject, "bad array subscript");
                valid = false;
                continue;
            };
            Key::Index(index)
        };
        let key = Some(key);
        shell.remove_element(&Place { name, key });
    }
    settle(shell, valid)
}

fn unset_function(shell: &mut Shell, name: &[u8]) -> bool {
    if shell.functions.get(name).is_some_and(|f| f.readonly) {
        let subject = [b"unset: ", name].concat();
        shell.error_about(&subject, "cannot unset: readonly function");
        return false;
    }
    shell.functions.remove(name);
    true
}

impl Shell {
    /// The attributes of a variable, and the command that makes it again.
    fn declaration(&self, name: &[u8], command: &str) -> Option<(String, Bytes)> {
        let charset = self.charset();
        let make = |v: &Variable| {
            let text = v.declaration(name, charset);
            let attributes = v.attributes();
            if command == "declare" {
                return (attributes, text);
            }
            // POSIX lists them with the command that sets the attribute.
            let end = text.iter().skip(8).position(|&b| b == b' ').unwrap_or(0) + 8;
            let kept: String = attributes.chars().filter(|c| "aA".contains(*c)).collect();
            let kept = if kept.is_empty() {
                String::new()
            } else {
                format!(" -{kept}")
            };
            let line = [command.as_bytes(), kept.as_bytes(), &text[end..]].concat();
            (attributes, line)
        };
        let variable = self.variables.get(name)?;
        if variable.reference {
            return Some(make(variable));
        }
        self.with_variable(name, make)
    }

    /// Whether a reference of the function that runs leads to one that it does
    /// not have itself.
    fn leads_outside(&self, name: &[u8]) -> bool {
        let mut now = name;
        for _ in 0..MOST_REFERENCES {
            let text = self.variables.get(now).and_then(Variable::text);
            match text.and_then(|text| split_reference(text)) {
                Some((next, None)) if next != now && self.is_reference(next) => now = next,
                _ => return false,
            }
            if !self.has_own(now) {
                return true;
            }
        }
        false
    }

    /// `local -n name=name` refers to the variable outside every function,
    /// which needs another name for as long as the function runs.
    fn start_outside(&mut self, name: &[u8]) {
        if self.is_outside(name) {
            return;
        }
        if let Some(at) = self.bottom(name) {
            if let Some(variable) = self.layers[at].hidden.take() {
                self.variables.insert(outside(name), variable);
            }
            if let Some(frame) = self.frames.last_mut() {
                frame.outside.push(name.to_vec());
            }
        }
    }

    /// Whether the variable outside every function goes by another name now.
    pub fn is_outside(&self, name: &[u8]) -> bool {
        let mut names = self.frames.iter().flat_map(|frame| &frame.outside);
        names.any(|own| own == name)
    }

    /// Whether a variable is a reference to the one of the same name that is
    /// outside every function.
    fn refers_outside(&self, name: &[u8]) -> bool {
        let variable = self.variables.get(name).filter(|v| v.reference);
        let target = variable.and_then(Variable::text);
        let target = target.and_then(|text| split_reference(text));
        target.is_some_and(|(target, _)| target == name) && self.is_outside(name)
    }

    /// Put these variables back when the function ends.
    pub fn end_outside(&mut self) {
        let names = self
            .frames
            .last_mut()
            .map(|f| std::mem::take(&mut f.outside));
        for name in names.unwrap_or_default() {
            let variable = self.variables.remove(&outside(&name));
            match self.bottom(&name) {
                Some(at) => self.layers[at].hidden = variable,
                None => self.put_back(name, variable),
            }
        }
    }
}

/// Whether a word names a variable, for a built-in with names and elements.
pub fn check_reference(shell: &Shell, command: &str, word: &[u8]) -> bool {
    let valid = match split_reference(word) {
        Some((name, subscript)) => is_name(name) && (shell.bash || subscript.is_none()),
        None => false,
    };
    if !valid {
        let start = [command.as_bytes(), b": `", word].concat();
        shell.error(&[&start[..], b"': not a valid identifier"].concat());
    }
    valid
}
