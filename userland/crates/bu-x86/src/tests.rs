use super::*;

fn show(inst: &Inst) -> String {
    let mut out = String::new();
    for token in &inst.tokens {
        match token {
            Token::Text(_, text) => out += text,
            Token::Target(n) | Token::Note(n) => out += &format!("{n:#x}"),
        }
    }
    out
}
fn options(bits: u8, intel: bool) -> Options {
    Options {
        bits,
        intel,
        swapped: !intel,
        suffix: false,
        data: None,
        address: None,
    }
}

/// The mode, the bytes, and what objdump 2.44 writes for them in each syntax.
#[rustfmt::skip]
const SAMPLES: &[(u8, &str, &str, &str)] = &[
    (64, "4889e5", "mov    %rsp,%rbp", "mov    rbp,rsp"),
    (64, "488d3d11223344", "lea    0x44332211(%rip),%rdi        # 0x44332218", "lea    rdi,[rip+0x44332211]        # 0x44332218"),
    (64, "ff2511223344", "jmp    *0x44332211(%rip)        # 0x44332217", "jmp    QWORD PTR [rip+0x44332211]        # 0x44332217"),
    (64, "f3a4", "rep movsb %ds:(%rsi),%es:(%rdi)", "rep movs BYTE PTR es:[rdi],BYTE PTR ds:[rsi]"),
    (64, "f0480fb10f", "lock cmpxchg %rcx,(%rdi)", "lock cmpxchg QWORD PTR [rdi],rcx"),
    (64, "48b81122334455667788", "movabs $0x8877665544332211,%rax", "movabs rax,0x8877665544332211"),
    (64, "e811223344", "call   0x44332216", "call   0x44332216"),
    (64, "7505", "jne    0x7", "jne    0x7"),
    (64, "2e7505", "jne,pn 0x8", "cs jne 0x8"),
    (64, "f2e911223344", "bnd jmp 0x44332217", "bnd jmp 0x44332217"),
    (64, "4c8b04c511223344", "mov    0x44332211(,%rax,8),%r8", "mov    r8,QWORD PTR [rax*8+0x44332211]"),
    (64, "660f6fc1", "movdqa %xmm1,%xmm0", "movdqa xmm0,xmm1"),
    (64, "f30f6f07", "movdqu (%rdi),%xmm0", "movdqu xmm0,XMMWORD PTR [rdi]"),
    (64, "c5f877", "vzeroupper", "vzeroupper"),
    (64, "c5fd6f4720", "vmovdqa 0x20(%rdi),%ymm0", "vmovdqa ymm0,YMMWORD PTR [rdi+0x20]"),
    (64, "c4e27d180511223344", "vbroadcastss 0x44332211(%rip),%ymm0        # 0x4433221a", "vbroadcastss ymm0,DWORD PTR [rip+0x44332211]        # 0x4433221a"),
    (64, "62f17c48104701", "vmovups 0x40(%rdi),%zmm0", "vmovups zmm0,ZMMWORD PTR [rdi+0x40]"),
    (64, "62f27d4a185701", "vbroadcastss 0x4(%rdi),%zmm2{%k2}", "vbroadcastss zmm2{k2},DWORD PTR [rdi+0x4]"),
    (64, "660f3a44c111", "pclmulhqhqdq %xmm1,%xmm0", "pclmulhqhqdq xmm0,xmm1"),
    (64, "d9c1", "fld    %st(1)", "fld    st(1)"),
    (64, "dec9", "fmulp  %st,%st(1)", "fmulp  st(1),st"),
    (64, "0f0fc1bf", "pavgusb %mm1,%mm0", "pavgusb mm0,mm1"),
    (64, "660f1f440000", "nopw   0x0(%rax,%rax,1)", "nop    WORD PTR [rax+rax*1+0x0]"),
    (64, "f390", "pause", "pause"),
    (64, "9bd93f", "fstcw  (%rdi)", "fstcw  WORD PTR [rdi]"),
    (64, "06", "(bad)", "(bad)"),
    (64, "64488b042528000000", "mov    %fs:0x28,%rax", "mov    rax,QWORD PTR fs:0x28"),
    (64, "c4e2790004c1", "vpshufb (%rcx,%rax,8),%xmm0,%xmm0", "vpshufb xmm0,xmm0,XMMWORD PTR [rcx+rax*8]"),
    (64, "4d8d140c", "lea    (%r12,%rcx,1),%r10", "lea    r10,[r12+rcx*1]"),
    (32, "55", "push   %ebp", "push   ebp"),
    (32, "a111223344", "mov    0x44332211,%eax", "mov    eax,ds:0x44332211"),
    (32, "c41e", "les    (%esi),%ebx", "les    ebx,FWORD PTR [esi]"),
    (32, "66b81122", "mov    $0x2211,%ax", "mov    ax,0x2211"),
    (32, "c3", "ret", "ret"),
    (32, "0fb6c0", "movzbl %al,%eax", "movzx  eax,al"),
    (32, "cd80", "int    $0x80", "int    0x80"),
    (32, "6590", "gs nop", "gs nop"),
    (32, "62f17c4828c1", "vmovaps %zmm1,%zmm0", "vmovaps zmm0,zmm1"),
    (32, "c5f828c1", "vmovaps %xmm1,%xmm0", "vmovaps xmm0,xmm1"),
    (32, "2e8d742600", "lea    %cs:0x0(%esi,%eiz,1),%esi", "lea    esi,cs:[esi+eiz*1+0x0]"),
    (32, "8f00", "pop    (%eax)", "pop    DWORD PTR [eax]"),
    (32, "9a112233445566", "lcall  $0x6655,$0x44332211", "call   0x6655:0x44332211"),
    (16, "b81122", "mov    $0x2211,%ax", "mov    ax,0x2211"),
    (16, "6633c0", "xor    %eax,%eax", "xor    eax,eax"),
    (16, "ea11223344", "ljmp   $0x4433,$0x2211", "jmp    0x4433:0x2211"),
    (16, "8b4702", "mov    0x2(%bx),%ax", "mov    ax,WORD PTR [bx+0x2]"),
    (16, "e80100", "call   0x4", "call   0x4"),
];

