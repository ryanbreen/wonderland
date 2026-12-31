//! What a script finds in a variable that calls and commands have of their own.
use super::*;
use crate::{input::Input, read_commands, Program};

static BASH: Program = Program {
    name: "bash",
    version: "",
    help: "",
    bash: true,
    dash: false,
    loadables: &[],
};

/// Adds the value of `x` and its attributes to `r`.
const START: &str = r#"x=old; r=; s() { r+="${x-none}${x@a} "; }"#;

/// Scripts, with ` ;; ` between two lines, and what the original leaves in
/// `r` after each.
const CASES: &[(&str, &str)] = &[
    // A name in a call, in a command, and in a function that has its own.
    ("f() { s; }; x=1 f; s", "1x old"),
    ("f() { s; x=2; s; }; x=1 f; s", "1x 2x old"),
    ("f() { s; }; x+=1 f; s", "old1x old"),
    ("f() { s; }; x=1 x=2 f; s", "2x old"),
    (r#"f() { s; }; x=(a "b c") f; s"#, "(a b c)x old"),
    ("declare -i x; f() { s; x=2+3; s; }; x=1+1 f; s", "1+1x 2+3x oldi"),
    ("x=(a b); f() { s; }; x=1 f; s", "1x aa"),
    ("x=1 eval 's; x=2; s'; s", "1x 2x old"),
    ("f() { local x=l; x=1 eval 's; x=2; s'; s; }; f; s", "1x 2x l old"),
    ("f() { x=1 g; s; }; g() { s; local x=2; s; }; x=c f; s", "1x 2x cx old"),
    // local
    ("f() { local x; s; }; f; s", "none old"),
    ("f() { local x; s; }; x=1 f; s", "1x old"),
    ("f() { local x=2; s; }; x=1 f; s", "2x old"),
    ("f() { local x=2; local x; s; }; f; s", "2 old"),
    ("f() { x=5; g; }; g() { local x; s; }; x=1 f; s", "5x old"),
    ("f() { local x; g; }; g() { local x; s; h; }; h() { local x; s; }; x=1 f; s", "1x nonex old"),
    ("f() { x=1 local x; s; }; f; s", "1x old"),
    ("f() { local x=l; x=1 local x; s; }; f; s", "1x old"),
    ("f() { x=1 eval 'local x; s; x=2'; s; }; f; s", "1x old old"),
    ("f() { local -a x=([0]=a b); s; x+=(c); s; }; x=1 f; s", "aax aax old"),
    (r#"declare -A x=([k]=v); f() { local -a x=([0]=zero one); r+="${x[*]} "; }; f; r+="${!x[*]} ""#, "zero one k"),
    ("f() { local -r x=1; g; s; }; g() { local x=2; s; }; f; s", "2 1r old"),
    ("f() { local x=1; readonly x; local x; s; }; f; s", "1r old"),
    ("shopt -s localvar_inherit; f() { local -i x; s; x=1+1; s; }; x=1 f; s", "1ix 2ix old"),
    ("f() { x=2; }; g() { local x=l; f; s; }; g; s", "2 old"),
    // unset
    ("f() { unset x; s; unset x; s; }; x=1 f; s", "old none none"),
    ("f() { local x=2; unset x; s; x=3; s; }; f; s", "none 3 old"),
    ("f() { local x=2; unset x; s; unset x; s; x=3; s; }; x=1 f; s", "nonex none 3 old"),
    ("f() { local x=2; g; s; }; g() { unset x; s; x=3; }; f; s", "old 3 3"),
    ("f() { local x=2; g; s; }; g() { local x=3; h; s; }; h() { unset x; s; unset x; s; unset x; s; }; f; s", "2 old none none none none"),
    ("f() { x=2 g; s; }; g() { unset x; s; unset x; s; unset x; s; }; x=1 f; s", "1x old none none none"),
    ("x=1 eval 'unset x; s; x=2; s'; s", "old 2 2"),
    ("shopt -s localvar_unset; f() { local x=2; g; s; }; g() { unset x; s; x=3; }; f; s", "none 3 old"),
    ("shopt -s localvar_unset; f() { g; s; }; g() { unset x; s; x=3; }; x=1 f; s", "old 3 3"),
    ("x=1 unset x; s", "old"),
    ("f() { x=1 unset x; s; }; f; s", "old old"),
    // export and readonly after an assignment before a call
    ("f() { export x; }; x=1 f; s", "1x"),
    ("f() { export x=2; }; x=1 f; s", "2x"),
    ("f() { export x; x=2; }; x=1 f; s", "2x"),
    ("f() { export x; unset x; s; }; x=1 f; s", "old old"),
    ("f() { export x; export -n x; }; x=1 f; s", "1"),
    ("f() { readonly x; }; x=1 f; s", "1rx"),
    ("f() { local x=2; export x; }; x=1 f; s", "2x"),
    ("f() { declare -x x; }; x=1 f; s", "1x"),
    ("f() { declare -gx x; s; }; x=1 f; s", "1x oldx"),
    ("f() { g; s; }; g() { export x; }; x=1 f; s", "1x 1x"),
    ("f() { g; s; }; g() { local x=2; export x; }; x=1 f; s", "1x old"),
    ("f() { local x=c; x=1 g; s; x=2; }; g() { export x; }; f; s", "1x 2x"),
    ("f() { local x=c; x=1 g; s; unset x; s; }; g() { export x; }; f; s", "1x nonex old"),
    ("f() { x=1 g; s; unset x; s; }; g() { export x; }; f; s", "1x old old"),
    ("f() { x=1 g; h; s; }; g() { export x; }; h() { local x; s; x=3; }; f; s", "1x 1x 1x"),
    ("f() { local x=2; export x; }; f; s", "old"),
    ("f() { local x=2; export x; x=1 g; s; }; g() { s; }; f; s", "1x 2x old"),
    (r#"f() { x=(a b); export x; }; x=1 f; r+="${#x[@]} ""#, "2"),
    ("declare -i x; f() { export x; x=2+3; s; }; x=1+1 f; s", "2+3x 5ix"),
    ("declare -u x; f() { export x; }; x=ab f; s", "ABxu"),
    ("f() { declare -i x; export x; }; x=7 f; x=1+1; s", "2ix"),
    ("f() { x=2 eval 'export x'; s; }; x=1 f; s", "2x 2x"),
    ("f() { x=2 eval 'export x'; s; }; f; s", "2x 2x"),
    ("f() { x=2 eval g; s; }; g() { export x; }; f; s", "2x 2x"),
    ("f() { x=2 eval 'x=3 g; s'; s; }; g() { export x; }; f; s", "3x 3x 3x"),
    (r#"f() { return 3; }; g() { export x; f; }; x=1 g; r+="$? "; s"#, "3 1x"),
    // export and readonly of the assignment right before them
    ("x=1 export x; s", "1x"),
    ("x=1 export x=2; s", "2x"),
    ("x=1 x=2 readonly x; s", "2rx"),
    ("x=1 command export x; s", "1x"),
    ("x=1 declare x; s", "old"),
    ("x=1 declare -x x; s", "1x"),
    ("x=1 declare -g x=2; s", "2"),
    ("x=1 export -n x; s", "old"),
    ("declare -i x; x=1+1 export x; s", "2ix"),
    (r#"x=(a b); x=1 export x; r+="${x[*]} ""#, "1 b"),
    ("f() { x=1 export x; s; }; f; s", "1x 1x"),
    ("f() { local x=l; x=1 export x; s; }; f; s", "1x old"),
    ("f() { x=1 declare -x x; s; }; f; s", "1x old"),
    ("f() { x=1 export x; s; }; x=2 f; s", "1x old"),
    // In a command that runs others, outside functions
    ("x=1 eval 'export x'; s", "old"),
    ("x=1 eval 'declare -x x'; s", "1x"),
    ("x=1 eval 'x=2 export x; s'; s", "2x old"),
    ("for i in 1 2; do x=1 eval 'export x; continue'; done; s", "old"),
    // declare -g
    ("f() { declare -g x=2; s; }; x=1 f; s", "1x 2"),
    ("f() { local x=1; g; s; }; g() { declare -g x=2; s; }; f; s", "1 1 2"),
    ("x=1 eval 'declare -g x=2; s'; s", "1x 2"),
    // Name references
    (r#"declare -n y=x; f() { s; }; y=1 f; s; r+="${!y} ""#, "1x old x"),
    (r#"declare -n y=x; f() { export y; }; y=1 f; s; r+="${!y} ""#, "1x x"),
    (r#"declare -n y=x; f() { local y=1; s; }; y=2 f; s; r+="${!y} ""#, "2x old x"),
    (r#"declare -n y=x; f() { unset y; s; }; y=1 f; s; r+="${!y} ""#, "old old x"),
    ("f() { local -n y=x; y=2; local x=3; y=4; s; }; x=1 f; s", "4x old"),
    // POSIX mode
    ("set -o posix; x=1 :; s", "1x"),
    ("set -o posix; x=1 eval 's; x=2'; s", "1x 2x"),
    ("set -o posix; f() { s; }; x=1 f; s", "1x old"),
    ("set -o posix; f() { x=1 :; s; }; f; s", "1x 1x"),
    ("set -o posix; f() { local x=l; x=1 :; s; }; f; s", "1x old"),
    ("set -o posix; f() { x=1 :; s; }; x=2 f; s", "1x 1x"),
    ("set -o posix; x=1 eval 'unset x; s'; s", "old old"),
    (r#"set -o posix; f() { x=1 return 2; }; f; r+="$? "; s"#, "2 1x"),
    ("set -o posix; x=1 command :; s", "old"),
    (r#"f() { r+="$POSIXLY_CORRECT "; }; POSIXLY_CORRECT=1 f; [[ -o posix ]]; r+="$? ""#, "1 1"),
    (r#"f() { local POSIXLY_CORRECT=1; }; f; [[ -o posix ]]; r+="$? ""#, "1"),
    (r#"POSIXLY_CORRECT=1 eval 's'; [[ -o posix ]]; r+="$? ""#, "old 0"),
    // The shell's own
    (r#"f() { r+="$SECONDS "; }; SECONDS=100 f; ((SECONDS < 9)); r+="$? ""#, "100 0"),
    (r#"f() { set -- "$IFS" $*; r+="$# "; }; IFS=: f a:b"#, "3"),
    (r#"f() { unset IFS; set -- a:b; set -- $1; r+="$# "; }; IFS=:; IFS=, f; set -- a:b; set -- $1; r+="$# ""#, "2 2"),
    (r#"OPTIND=5; f() { r+="$OPTIND "; }; OPTIND=1 f; r+="$OPTIND ""#, "1 5"),
    // With an error in the middle, which ends the line
    ("f() { local x=2; readonly y=1; y=2; s; }; x=1 f ;; s", "old"),
    ("readonly y=1; f() { s; }; x=1 y=2 f ;; s", "1x old"),
    ("readonly y=1; x=1 y=2 eval s ;; s", "1x old"),
    ("f() { export x; ((1/0)); s; }; x=1 f ;; s", "1x 1x"),
    ("f() { export x; : $((1/0)); s; }; x=1 f ;; s", "1x"),
    ("f() { export x; x=2 eval ': $((1/0))'; s; }; x=1 f ;; s", "1x 1x"),
    ("readonly x; f() { local x=1; s; }; f; s ;; s", "oldr oldr oldr"),
    ("readonly x; f() { s; }; x=1 f ;; s", "oldr oldr"),
    ("readonly x; x=1 export x ;; s", "oldrx"),
    ("f() { readonly x; g; s; }; g() { x=2; s; }; x=1 f ;; s", "1rx"),
    ("f() { local -r x=1; g; s; }; g() { x=2 eval s; s; }; f ;; s", "1r 1r 1r old"),
    ("x=1 eval 'export -n x; x=2 s; s'; s", "2x 1 old"),
    ("f() { export x; return 3; }; for i in 1 2; do x=$i f; done; s", "2x"),
];

#[test]
fn a_name_stands_for_the_variable_on_top() {
    for (script, expected) in CASES {
        let mut shell = Shell::new(&BASH, b"bash".to_vec(), Vec::new());
        shell.start_environment();
        let text = format!("{START}\n{}", script.replace(" ;; ", "\n"));
        read_commands(&mut shell, Input::text(text.into(), 1), "-c");
        let found = shell.value(b"r").unwrap_or_default();
        assert_eq!(
            String::from_utf8_lossy(&found).trim_end(),
            *expected,
            "{script}"
        );
        assert!(shell.layers.is_empty(), "{script}");
    }
}
