//! The `umask` built-in.
use crate::{
    ast::Bytes,
    builtins::{letters, write_out},
    shell::{Flow, Shell},
};
use bu_jobs::umask;

pub fn run(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (letters, operands) = match letters(shell, args, b"pS", "[-p] [-S] [mode]") {
        Ok(found) => found,
        Err(status) => return Ok(status),
    };
    if let Some(mode) = operands.first() {
        return Ok(match umask::set(mode) {
            Ok(()) => 0,
            Err(message) => {
                shell.error(&[b"umask: ", &message[..]].concat());
                1
            }
        });
    }
    let current = umask::current();
    let mut text = String::new();
    if letters.contains(&b'p') {
        text.push_str("umask ");
    }
    if letters.contains(&b'S') {
        if letters.contains(&b'p') {
            text.push_str("-S ");
        }
        text.push_str(&umask::symbolic(current));
    } else {
        text.push_str(&format!("{current:04o}"));
    }
    text.push('\n');
    write_out(shell, b"umask", text.as_bytes())
}