#[test]
fn both_syntaxes() {
    for (bits, hex, att, intel) in SAMPLES {
        let code: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        for (syntax, text) in [(false, att), (true, intel)] {
            let inst = decode(&code, 0, options(*bits, syntax)).unwrap();
            assert_eq!(
                (show(&inst).trim_end(), inst.size),
                (*text, code.len()),
                "{hex}"
            );
        }
        // Without its last byte, the instruction has not ended.
        let cut = decode(&code[..code.len() - 1], 0, options(*bits, false));
        assert!(cut.is_none_or(|i| i.size < code.len()), "{hex}");
    }
}

#[test]
fn branches() {
    let target = |code: &[u8]| {
        decode(code, 0x1000, options(64, false))
            .unwrap()
            .branch
            .unwrap()
    };
    assert_eq!(target(&[0xe8, 0xfb, 0xff, 0xff, 0xff]).target, 0x1000);
    assert_eq!(target(&[0x75, 0x02]).target, 0x1004);
    assert!(decode(&[0xff, 0xe0], 0, options(64, false))
        .unwrap()
        .branch
        .is_none());
}

/// Whatever the bytes are, an instruction is 1 to 15 bytes long and has a name.
#[test]
fn random_bytes() {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut code = [0; 24];
    for turn in 0..300_000_u32 {
        for byte in &mut code {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            *byte = (state >> 32) as u8;
        }
        // One turn in two starts with an escape to the larger maps.
        if turn % 2 == 0 {
            code[0] = [0x0f, 0x62, 0xc4, 0x8f, 0x66, 0xf3, 0xd5, 0x9b][turn as usize / 2 % 8]
        }
        for bits in [16, 32, 64] {
            let mut o = options(bits, turn % 3 == 0);
            o.suffix = turn % 5 == 0;
            o.data = [None, Some(16), Some(32)][turn as usize / 7 % 3];
            let size = 1 + turn as usize % code.len();
            let inst = decode(&code[..size], turn.into(), o);
            assert!(inst.is_some() || size < LONGEST);
            if let Some(inst) = inst {
                assert!((1..=LONGEST.min(size)).contains(&inst.size), "{code:x?}");
                assert!(!show(&inst).is_empty());
            }
        }
    }
}
