use super::*;
fn made(source: &[u8]) -> Vec<u8> {
    compile(&parse(source).unwrap()).unwrap()
}
#[test]
fn binary_roundtrip() {
    let src = b"\\ku forw-line\n\\377 quit\nx forw-search a\\\\b\\n\n#stop\n#line-edit\n^A home\n#env\nLESS = -i \nA=\\\\x^^\\#\n";
    let entries = parse(src).unwrap();
    let file = compile(&entries).unwrap();
    assert_eq!(decode(&file).unwrap(), entries);
    for cut in 0..file.len() {
        assert!(decode(&file[..cut]).is_err());
    }
}

#[test]
fn env_escapes() {
    let file = made(b"#env\nA = \\e[1;31m\nB = ^[[0m\n");
    assert!(file.windows(7).any(|w| w == b"\x1b[1;31m"));
    assert!(file.windows(4).any(|w| w == b"\x1b[0m"));
}

#[test]
fn version_conditions() {
    assert_eq!(
        made(b"#version > 500 x quit\n#version > 668 y quit\n#env\nLESS = -i -S \n#version >= 595 LESS += --color=Hkc\n"),
        made(b"x quit\n#env\nLESS = -i -S --color=Hkc\n")
    );
}
