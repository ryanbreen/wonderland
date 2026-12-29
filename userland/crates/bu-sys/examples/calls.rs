//! Makes the system calls that its arguments name, for the suite of strace, on Linux and Breenix.
//!
//! Each argument is a call and what it takes: `calls 'openat -100 "f" 0' 'read $0 *8 8' 'close $0'`.
//! A name is one of the table of strace, or the number itself. What a call takes is
//!
//! - `N`, `-N`, or `0xN`: the number;
//! - `"text"`: a pointer to the bytes and a zero, with the escapes \n, \t, \\, \", and \xHH;
//! - `*N`: a pointer to N zeros;
//! - `{SIZE:VALUE SIZE:VALUE ...}`: a pointer to the values, each in SIZE bytes, where a value can be
//!   any of these, and SIZE is 1, 2, 4, or 8, or 0 for the bytes of a text without its zero;
//!   `~SIZE:VALUE` is the padding before the data of struct epoll_event, which x86-64 has not;
//! - `$N`: what the call with the number N returned, counted from 0.
//!
//! The memory starts at the same address in every run. `fork [` and `thread [` run the calls up to `]` in a
//! child or a thread, and go on at once, `join` waits for the threads, and `spin MS` sleeps.
fn main() {
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    system::main();
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
mod system {
    use std::ffi::c_long;

    extern "C" {
        fn syscall(number: c_long, ...) -> c_long;
        fn mmap(address: *mut u8, length: usize, protection: i32, flags: i32, fd: i32, offset: i64) -> *mut u8;
        fn fork() -> i32;
        fn _exit(status: i32) -> !;
    }

    /// Free in every program, and where Breenix lets a program choose an address itself.
    const START: usize = 0x7000_0000_0000;
    const LENGTH: usize = 0x100_0000;

    /// The memory for what calls point to, and what each call returned.
    #[derive(Clone)]
    struct Memory {
        next: usize,
        results: Vec<c_long>,
    }

    impl Memory {
        fn place(&mut self, bytes: &[u8]) -> u64 {
            let at = self.next;
            self.next = (at + bytes.len()).next_multiple_of(16);
            assert!(self.next <= START + LENGTH, "too much memory");
            // SAFETY: main mapped START..START + LENGTH for reading and writing, and each piece is given out once.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), at as *mut u8, bytes.len()) };
            at as u64
        }

        /// The value at the start of a text, and what follows it.
        fn value<'a>(&mut self, text: &'a str) -> (u64, &'a str) {
            let end = |text: &str| text.find([' ', '}']).unwrap_or(text.len());
            if let Some(rest) = text.strip_prefix('"') {
                let (mut bytes, rest) = unquote(rest);
                bytes.push(0);
                return (self.place(&bytes), rest);
            }
            if let Some(rest) = text.strip_prefix('*') {
                let (count, rest) = rest.split_at(end(rest));
                return (self.place(&vec![0; number(count) as usize]), rest);
            }
            if let Some(rest) = text.strip_prefix('$') {
                let (index, rest) = rest.split_at(end(rest));
                return (self.results[number(index) as usize] as u64, rest);
            }
            if let Some(mut rest) = text.strip_prefix('{') {
                let mut bytes = Vec::new();
                loop {
                    rest = rest.trim_start();
                    if let Some(rest) = rest.strip_prefix('}') {
                        return (self.place(&bytes), rest);
                    }
                    let (size, after) = rest.split_once(':').expect("SIZE:VALUE");
                    let (padding, size) = size.strip_prefix('~').map_or((false, size), |size| (true, size));
                    if size == "0" {
                        let (piece, after) = unquote(after.strip_prefix('"').expect("a text"));
                        bytes.extend(piece);
                        rest = after;
                        continue;
                    }
                    let (value, after) = self.value(after);
                    if !(padding && cfg!(target_arch = "x86_64")) {
                        bytes.extend(&value.to_le_bytes()[..number(size) as usize]);
                    }
                    rest = after;
                }
            }
            let (value, rest) = text.split_at(end(text));
            (number(value), rest)
        }

        fn call(&mut self, text: &str) {
            let (name, mut rest) = text.split_once(' ').unwrap_or((text, ""));
            let called = bu_calls::number(name).unwrap_or_else(|| number(name) as u32);
            let mut arguments = [0u64; 6];
            let mut count = 0;
            loop {
                rest = rest.trim_start();
                if rest.is_empty() {
                    break;
                }
                (arguments[count], rest) = self.value(rest);
                count += 1;
            }
            let [a, b, c, d, e, f] = arguments;
            // SAFETY: the calls are those of a test, whose pointers lead into memory that only calls use.
            let result = unsafe { syscall(called.into(), a, b, c, d, e, f) };
            self.results.push(result);
        }
    }

    fn number(text: &str) -> u64 {
        let (sign, digits) = text.strip_prefix('-').map_or((1, text), |rest| (-1, rest));
        let value = match digits.strip_prefix("0x") {
            Some(digits) => u64::from_str_radix(digits, 16),
            None => digits.parse(),
        };
        let value = value.unwrap_or_else(|_| panic!("not a number: {text}"));
        if sign < 0 {
            value.wrapping_neg()
        } else {
            value
        }
    }

    /// The bytes up to the closing quote, and what follows it.
    fn unquote(text: &str) -> (Vec<u8>, &str) {
        let bytes = text.as_bytes();
        let mut result = Vec::new();
        let mut at = 0;
        while bytes[at] != b'"' {
            if bytes[at] == b'\\' {
                at += 1;
                match bytes[at] {
                    b'n' => result.push(b'\n'),
                    b't' => result.push(b'\t'),
                    b'x' => {
                        result.push(u8::from_str_radix(&text[at + 1..at + 3], 16).expect("two digits"));
                        at += 2;
                    }
                    other => result.push(other),
                }
            } else {
                result.push(bytes[at]);
            }
            at += 1;
        }
        (result, &text[at + 1..])
    }

    fn run(calls: &[String], memory: &mut Memory) {
        let mut threads = Vec::new();
        let mut at = 0;
        while at < calls.len() {
            match calls[at].as_str() {
                kind @ ("fork [" | "thread [") => {
                    let mut depth = 1;
                    let start = at + 1;
                    while depth > 0 {
                        at += 1;
                        match calls[at].as_str() {
                            "]" => depth -= 1,
                            word if word.ends_with('[') => depth += 1,
                            _ => (),
                        }
                    }
                    let block = calls[start..at].to_vec();
                    let mut own = memory.clone();
                    if kind == "fork [" {
                        // SAFETY: the child makes system calls and ends, without a word to what the parent has.
                        let child = unsafe { fork() };
                        if child == 0 {
                            run(&block, &mut own);
                            // SAFETY: this ends the process.
                            unsafe { _exit(0) };
                        }
                        memory.results.push(child.into());
                    } else {
                        // A part of the memory of its own.
                        own.next += 0x10_0000;
                        memory.next += 0x20_0000;
                        threads.push(std::thread::spawn(move || run(&block, &mut own)));
                    }
                }
                "join" => threads.drain(..).for_each(|thread| thread.join().expect("a thread")),
                word => match word.strip_prefix("spin ") {
                    Some(time) => std::thread::sleep(std::time::Duration::from_millis(number(time))),
                    None => memory.call(word),
                },
            }
            at += 1;
        }
    }

    pub fn main() {
        // PROT_READ | PROT_WRITE, and MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS.
        // SAFETY: nothing of the program lies at this address, which mmap(2) is asked for.
        let at = unsafe { mmap(START as *mut u8, LENGTH, 3, 0x32, -1, 0) };
        assert_eq!(at as usize, START);
        let calls: Vec<String> = std::env::args().skip(1).collect();
        run(&calls, &mut Memory { next: START, results: Vec::new() });
    }
}
