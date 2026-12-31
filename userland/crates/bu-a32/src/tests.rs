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
/// An instruction as a word: a short one of T32 has nothing above its 16 bits.
fn read(is_thumb: bool, word: u32, block: Option<u8>, names: Names) -> Option<Inst> {
    match (is_thumb, word >> 16) {
        (false, _) => arm(word, 0x1000, names),
        (true, 0) => thumb(word as u16, 0, 0x1000, block, names),
        (true, first) => thumb(first as u16, word as u16, 0x1000, block, names),
    }
}

/// Whether the word is T32, the word, and what objdump 2.44 writes for it. The words were
/// picked at random for every few lines of the tables.
#[rustfmt::skip]
const SAMPLES: &[(bool, u32, &str)] = &[
    (false, 0xf1010000, "setend~le"),
    (false, 0xf57ff044, "pssbb"),
    (false, 0xf57ff067, "isb~#7"),
    (false, 0xf7d2f2aa, "pld~[r2, sl, lsr #5]"),
    (false, 0xf8cd0503, "srsia~sp, #3"),
    (false, 0xe320f001, "yield"),
    (false, 0xe320f005, "sevl"),
    (false, 0xe3451110, "movt~r1, #20752~@ 0x5110"),
    (false, 0xe048ca91, "umaal~ip, r8, r1, sl"),
    (false, 0xe1e92f9b, "strexh~r2, fp, [r9]"),
    (false, 0xe1b48e9f, "ldaexd~r8, r9, [r4]"),
    (false, 0xe0f740d0, "ldrsbt~r4, [r7], #0"),
    (false, 0xe0b060d1, "ldrsbt~r6, [r0], r1"),
    (false, 0xe04d08da, "ldrd~r0, [sp], #-138~@ 0xffffff76"),
    (false, 0xe10870b5, "strh~r7, [r8, -r5]"),
    (false, 0xe086e0f0, "strd~lr, [r6], r0"),
    (false, 0xe12bf20c, "msr~R11_fiq, ip"),
    (false, 0xe12fff3d, "blx~sp"),
    (false, 0xe101f178, "hlt~0x1f18"),
    (false, 0xe1445046, "crc32w~r5, r4, r6"),
    (false, 0xe1250ae0, "smulwt~r5, r0, sl"),
    (false, 0xe1b0b007, "movs~fp, r7"),
    (false, 0xe3a0bbab, "mov~fp, #175104~@ 0x2ac00"),
    (false, 0xe11bd4c9, "tst~fp, r9, asr #9"),
    (false, 0xe334f0e3, "teqp~r4, #227~@ p-variant is OBSOLETE~@ 0xe3"),
    (false, 0xe351296d, "cmp~r1, #1785856~@ 0x1b4000"),
    (false, 0xe49df004, "pop~{pc}~~@ (ldr pc, [sp], #4)"),
    (false, 0xe686dc15, "pkhbt~sp, r6, r5, lsl #24"),
    (false, 0xe6e86f33, "usat16~r6, #8, r3"),
    (false, 0xe6ee2873, "uxtab~r2, lr, r3, ror #16"),
    (false, 0xe6ff1fb0, "revsh~r1, r0"),
    (false, 0xe734f21f, "udiv~r4, pc, r2"),
    (false, 0xe751d7d8, "smmls~r1, r8, r7, sp"),
    (false, 0xe7d4571f, "bfc~r5, #14, #7"),
    (false, 0xe8bdb531, "pop~{r0, r4, r5, r8, sl, ip, sp, pc}"),
    (false, 0xec419508, "mcrr~5, 0, r9, r1, cr8"),
    (false, 0xee982511, "mrc~5, 4, r2, cr8, cr1, {0}"),
    (false, 0xfeaea447, "cdp2~4, 10, cr10, cr14, cr7, {2}"),
    (false, 0xefe7a3a0, "svc~0x00e7a3a0"),
    (false, 0xf30a40ee, "vhadd.u8~q2, q13, q15"),
    (false, 0xf25ef2b6, "vqsub.s16~d31, d30, d22"),
    (false, 0xf221483a, "vtst.32~d4, d1, d26"),
    (false, 0xf27c4d1b, "vmls.f16~d20, d12, d11"),
    (false, 0xf3262e99, "vacgt.f32~d2, d22, d9"),
    (false, 0xf2e9b099, "vshr.s64~d27, d9, #23"),
    (false, 0xf3d8751b, "vsli.16~d23, d11, #8"),
    (false, 0xf3a8887e, "vqrshrun.s64~d8, q15, #24"),
    (false, 0xf3ba7c00, "vdup.16~d7, d0[2]"),
    (false, 0xf3f05509, "vcnt.8~d21, d9"),
    (false, 0xf3f28048, "vswp~q12, q4"),
    (false, 0xf3bad2e2, "vqmovn.u64~d13, q9"),
    (false, 0xf3b6e72f, "vcvt.f32.f16~q7, d31"),
    (false, 0xf28fe80d, "vmlal.s8~q7, d15, d13"),
    (false, 0xf2db034e, "vqdmlal.s16~q8, d11, d6[1]"),
    (false, 0xf2164cea, "sha1p.32~q2, q11, q13"),
    (false, 0xfc6c18a7, "vcmla.f16~d17, d28, d23, #0"),
    (false, 0xfce60c4e, "vusmmla.s8~q8, q3, q7"),
    (false, 0xfe0d583e, "vfmal.f16~d5, s26, s13[1]"),
    (false, 0xfe83ba46, "vminnm.f32~s22, s6, s12"),
    (false, 0xec4ccb3b, "vmov~d27, ip, ip"),
    (false, 0xeee72a10, "vmsr~mvfr0, r2"),
    (false, 0xee33bb90, "vmov.32~fp, d19[1]"),
    (false, 0xee015847, "cdp~8, 0, cr5, cr1, cr7, {2}"),
    (false, 0xeeadb984, "vfma.f16~s22, s27, s8"),
    (false, 0xeef2aa63, "vcvtb.f32.f16~s21, s7"),
    (false, 0xeef5a840, "cdp~8, 15, cr10, cr5, cr0, {2}"),
    (false, 0xeeb93be1, "vjcvt.s32.f64~s6, d17"),
    (true, 0x0016, "movs~r6, r2"),
    (true, 0x2229, "movs~r2, #41~@ 0x29"),
    (true, 0x4293, "cmp~r3, r2"),
    (true, 0x45f5, "cmp~sp, lr"),
    (true, 0x5c46, "ldrb~r6, [r0, r1]"),
    (true, 0x9c8d, "ldr~r4, [sp, #564]~@ 0x234"),
    (true, 0xb658, "setend~be"),
    (true, 0xbaa0, "hlt~0x0020"),
    (true, 0xbf20, "wfe"),
    (true, 0xbf00, "nop"),
    (true, 0xdefd, "udf~#253~@ 0xfd"),
    (true, 0xe97fe97f, "sg"),
    (true, 0xe838c000, "rfedb~r8!"),
    (true, 0xe92e114b, "stmdb~lr!, {r0, r1, r3, r6, r8, ip}"),
    (true, 0xe8cd4877, "strexd~r7, r4, r8, [sp]"),
    (true, 0xea177f30, "tst.w~r7, r0, ror #28"),
    (true, 0xea5f22c6, "movs.w~r2, r6, lsl #11"),
    (true, 0xeacf6de2, "pkhtb~sp, pc, r2, asr #27"),
    (true, 0xf0943f44, "teq~r4, #1145324612~@ 0x44444444"),
    (true, 0xf47f19e1, "mvns.w~r9, #1843200~@ 0x1c2000"),
    (true, 0xf20f4586, "addw~r5, pc, #1158~@ 0x486"),
    (true, 0xf2427f6d, "movw~pc, #10093~@ 0x276d"),
    (true, 0xf3026152, "ssat~r1, #19, r2, lsl #25"),
    (true, 0xf36f2497, "bfc~r4, #10, #14"),
    (true, 0xf3af8002, "wfe.w"),
    (true, 0xf3af8010, "esb"),
    (true, 0xf3af800f, "bti"),
    (true, 0xf3af807f, "nop.w~{127}~@ 0x7f"),
    (true, 0xf3bf8f2f, "clrex"),
    (true, 0xf3bf8f45, "dsb~nshld"),
    (true, 0xf3cc8f00, "bxj~ip"),
    (true, 0xf7f08000, "smc~#0"),
    (true, 0xf8098b7d, "strb.w~r8, [r9], #125"),
    (true, 0xfa80ff27, "shadd8~pc, r0, r7"),
    (true, 0xfb15f80c, "smulbb~r8, r5, ip"),
    (true, 0xfb3dfd1f, "smulwt~sp, sp, pc"),
    (true, 0xfb50f116, "smmulr~r1, r0, r6"),
    (true, 0xfb75aa08, "usada8~sl, r5, r8, sl"),
    (true, 0xfbc66002, "smlal~r6, r0, r6, r2"),
    (true, 0xfbe8e000, "umlal~lr, r0, r8, r0"),
];

