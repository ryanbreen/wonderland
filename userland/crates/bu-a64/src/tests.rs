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
    assert!(decode(0x0420e3e7, 0, DEFAULT).is_none());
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
