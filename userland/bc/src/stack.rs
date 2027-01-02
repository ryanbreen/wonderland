//! Room for statements that nest deeply and functions that call themselves.
use std::thread;

/// Without a thread of its own, the program counts on this much.
const SMALL: usize = 4 << 20;
pub const LARGE: usize = 256 << 20;
/// Left for whatever runs between two checks.
const RESERVE: usize = 256 << 10;

fn here() -> usize {
    let local = 0u8;
    std::hint::black_box(std::ptr::from_ref(&local)).addr()
}

/// The end of the stack that the program may use.
#[derive(Clone, Copy, Default)]
pub struct Stack(usize);

impl Stack {
    fn new(size: usize) -> Self {
        Self(here().saturating_sub(size - RESERVE))
    }
    pub fn full(self) -> bool {
        here() < self.0
    }
}

/// Call `f` on a stack of `size` bytes. The system lends it as it fills.
pub fn with<T: Send>(size: usize, f: impl Fn(Stack) -> T + Sync) -> T {
    thread::scope(|scope| {
        let large = || f(Stack::new(size));
        match thread::Builder::new()
            .stack_size(size)
            .spawn_scoped(scope, large)
        {
            Ok(thread) => thread
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            Err(_) => f(Stack::new(SMALL)),
        }
    })
}

#[test]
fn deep_statements_and_functions_end_in_an_error() {
    use crate::{parser, Machine};
    let run = |text: &str, stack| {
        let mut m = Machine {
            ibase: 10,
            obase: 10,
            stack,
            ..Default::default()
        };
        m.lexer.line(text.as_bytes(), 1, false);
        let (notes, body) =
            parser::parse(&m.lexer, 2, (&mut m.voids, &mut m.names), stack, &mut None);
        let notes: Vec<_> = notes.into_iter().map(|note| note.message).collect();
        match body {
            None => Err(notes.concat()),
            Some(body) => m.list(&body).map(|_| ()),
        }
    };
    with(2 << 20, |stack| {
        let nested = format!("a={}1{}\n", "(".repeat(100_000), ")".repeat(100_000));
        assert_eq!(run(&nested, stack), Err("memory exhausted".into()));
        let braces = format!("{}a=1{}\n", "{".repeat(100_000), "}".repeat(100_000));
        assert_eq!(run(&braces, stack), Err("memory exhausted".into()));
        let mut words = "a=1;".repeat(100_000);
        words.push('\n');
        assert_eq!(run(&words, stack), Ok(()));
        // Operators side by side nest nothing, however many they are.
        let sum = format!("a=1{}\n", "+1".repeat(1_000_000));
        assert_eq!(run(&sum, stack), Ok(()));
    });
}