#[test]
fn samples() {
    for &(is_thumb, word, text) in SAMPLES {
        let inst = read(is_thumb, word, None, Names::Gcc).unwrap();
        assert_eq!(show(&inst).trim_end(), text.replace('~', "\t"), "{word:#x}");
        assert_eq!(inst.size, if is_thumb && word >> 16 == 0 { 2 } else { 4 });
    }
}

#[test]
fn register_names() {
    let name = |names| show(&arm(0xe1a0_a00f, 0, names).unwrap());
    assert_eq!(name(Names::Gcc), "mov\tsl, pc");
    assert_eq!(name(Names::Std), "mov\tr10, pc");
    assert_eq!(name(Names::Raw), "mov\tr10, r15");
    assert_eq!(name(Names::Atpcs), "mov\tv7, PC");
    assert_eq!(name(Names::Apcs), "mov\tsl, pc");
}

#[test]
fn branches() {
    let target = |is_thumb, word| {
        let inst = read(is_thumb, word, None, Names::Gcc).unwrap();
        inst.branch.map(|b| b.target)
    };
    assert_eq!(target(false, 0xebff_fffe), Some(0x1000));
    // To Thumb code, halfway between two words.
    assert_eq!(target(false, 0xfb00_0000), Some(0x100a));
    assert_eq!(target(true, 0xf7ff_fffe), Some(0x1000));
    assert_eq!(target(true, 0xe7fe), Some(0x1000));
    assert_eq!(target(true, 0xd0ff), Some(0x1002));
    assert_eq!(target(true, 0xb108), Some(0x1006));
    assert_eq!(target(false, 0xe12f_ff1e), None);
}

