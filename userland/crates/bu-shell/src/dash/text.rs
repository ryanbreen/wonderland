//! The text that names a job. dash makes it from the commands as it has read
//! them, not from their source.
use crate::ast::*;
use std::rc::Rc;

/// The text of a list that runs in the background. One that is a pipeline has
/// a text for each of its processes.
pub fn and_or(list: &AndOr) -> Rc<[u8]> {
    if list.rest.is_empty() && !list.first.bang {
        return list.first.text.clone();
    }
    let mut out = Vec::new();
    and_or_to(&mut out, list);
    out.into()
}

/// The texts of the processes of a pipeline, with a NUL between them.
pub fn pipeline(commands: &[Command]) -> Rc<[u8]> {
    let mut out = Vec::new();
    for (index, one) in commands.iter().enumerate() {
        if index > 0 {
            out.push(0);
        }
        command(&mut out, one);
    }
    out.into()
}

fn and_or_to(out: &mut Bytes, list: &AndOr) {
    pipeline_to(out, &list.first);
    for (and, next) in &list.rest {
        out.extend(if *and { b" && " } else { b" || " });
        pipeline_to(out, next);
    }
}

fn pipeline_to(out: &mut Bytes, pipeline: &Pipeline) {
    out.extend(pipeline.bang.then_some(b'!'));
    for (index, one) in pipeline.commands.iter().enumerate() {
        if index > 0 {
            out.extend(b" | ");
        }
        command(out, one);
    }
}

fn list(out: &mut Bytes, list: &List) {
    let last = list.0.len().saturating_sub(1);
    for (index, item) in list.0.iter().enumerate() {
        and_or_to(out, &item.and_or);
        match (item.background, index == last) {
            (true, true) => out.extend(b" &"),
            (true, false) => out.extend(b" & "),
            (false, true) => {}
            (false, false) => out.extend(b"; "),
        }
    }
}

fn command(out: &mut Bytes, command: &Command) {
    match &command.kind {
        Kind::Simple(simple) => {
            for (index, argument) in simple.words.iter().enumerate() {
                if index > 0 {
                    out.push(b' ');
                }
                match argument {
                    Argument::Word(word) => parts(out, &word.0, false),
                    Argument::Assignment(assignment) => {
                        out.extend(&assignment.name);
                        out.push(b'=');
                        if let Assigned::Word(word) = &assignment.value {
                            parts(out, &word.0, false);
                        }
                    }
                }
            }
        }
        Kind::Brace(body) => list(out, body),
        Kind::Subshell(body) => {
            out.push(b'(');
            list(out, body);
            out.push(b')');
        }
        Kind::For(run) => {
            out.extend(b"for ");
            out.extend(&run.name);
            out.extend(b" in ");
            match &run.words {
                Some(words) => {
                    for (index, word) in words.iter().enumerate() {
                        if index > 0 {
                            out.push(b' ');
                        }
                        parts(out, &word.0, false);
                    }
                }
                None => out.extend(b"\"${@}\""),
            }
            out.extend(b"; do ");
            list(out, &run.body);
            out.extend(b"; done");
        }
        Kind::Case { word, arms } => {
            out.extend(b"case ");
            parts(out, &word.0, false);
            out.extend(b" in ");
            for arm in arms {
                for (index, pattern) in arm.patterns.iter().enumerate() {
                    if index > 0 {
                        out.push(b'|');
                    }
                    parts(out, &pattern.0, false);
                }
                out.extend(b") ");
                list(out, &arm.body);
                out.extend(b";; ");
            }
            out.extend(b"esac");
        }
        Kind::If { arms, otherwise } => conditional(out, arms, otherwise.as_ref()),
        Kind::Loop {
            until,
            condition,
            body,
        } => {
            out.extend(if *until { &b"until "[..] } else { b"while " });
            list(out, condition);
            out.extend(b"; do ");
            list(out, body);
            out.extend(b"; done");
        }
        Kind::Function { name, .. } => {
            out.extend(name);
            out.extend(b"() { ... }");
        }
        // The grammar of dash has no others.
        _ => {}
    }
    for redirect in &command.redirects {
        redirection(out, redirect);
    }
}

fn conditional(out: &mut Bytes, arms: &[(List, List)], otherwise: Option<&List>) {
    let Some(((condition, body), rest)) = arms.split_first() else {
        return;
    };
    out.extend(b"if ");
    list(out, condition);
    out.extend(b"; then ");
    list(out, body);
    if !rest.is_empty() {
        out.extend(b"; else ");
        conditional(out, rest, otherwise);
    } else if let Some(otherwise) = otherwise {
        out.extend(b"; else ");
        list(out, otherwise);
    }
    out.extend(b"; fi");
}

fn redirection(out: &mut Bytes, redirect: &Redirect) {
    if !out.is_empty() {
        out.push(b' ');
    }
    let (operator, own, word) = match &redirect.target {
        Target::Read(word) => ("<", 0, word),
        Target::Write { word, clobber } => (if *clobber { ">|" } else { ">" }, 1, word),
        Target::Append(word) => (">>", 1, word),
        Target::ReadWrite(word) => ("<>", 0, word),
        Target::Duplicate { word, output: true } => (">&", 1, word),
        Target::Duplicate { word, .. } => ("<&", 0, word),
        _ => {
            out.extend(b"<<...");
            return;
        }
    };
    out.extend(format!("{}{operator}", redirect.fd.unwrap_or(own)).as_bytes());
    parts(out, &word.0, false);
}

/// The text of a word. Inside double quotes a literal text needs no more.
fn parts(out: &mut Bytes, list: &[Part], quoted: bool) {
    for part in list {
        match part {
            Part::Quoted(text) if quoted => {
                for &byte in text {
                    if matches!(byte, b'"' | b'$' | b'`') {
                        out.push(b'\\');
                    }
                    out.push(byte);
                }
            }
            Part::Lit(text) | Part::Quoted(text) => out.extend(text),
            Part::Tilde(user) => {
                out.push(b'~');
                out.extend(user);
            }
            Part::Param(param) => parameter(out, param, quoted),
            Part::Command(_) => out.extend(b"$(...)"),
            Part::Arith(inner) => {
                out.extend(b"$((");
                parts(out, inner, true);
                out.extend(b"))");
            }
            Part::Double(inner) => {
                out.push(b'"');
                parts(out, inner, true);
                out.push(b'"');
            }
            _ => {}
        }
    }
}

fn parameter(out: &mut Bytes, param: &Param, quoted: bool) {
    out.extend(b"${");
    out.extend(matches!(param.op, Op::Length).then_some(b'#'));
    match &param.name {
        Name::Var(name) => out.extend(name),
        Name::Positional(number) => out.extend(number.to_string().bytes()),
        Name::Special(letter) => out.push(*letter),
        _ => {}
    }
    match &param.op {
        Op::Test {
            colon,
            action,
            word,
        } => {
            out.extend(colon.then_some(b':'));
            out.push(*action);
            parts(out, &word.0, quoted);
        }
        Op::Trim {
            suffix,
            longest,
            pattern,
        } => {
            let sign = if *suffix { b'%' } else { b'#' };
            out.push(sign);
            out.extend(longest.then_some(sign));
            parts(out, &pattern.0, false);
        }
        _ => {}
    }
    out.push(b'}');
}
