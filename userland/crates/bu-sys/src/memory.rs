//! memcmp(3), and on x86-64 memcpy(3) and memmove(3), for our static programs on Linux.
//!
//! The compiler calls these for every comparison, copy, and move of more than a few bytes.
//! The memcmp of musl goes byte by byte, and its memcpy for x86-64 starts a string
//! instruction also for a few bytes. A tree that is keyed by names, a sort, or a structure
//! that is passed on spends its time there. These have the names of the C library's, so the
//! linker takes them for the whole program and leaves out the others.
//!
//! They are in assembler because the optimizer makes a loop that copies or compares into a
//! call of the very function that it is in.

// SAFETY: both arguments are readable for the length, by the contract of memcmp(3), and only
// the bytes in it are read: blocks of 16 from the start, and one that ends where the texts
// do. A shorter text is read in the same way with 8, 4, or 1. Only registers that a function
// may change are changed.
#[cfg(target_arch = "aarch64")]
core::arch::global_asm!(
    ".pushsection .text.memcmp,\"ax\",@progbits",
    ".globl memcmp",
    ".type memcmp, @function",
    ".p2align 5",
    "memcmp:",
    "subs x6, x2, #16",
    "b.lo 4f",
    "add x9, x0, x6",
    "add x10, x1, x6",
    "2: ldp x3, x4, [x0], #16",
    "ldp x7, x8, [x1], #16",
    "cmp x3, x7",
    "ccmp x4, x8, #0, eq",
    "b.ne 3f",
    "cmp x0, x9",
    "b.lo 2b",
    "ldp x3, x4, [x9]",
    "ldp x7, x8, [x10]",
    "cmp x3, x7",
    "ccmp x4, x8, #0, eq",
    "b.ne 3f",
    "mov w0, #0",
    "ret",
    // One of the two words differs, and the first that does decides.
    "3: cmp x3, x7",
    "csel x3, x3, x4, ne",
    "csel x7, x7, x8, ne",
    // The first byte in memory counts most.
    "9: rev x3, x3",
    "rev x7, x7",
    "cmp x3, x7",
    "cset w0, ne",
    "cneg w0, w0, lo",
    "ret",
    "4: tbz x2, #3, 5f",
    "ldr x3, [x0]",
    "ldr x7, [x1]",
    "cmp x3, x7",
    "b.ne 9b",
    "sub x2, x2, #8",
    "ldr x3, [x0, x2]",
    "ldr x7, [x1, x2]",
    "cmp x3, x7",
    "b.ne 9b",
    "mov w0, #0",
    "ret",
    "5: tbz x2, #2, 6f",
    "ldr w3, [x0]",
    "ldr w7, [x1]",
    "cmp x3, x7",
    "b.ne 9b",
    "sub x2, x2, #4",
    "ldr w3, [x0, x2]",
    "ldr w7, [x1, x2]",
    "cmp x3, x7",
    "b.ne 9b",
    "mov w0, #0",
    "ret",
    "6: cbz x2, 8f",
    "7: ldrb w3, [x0], #1",
    "ldrb w7, [x1], #1",
    "subs w3, w3, w7",
    "b.ne 8f",
    "subs x2, x2, #1",
    "b.ne 7b",
    "8: cmp x2, #0",
    "csel w0, w3, wzr, ne",
    "ret",
    ".size memcmp, . - memcmp",
    ".popsection",
);