/// An IT block gives its conditions to up to four instructions, long ones among them.
#[test]
fn blocks() {
    // ittet eq
    let it = 0xbf0b_u16 & 0xff00 | 0x05;
    assert_eq!(block(&[it]), Some(0));
    assert_eq!(block(&[it, 0x4770]), Some(0));
    assert_eq!(block(&[it, 0x4770, 0x4770]), Some(1));
    assert_eq!(block(&[it, 0xf04f, 0x0000]), Some(0));
    assert_eq!(block(&[it, 0x4770, 0x4770, 0x4770, 0x4770]), None);
    assert_eq!(block(&[0x4770, 0x4770]), None);
    // The second half of a long instruction only looks like one.
    assert_eq!(block(&[0xf8c0, it]), None);
    assert_eq!(block(&[0xf01b, 0xfa3b, 0xf7fe, it]), None);
    assert_eq!(block(&[0xf01b, 0xfa3b, it]), Some(0));
    let text = |block| show(&thumb(0x1840, 0, 0, block, Names::Gcc).unwrap());
    assert_eq!(text(None), "adds\tr0, r0, r1");
    assert_eq!(text(Some(1)), "addne\tr0, r0, r1");
}

/// Whatever the word is, it can be read, and what is read has a name.
#[test]
fn random_words() {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let all = [
        Names::Gcc,
        Names::Raw,
        Names::Std,
        Names::Apcs,
        Names::Atpcs,
        Names::SpecialAtpcs,
    ];
    let mut count = 0;
    for turn in 0..150_000_usize {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let word = (state >> 32) as u32;
        let names = all[turn % all.len()];
        let near_the_end = if turn % 2 == 0 { 0 } else { u64::MAX - 3 };
        let it = (turn % 3 == 0).then_some(turn as u8 & 15);
        let (first, second) = ((word >> 16) as u16, word as u16);
        for inst in [
            arm(word, near_the_end, names),
            thumb(first | 0xe800, second, near_the_end, it, names),
            thumb(first, second, near_the_end, it, names),
        ]
        .iter()
        .flatten()
        {
            assert!(!show(inst).is_empty(), "{word:#x}");
            count += 1;
        }
    }
    assert!(count > 200_000, "{count}");
}
