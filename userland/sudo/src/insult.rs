//! What `insults` in sudoers(5) says to a wrong password.

const INSULTS: [&str; 16] = [
    "That was not even warm.",
    "Your keyboard called. It wants an apology.",
    "Close. No, wait, not close at all.",
    "I have seen goldfish with better memories.",
    "Was that a password or did you sneeze?",
    "Try the one that works next time.",
    "Somewhere a security trainer is weeping.",
    "Bold. Wrong, but bold.",
    "Have you considered a career without computers?",
    "My grandmother types better, and she is a teapot.",
    "That one goes on the refrigerator, right next to your other mistakes.",
    "Perhaps it is written on the note under your desk?",
    "I would tell you what is wrong with it, but we do not have all day.",
    "Fingers go on the home row. The other home row.",
    "If at first you don't succeed, ask an adult.",
    "And you want me to make you root?",
];

pub fn random() -> &'static str {
    let mut byte = [0];
    let _ = bu_sys::random_bytes(&mut byte);
    INSULTS[usize::from(byte[0]) % INSULTS.len()]
}
