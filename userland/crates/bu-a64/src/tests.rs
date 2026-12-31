//! Encodings and operand spellings observed in the objdump 2.44 comparison.
use super::*;

const DEFAULT: Options = Options {
    aliases: true,
    notes: false,
};

#[test]
fn move_padding_belongs_to_the_immediate() {
    let inst = decode(0xd2800b80, 0, DEFAULT).unwrap();
    assert!(inst.tokens.ends_with(&[
        Token::Text(Style::Immediate, "#0x5c                  ".into()),
        Token::Text(Style::Comment, "\t// #92".into()),
    ]));
}

#[test]
fn branch_wraps_but_literal_load_is_not_a_jump() {
    let jump = decode(0x54ffffe0, 0, DEFAULT).unwrap();
    let target = u64::MAX - 3;
    assert_eq!(
        jump.branch,
        Some(Branch {
            target,
            kind: BranchKind::Conditional
        })
    );
    assert!(jump.tokens.ends_with(&[
        Token::Target(target),
        Token::Text(Style::Comment, "  // b.none".into())
    ]));
    let literal = decode(0x58ffffe1, 0, DEFAULT).unwrap();
    assert!(literal.tokens.contains(&Token::Target(target)));
    assert_eq!(literal.branch, None);
}

#[test]
fn invalid_masks_and_unhandled_classes_are_distinct() {
    assert!(undefined(0x9200fc00));
    assert!(undefined(0x0000ffff));
    assert!(!undefined(0x0420e3e7));
}

#[test]
fn sve_multiplications_take_their_element_from_the_encoding() {
    for (word, text) in [
        (0x64652074, "fmul\tz20.h, z3.h, z5.h[4]"),
        (0x64f22020, "fmul\tz0.d, z1.d, z2.d[1]"),
        (0x646a2a25, "bfmul\tz5.h, z17.h, z2.h[5]"),
        (0x65333735, "bfmls\tz21.h, p5/m, z25.h, z19.h"),
        (0x65e64ccb, "fnmla\tz11.d, p3/m, z6.d, z6.d"),
    ] {
        let tokens = decode(word, 0, DEFAULT).unwrap().tokens;
        let words = tokens.iter().map(|t| match t {
            Token::Text(_, text) => &**text,
            Token::Target(_) | Token::Note(_) => "",
        });
        assert_eq!(words.collect::<String>(), text);
    }
    // A BFloat16 has no negated form, and only half-words have a bfmul.
    assert!(undefined(0x65264ccb));
    assert!(undefined(0x64a82a0e));
}

#[test]
fn mops_notes_distinguish_a_sequence_from_an_isolated_epilogue() {
    let opts = Options {
        notes: true,
        ..DEFAULT
    };
    let has_note = |w, pc| {
        decode(w, pc, opts)
            .unwrap()
            .tokens
            .iter()
            .any(|t| matches!(t, Token::Text(Style::Comment, _)))
    };
    assert!(!has_note(0x19020420, 0));
    assert!(!has_note(0x19420420, 4));
    assert!(!has_note(0x19820420, 8));
    assert!(has_note(0x19820420, 12));
}

/// The text of an instruction without its colors.
fn text(word: u32) -> String {
    let tokens = decode(word, 0, DEFAULT).unwrap().tokens;
    let words = tokens.iter().map(|t| match t {
        Token::Text(_, text) => &**text,
        Token::Target(_) | Token::Note(_) => "",
    });
    words.collect()
}

#[test]
fn sve_and_sme_operands() {
    for (word, expected) in [
        (0x2558e0ee, "ptrue\tp14.h, vl7"),
        (0x04a5c1ca, "sqincw\tz10.s, #14, mul #6"),
        (0xa526efbf, "ld2w\t{z31.s-z0.s}, p3/z, [x29, #12, mul vl]"),
        (0x851fa3f4, "ldnt1w\t{z20.s}, p0/z, [z31.s]"),
        (0xa5df7287, "ldff1sb\t{z7.h}, p4/z, [x20, xzr]"),
        (0x052c3baa, "pmov\tp10.h, z29"),
        (0x253c60a1, "psel\tp1, p8, p5.b[w12, 3]"),
        (0xc0062620, "movaz\t{z0.b-z3.b}, za0h.b [w13, 4:7]"),
        (
            0xc138b914,
            "bfmax\t{z20.h-z23.h}, {z20.h-z23.h}, {z24.h-z27.h}",
        ),
        (0xe120018d, "str\tza[w12, 13], [x12, #13, mul vl]"),
    ] {
        assert_eq!(text(word), expected, "{word:#x}");
    }
}

/// Every word has a text: a decoded one, or that it is undefined.
#[test]
fn any_word_can_be_shown() {
    let mut word = 0x9e37_79b9u32;
    for _ in 0..500_000 {
        word ^= word << 13;
        word ^= word >> 17;
        word ^= word << 5;
        for aliases in [true, false] {
            let options = Options { aliases, ..DEFAULT };
            if let Some(inst) = decode(word, 0x1000, options) {
                assert!(!inst.tokens.is_empty())
            }
        }
    }
}
