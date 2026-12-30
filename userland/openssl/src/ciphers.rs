//! The names of ciphers, for files (enc) and for private keys.
use bu_cipher::{
    locked,
    modes::{Block, Mode, Suite},
};

const MODES: [(&str, Mode); 7] = [
    ("cbc", Mode::Cbc),
    ("cfb", Mode::Cfb(128)),
    ("cfb1", Mode::Cfb(1)),
    ("cfb8", Mode::Cfb(8)),
    ("ctr", Mode::Ctr),
    ("ecb", Mode::Ecb),
    ("ofb", Mode::Ofb),
];
const BLOCKS: [(&str, Block); 8] = [
    ("aes-128", Block::Aes(16)),
    ("aes-192", Block::Aes(24)),
    ("aes-256", Block::Aes(32)),
    ("camellia-128", Block::Camellia(16)),
    ("camellia-192", Block::Camellia(24)),
    ("camellia-256", Block::Camellia(32)),
    ("des-ede", Block::Des3(16)),
    ("des-ede3", Block::Des3(24)),
];
/// A cipher by its name in any case, with the name in capitals that a message has.
pub fn named(name: &str) -> Option<(Suite, String)> {
    let name = name.to_ascii_lowercase();
    if name == "chacha20" {
        return Some((Suite::ChaCha20, "ChaCha20".into()));
    }
    let whole = match &name[..] {
        "aes128" => "aes-128-cbc",
        "aes192" => "aes-192-cbc",
        "aes256" => "aes-256-cbc",
        "camellia128" => "camellia-128-cbc",
        "camellia192" => "camellia-192-cbc",
        "camellia256" => "camellia-256-cbc",
        "des3" => "des-ede3-cbc",
        "des-ede" => "des-ede-ecb",
        "des-ede3" => "des-ede3-ecb",
        own => own,
    };
    let (block, mode) = whole.rsplit_once('-')?;
    let block = BLOCKS.iter().find(|own| own.0 == block)?;
    let mode = MODES.iter().find(|own| own.0 == mode)?;
    // Counters and odd feedbacks are not for these here.
    let small = matches!(block.1, Block::Des3(_));
    if small && matches!(mode.1, Mode::Ctr | Mode::Cfb(1 | 8)) {
        return None;
    }
    let shown = match whole.strip_suffix("-ecb") {
        Some(own) if small => own,
        _ => whole,
    };
    Some((Suite::Blocks(block.1, mode.1), shown.to_uppercase()))
}
/// The first words of those that the original knows and that are missing here.
const MISSING: [&str; 14] = [
    "aes", "aria", "bf", "blowfish", "camellia", "cast", "chacha20", "des", "id", "rc2", "rc4",
    "seed", "sm4", "desx",
];
fn is_missing(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let first = name.split('-').next().unwrap_or_default();
    let first = first.trim_end_matches(|c: char| c.is_ascii_digit());
    name != "aes" && name != "id" && MISSING.contains(&first) || MISSING[2..].contains(&&name[..])
}
/// Whether an option names a cipher.
pub fn is(name: &str) -> bool {
    named(name).is_some() || is_missing(name)
}
/// The cipher that the last such option names, or an error for one that is missing here.
pub fn chosen(names: &[String]) -> super::Result<Option<(Suite, String)>> {
    let Some(name) = names.last() else {
        return Ok(None);
    };
    match named(name) {
        Some(own) => Ok(Some(own)),
        None => super::fail(format!("The cipher {name} is not built")),
    }
}
/// The same for a private key, whose format needs AES or Triple DES in CBC mode.
pub fn for_key(names: &[String]) -> super::Result<Option<locked::Cipher>> {
    let Some((suite, name)) = chosen(names)? else {
        return Ok(None);
    };
    match suite {
        Suite::Blocks(Block::Aes(size), Mode::Cbc) => Ok(Some(locked::Cipher::Aes(size))),
        Suite::Blocks(Block::Des3(24), Mode::Cbc) => Ok(Some(locked::Cipher::Des3)),
        _ => super::fail(format!("A private key cannot have the cipher {name} here")),
    }
}
/// All names, in the order of a list.
pub fn all() -> Vec<String> {
    let mut own: Vec<String> = Vec::new();
    for (block, _) in BLOCKS {
        own.extend(MODES.iter().map(|(mode, _)| format!("{block}-{mode}")));
    }
    let short = [
        "aes128",
        "aes192",
        "aes256",
        "camellia128",
        "camellia192",
        "camellia256",
        "chacha20",
        "des-ede",
        "des-ede3",
        "des3",
    ];
    own.extend(short.map(String::from));
    own.retain(|own| named(own).is_some() && !(own.starts_with("des") && own.ends_with("-ecb")));
    own.sort();
    own
}
