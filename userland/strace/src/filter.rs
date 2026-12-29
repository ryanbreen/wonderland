//! The filter of --seccomp-bpf, which lets the kernel pass the calls that nobody wants to see.
use crate::sets::Calls;
use bu_sys::privilege::Instruction;

/// seccomp(2): the call stops for its tracer, or goes on.
const TRACE: u32 = 0x7ff0_0000;
const ALLOW: u32 = 0x7fff_0000;

// bpf(4) and linux/filter.h: load a word, compare with a constant, and return.
const LOAD: u16 = 0x20;
const JUMP_EQUAL: u16 = 0x15;
const JUMP_LEAST: u16 = 0x35;
const RETURN: u16 = 0x06;

/// The AUDIT_ARCH number of this processor's own programs (linux/audit.h).
pub const MACHINE: u32 = if cfg!(target_arch = "x86_64") { 0xc000_003e } else { 0xc000_00b7 };

/// A program that stops for the tracer at each of the calls, and at all of a program of another kind.
pub fn program(calls: &Calls) -> Vec<Instruction> {
    let new = |code, jump_true, jump_false, value| Instruction { code, jump_true, jump_false, value };
    let mut program = vec![
        // struct seccomp_data: the kind of program is at 4, and the number of the call at 0.
        new(LOAD, 0, 0, 4),
        new(JUMP_EQUAL, 1, 0, MACHINE),
        new(RETURN, 0, 0, TRACE),
        new(LOAD, 0, 0, 0),
    ];
    for (first, last) in calls.ranges() {
        // Above the range: look at the next one. Below it: no range has the number, because they go up.
        if last != u32::MAX {
            program.push(new(JUMP_LEAST, 3, 0, last + 1));
        }
        program.push(new(JUMP_LEAST, 1, 0, first));
        program.push(new(RETURN, 0, 0, ALLOW));
        program.push(new(RETURN, 0, 0, TRACE));
    }
    program.push(new(RETURN, 0, 0, ALLOW));
    program
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a program returns for a call.
    fn run(program: &[Instruction], machine: u32, call: u32) -> u32 {
        let (mut at, mut value) = (0, 0);
        loop {
            let step = &program[at];
            at += 1;
            let taken = match step.code {
                LOAD => {
                    value = if step.value == 4 { machine } else { call };
                    continue;
                }
                RETURN => return step.value,
                JUMP_EQUAL => value == step.value,
                _ => value >= step.value,
            };
            at += usize::from(if taken { step.jump_true } else { step.jump_false });
        }
    }

    #[test]
    fn chosen_calls_stop() {
        for set in ["openat", "!openat", "%file", "none", "all"] {
            let calls = Calls::parse(set.as_bytes()).ok().unwrap();
            let program = program(&calls);
            for call in 0..600 {
                let expected = if calls.has(true, call) { TRACE } else { ALLOW };
                assert_eq!(run(&program, MACHINE, call), expected, "{set} {call}");
            }
            assert_eq!(run(&program, 1, 3), TRACE);
        }
    }
}