// SAFETY: as above.
#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".pushsection .text.memcmp,\"ax\",@progbits",
    ".globl memcmp",
    ".type memcmp, @function",
    ".p2align 5",
    "memcmp:",
    "cmp rdx, 16",
    "jb 4f",
    "xor r8d, r8d",
    "sub rdx, 16",
    "2: movdqu xmm0, [rdi + r8]",
    "movdqu xmm1, [rsi + r8]",
    "pcmpeqb xmm1, xmm0",
    "pmovmskb eax, xmm1",
    "xor eax, 0xffff",
    "jnz 3f",
    "add r8, 16",
    "cmp r8, rdx",
    "jb 2b",
    "mov r8, rdx",
    "movdqu xmm0, [rdi + r8]",
    "movdqu xmm1, [rsi + r8]",
    "pcmpeqb xmm1, xmm0",
    "pmovmskb eax, xmm1",
    "xor eax, 0xffff",
    "jnz 3f",
    "ret",
    // The lowest bit is for the first byte that differs.
    "3: bsf ecx, eax",
    "add r8, rcx",
    "movzx eax, byte ptr [rdi + r8]",
    "movzx ecx, byte ptr [rsi + r8]",
    "sub eax, ecx",
    "ret",
    "4: cmp edx, 8",
    "jb 5f",
    "mov rax, [rdi]",
    "mov rcx, [rsi]",
    "cmp rax, rcx",
    "jne 9f",
    "mov rax, [rdi + rdx - 8]",
    "mov rcx, [rsi + rdx - 8]",
    "cmp rax, rcx",
    "jne 9f",
    "xor eax, eax",
    "ret",
    "5: cmp edx, 4",
    "jb 6f",
    "mov eax, [rdi]",
    "mov ecx, [rsi]",
    "cmp eax, ecx",
    "jne 9f",
    "mov eax, [rdi + rdx - 4]",
    "mov ecx, [rsi + rdx - 4]",
    "cmp eax, ecx",
    "jne 9f",
    "xor eax, eax",
    "ret",
    "6: xor eax, eax",
    "test edx, edx",
    "jz 8f",
    "7: movzx eax, byte ptr [rdi]",
    "movzx ecx, byte ptr [rsi]",
    "sub eax, ecx",
    "jnz 8f",
    "inc rdi",
    "inc rsi",
    "dec edx",
    "jnz 7b",
    "8: ret",
    // The first byte in memory counts most.
    "9: bswap rax",
    "bswap rcx",
    "cmp rax, rcx",
    "sbb eax, eax",
    "or eax, 1",
    "ret",
    ".size memcmp, . - memcmp",
    ".popsection",
);

// SAFETY: the first argument is writable and the second readable for the length, by the
// contracts of memcpy(3) and memmove(3), and nothing outside of it is touched. Up to 64
// bytes, all are read before the first is written, so the two can overlap. A longer text goes
// in blocks, each read before it is written, and its first and last 64 bytes are read before
// everything and written after it. The blocks go up where the target is lower, and
// down where it is higher and overlaps, so none is overwritten before it is read. Only
// registers that a function may change are changed, and the direction flag is clear, as it is
// on entry to every function.
#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".pushsection .text.memcpy,\"ax\",@progbits",
    ".globl memcpy",
    ".globl memmove",
    ".type memcpy, @function",
    ".type memmove, @function",
    ".p2align 5",
    "memcpy:",
    "memmove:",
    "mov rax, rdi",
    "cmp rdx, 16",
    "jb 7f",
    "movups xmm0, [rsi]",
    "movups xmm1, [rsi + rdx - 16]",
    "cmp rdx, 32",
    "ja 2f",
    "movups [rdi], xmm0",
    "movups [rdi + rdx - 16], xmm1",
    "ret",
    "2: movups xmm2, [rsi + 16]",
    "movups xmm3, [rsi + rdx - 32]",
    "cmp rdx, 64",
    "ja 3f",
    "movups [rdi], xmm0",
    "movups [rdi + 16], xmm2",
    "movups [rdi + rdx - 32], xmm3",
    "movups [rdi + rdx - 16], xmm1",
    "ret",
    // More than 64: xmm0, xmm2, xmm4, and xmm5 are the first 64 bytes, and xmm1, xmm3, xmm6,
    // and xmm7 the last.
    "3: movups xmm4, [rsi + 32]",
    "movups xmm5, [rsi + 48]",
    "movups xmm6, [rsi + rdx - 48]",
    "movups xmm7, [rsi + rdx - 64]",
    "mov r8, rdi",
    "lea r9, [rdi + rdx]",
    "mov rcx, rdi",
    "sub rcx, rsi",
    "cmp rcx, rdx",
    "jb 5f",
    // Up. The blocks start where the target is at a multiple of 16.
    "lea rcx, [rdi + 16]",
    "and rcx, -16",
    "sub rcx, rdi",
    "add rdi, rcx",
    "add rsi, rcx",
    "sub rdx, rcx",
    "cmp rdx, 2048",
    "jae 4f",
    "sub rdx, 64",
    "jbe 6f",
    "8: movups xmm8, [rsi]",
    "movups xmm9, [rsi + 16]",
    "movups xmm10, [rsi + 32]",
    "movups xmm11, [rsi + 48]",
    "movaps [rdi], xmm8",
    "movaps [rdi + 16], xmm9",
    "movaps [rdi + 32], xmm10",
    "movaps [rdi + 48], xmm11",
    "add rsi, 64",
    "add rdi, 64",
    "sub rdx, 64",
    "ja 8b",
    "jmp 6f",
    "4: mov rcx, rdx",
    "shr rcx, 3",
    "rep movsq",
    "jmp 6f",
    // Down, from the end.
    "5: sub rdx, 64",
    "jbe 6f",
    "9: movups xmm8, [rsi + rdx]",
    "movups xmm9, [rsi + rdx + 16]",
    "movups xmm10, [rsi + rdx + 32]",
    "movups xmm11, [rsi + rdx + 48]",
    "movups [rdi + rdx], xmm8",
    "movups [rdi + rdx + 16], xmm9",
    "movups [rdi + rdx + 32], xmm10",
    "movups [rdi + rdx + 48], xmm11",
    "sub rdx, 64",
    "ja 9b",
    "6: movups [r8], xmm0",
    "movups [r8 + 16], xmm2",
    "movups [r8 + 32], xmm4",
    "movups [r8 + 48], xmm5",
    "movups [r9 - 64], xmm7",
    "movups [r9 - 48], xmm6",
    "movups [r9 - 32], xmm3",
    "movups [r9 - 16], xmm1",
    "ret",
    "7: cmp edx, 8",
    "jb 2f",
    "mov rcx, [rsi]",
    "mov r8, [rsi + rdx - 8]",
    "mov [rdi], rcx",
    "mov [rdi + rdx - 8], r8",
    "ret",
    "2: cmp edx, 4",
    "jb 3f",
    "mov ecx, [rsi]",
    "mov r8d, [rsi + rdx - 4]",
    "mov [rdi], ecx",
    "mov [rdi + rdx - 4], r8d",
    "ret",
    "3: test edx, edx",
    "jz 4f",
    "movzx ecx, byte ptr [rsi]",
    "movzx r8d, byte ptr [rsi + rdx - 1]",
    "lea r10, [rdi + rdx - 1]",
    "shr edx, 1",
    "movzx r9d, byte ptr [rsi + rdx]",
    "mov [rdi], cl",
    "mov [rdi + rdx], r9b",
    "mov [r10], r8b",
    "4: ret",
    ".size memcpy, . - memcpy",
    ".size memmove, . - memmove",
    ".popsection",
);

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;

    /// A text that repeats after 251 bytes, which no block does.
    fn text(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn texts_compare_by_their_first_different_byte() {
        let one = text(400);
        for start in [0, 1, 7, 9] {
            for len in (0..200).chain([255, 256, 300]) {
                let one = &one[start..start + len];
                let mut other = [&[0; 3], one, &[1]].concat();
                assert_eq!(one.cmp(&other[3..3 + len]), Ordering::Equal);
                for at in 0..len {
                    // The bytes after it, which say the opposite, do not count.
                    for (first, rest) in [(1, 255), (255, 1)] {
                        for (i, byte) in other[3 + at..3 + len].iter_mut().enumerate() {
                            *byte = one[at + i].wrapping_add(if i == 0 { first } else { rest });
                        }
                        let expected = one[at].cmp(&other[3 + at]);
                        assert_eq!(one.cmp(&other[3..3 + len]), expected, "{len} {at}");
                        assert_eq!(other[3..3 + len].cmp(one), expected.reverse(), "{len} {at}");
                    }
                    other[3 + at] = one[at];
                    other[3 + at..3 + len].copy_from_slice(&one[at..]);
                }
            }
        }
    }

    #[test]
    fn a_text_moves_any_way() {
        let before = text(6000);
        let lengths = (0..300).chain([
            511, 1000, 2047, 2048, 2063, 2064, 2080, 2111, 2112, 2113, 4096, 5000,
        ]);
        for len in lengths {
            for (from, to) in [
                (400, 400),
                (400, 401),
                (401, 400),
                (400, 403),
                (407, 400),
                (400, 408),
                (415, 400),
                (400, 416),
                (417, 400),
                (400, 431),
                (463, 400),
                (400, 464),
                (465, 400),
                (400, 480),
                (900, 0),
                (0, 900),
                (3, 800),
            ] {
                let mut after = before.clone();
                after.copy_within(from..from + len, to);
                let expected = |i: usize| {
                    before[if (to..to + len).contains(&i) {
                        i - to + from
                    } else {
                        i
                    }]
                };
                let wrong = after
                    .iter()
                    .enumerate()
                    .position(|(i, &byte)| byte != expected(i));
                assert_eq!(wrong, None, "{len} bytes from {from} to {to}");
                let mut copy = vec![255; len + 40];
                copy[to % 20..][..len].copy_from_slice(&before[from..from + len]);
                assert!(copy[..to % 20].iter().all(|&byte| byte == 255), "{len}");
                assert_eq!(&copy[to % 20..][..len], &before[from..from + len], "{len}");
                assert!(
                    copy[to % 20 + len..].iter().all(|&byte| byte == 255),
                    "{len}"
                );
            }
        }
    }
}
