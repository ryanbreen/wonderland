//! Texts within code under new indents, and how long a line of any shape takes.
use crate::tests::{edit, press, reindented};

/// Code in each language with an indent, where ~ is in each line that starts within a text, and ^
/// in one of the code after it that goes one step deeper.
const TEXTS: &[(&str, &str)] = &[
    (
        "vim",
        r#"if a
python3 << EOF
def f(x):~
    if x:~
        return (1~
  EOF ~
EOF
echo 1 ^
endif
function F()
lua << trim END
  if x then~
 END ~
    END
echo 2 ^
sil! py3 <<
   x = [~
.
echo 3 ^
mzscheme<<E
 (a~
E
let x =<< trim eval E
   (~
E
tcl << E
  {~
E
ruby << E
  (~
E
perl << E
  (~
E
if b | append
   if~
  .~
.
endif
echo 4 ^
let y = [
a
]
echo 5 ^
endfunction
"#,
    ),
    (
        "cmake",
        r#"if(A)
#[=======[.rst:
   if(FOO)~
  ]==] ]] ~
 * a~
#]=======]
set(a b) # ^
file(WRITE x [==[
   if(B)~
 ]=] ~
 ~]==])
set(c "a
    (~
  ~")
set(d [[x]]) # ^
message([[
   a~
]] ${x}[[ y)
set(e) # ^
endif()
"#,
    ),
    (
        "sql",
        r#"BEGIN
INSERT INTO t (b) VALUES ('Dear user,
    your order ;~
      shipped (~
  it''s ~');
SELECT 1; -- ^
UPDATE t SET a = 'C:\', b = 'c';
UPDATE t SET a = 'it\'s', b = 'c';
SELECT 2; -- ^
SELECT "a
   begin~
 b ~", `c
   begin~
  ~`;
SELECT 3; -- ^
/* a /* b */
    begin~
   */
SELECT E'\'
   (~
  ~', $1;
SELECT 4; -- ^
DO $x$
   begin $$~
  ~$x$;
SELECT 5; -- ^
DO $$
   begin~
  ~$$;
SELECT 6; -- ^
END;
DELIMITER $$
BEGIN
SELECT 7; -- ^
END$$
"#,
    ),
    (
        "nginx",
        r#"server {
return 200 'a
   {~
      b\'~
  ~';
listen 80; # ^
set $x "c
      }~
 ~"; # don't
listen 81; # ^
}
"#,
    ),
    (
        "awk",
        r#"{
a = "b\
    {~\
   ~"
b = 1 # ^
}
"#,
    ),
    (
        "lua",
        r#"if a then
b = [==[
   if~
 ]] ~
  ~]==]
c = 1 -- ^
--[=[
    if~
 * a ~
 ]=]
d = "e\
    if~\z
  ~"
f = 1 -- ^
end
"#,
    ),
    (
        "terraform",
        r#"a {
b = <<-END-X
   c {~
  END~
   END-X
d = 1 # ^
/*
    {~
*/
e = <<E
  {~
E
f = 1 # ^
}
"#,
    ),
    (
        "python",
        r#"def f():
    a = '''
  if b:~
       c~
 ~'''
    d = "\
  if e:~\
   ~"
    g = 1  # ^
"#,
    ),
    (
        "sh",
        r#"if a; then
b='
   if~
 ~'
c="
   $(~
  \"~
 ~"
cat <<-E
   if~
E
d # ^
x=$'
  \'~
 ~'
e # ^
fi
"#,
    ),
    (
        "perl",
        r#"if ($a) {
$b = 'c
   {~
 \' ~
  ~';
$d = "e
   {~
 ~"; # don't
$f = 1; # ^
$g = q{a { b
   }~
  (~
 ~};
$h = <<E . $";
   {~
E
s{a
   {b}~
 ~}{
   c~
 ~}x;
@i = split /'/, $j;
$k = {y => 1, s => $l{y}}; # ^
=head1 A

    {~
  don't~

=cut
$m = 1; # ^
}
__END__
   {~
"#,
    ),
    (
        "php",
        r#"<?php
if ($a) {
$b = f('c
   {~
 \' ~
  ~');
$d = "e
   {~
 ~"; # don't
$f = 1; # ^
$g = <<<E
   {~
  E;
$h = 1; # ^
?>
   <p>Don't {~
  <b>~
<?php
$i = 1; # ^
}
"#,
    ),
    (
        "javascript",
        r#"if (a) {
b = `c
   {~
  ${d.map(e => `~
      <li>${e}</li>~
   `).join('{')}~
 ~`;
f = 1; // ^
g = 'h\
    {~\
  ~';
i = 1; // ^
/*
    - {~
     * a~
* b
*/
j = 1; // ^
}
"#,
    ),
    (
        "go",
        r#"func f() {
a := `b
   {~
 \ ~`
c() // ^
d := '`'
e() // ^
}
"#,
    ),
    (
        "rust",
        r###"fn f() {
let a = "b
   {~
 \" ~
  ~";
let c = br##"d
   "# {~
 ~"##;
let e = '"'; // ^
let g = '\"'; // ^
/* /* */
   {~
*/
let h = r"\"; // ^
}
"###,
    ),
    (
        "kotlin",
        r#"fun f() {
val a = """b
   {~
 \ ~""""
val c = '"' // ^
/* /* */
   {~
*/
val d = 1 // ^
}
"#,
    ),
    (
        "scala",
        r#"object A {
val a = """b
   {~
 \ ~"""
val c = '"' // ^
}
"#,
    ),
    (
        "swift",
        r##"func f() {
let a = """
   {~
 \""" ~
  ~"""
let b = 1 // ^
let c = #"""
   """ {~
  ~"""#
let d = 1 // ^
}
"##,
    ),
    (
        "dart",
        r#"f() {
var a = '''
   {~
  ~''';
var b = '/*'; // ^
var c = """
   {~
  ~""";
var d = 1; // ^
}
"#,
    ),
    (
        "groovy",
        r#"def f() {
a = '''
   {~
  ~'''
b = '**/*.java' // ^
c = """
   {~
  ~"""
d = $/
   {~
 ~/$
e = 1 // ^
}
"#,
    ),
    (
        "zig",
        r#"fn f() void {
const a =
\\ {
\\ (
;
const b = 1; // ^
}
"#,
    ),
    (
        "css",
        r#"a {
b: "c\
    {~\
  ~";
/*
    {~
*/
d: e; /* ^ */
}
"#,
    ),
    (
        "xml",
        r#"<a>
<b c="d
    <e>~
  ~"/>
<f><![CDATA[
    <g>~
  ]] > ~
 ~]]></f>
<h/> ^
<!--
    <i>~
-->
<j/> ^
</a>
"#,
    ),
    (
        "html",
        r#"<div>
<p title='d
    <b>~
  ~'>x</p>
<pre>
    <i>~
   a</pre> ~
<br> ^
<script>
if (a) {
b = `
    {~
  ~`
}
</script>
<textarea>
    a~
</textarea>
<br> ^
</div>
"#,
    ),
    (
        "toml",
        r#"a = """
   b = [~
 \""" ~
  ~"""
c = '''
   {~
 \ ~''''
"#,
    ),
    (
        "cpp",
        r#"void f() {
auto a = R"x(
   {~
 )" ~
  ~)x";
auto b = 1; // ^
auto c = '"'; // R"(
auto d = 1; // ^
}
"#,
    ),
    (
        "java",
        r#"class A {
String a = """
   {~
 \""" ~
  ~""";
int b = 1; // ^
}
"#,
    ),
    (
        "cs",
        r#"class A {
string a = @"b
   {~
 \~";
int b = 1; // ^
string c = $"""
   {~
  ~""";
int d = 1; // ^
}
"#,
    ),
    (
        "lisp",
        r#"(defun f (a)
"Say b.
    (c~
  \" ~
 ~"
(g a))
"#,
    ),
];

#[test]
fn a_new_indent_never_moves_what_a_text_has() {
    let columns = bu_lines::Columns {
        tabstop: bu_lines::Stops::EIGHT,
        list: false,
    };
    let mut wrong = String::new();
    for (kind, text) in TEXTS {
        let new = match crate::styles::Reader::new(kind.as_bytes(), columns, 4) {
            Some(_) => reindented(kind, text),
            None => {
                let lisp = if *kind == "lisp" { " lisp" } else { "" };
                let keys = format!(":set sw=4 et ft={kind}{lisp}\rgg=G");
                let vi = edit(text.as_bytes(), keys.as_bytes());
                String::from_utf8(vi.editor.buffer.bytes()).unwrap()
            }
        };
        let stays = |text: &str| -> Vec<String> {
            let lines = text.lines().filter(|line| line.contains('~'));
            lines.map(str::to_owned).collect()
        };
        let deep = |line: &str| line.len() - line.trim_start().len();
        let mut after = new.lines().filter(|line| line.contains('^'));
        if stays(&new) != stays(text) || after.any(|line| deep(line) != 4) {
            wrong += &format!("{kind}:\n{new}\n");
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

#[test]
fn a_line_of_any_shape_is_read_once() {
    let many = |text: &str| text.repeat(200_000);
    let lines = [
        ("vim", "silent ".repeat(30_000) + &many("(")),
        ("vim", many("if|") + &many(")")),
        ("vim", many("fu|")),
        ("javascript", many("=/[")),
        ("javascript", many("{") + &many(")")),
        ("sh", many(";case") + &many(" ")),
        ("sql", many(r"'\',")),
        ("html", many("<pre>") + "</pre>"),
        ("xml", many("<a>") + &many("</b>")),
        ("perl", many("s/ q{")),
    ];
    for (kind, line) in lines {
        let start = std::time::Instant::now();
        let text = format!("  {line}\n{}", "x\n".repeat(2000));
        let new = reindented(kind, &text);
        assert!(new.starts_with(&format!("  {line}\n")), "{kind}");
        let took = start.elapsed();
        assert!(took.as_secs() < 20, "{kind} {} {took:?}", &line[..6]);
    }
}

#[test]
fn a_line_of_c_of_any_shape_is_read_once() {
    let many = |text: &str| text.repeat(100_000);
    let long = "a".repeat(100_000);
    let lines = [
        many("(") + &many("]"),
        many("[") + &many(")") + &many("a,"),
        many("a:"),
        many("case 1 "),
        many("if (a) ") + &many("else "),
        many("case ") + ":",
        long + &many(";"),
    ];
    for line in lines {
        let start = std::time::Instant::now();
        let text = format!("x;\n{line}\n");
        let vi = edit(text.as_bytes(), b":set cin\rGoy\x1b");
        assert!(vi.editor.buffer.bytes().starts_with(text.as_bytes()));
        let took = start.elapsed();
        assert!(took.as_secs() < 20, "{} {took:?}", &line[..6]);
    }
}

#[test]
fn a_long_list_of_stops_costs_a_line_of_tabs_no_more_than_a_short_one() {
    let line = [&b"\t".repeat(50_000)[..], b"x\n"].concat();
    let start = std::time::Instant::now();
    for more in [0, 50_000] {
        let keys =
            format!(":set ve=block nowrap\r:let &vts=repeat('1,',{more}).1\r$0lll\x16ll\x1b$");
        let vi = edit(&line, keys.as_bytes());
        assert_eq!(vi.pos.col, 50_000);
    }
    // A block goes over the cells of a tab one by one, however many there are.
    let mut vi = edit(&line, b":set ve=block nowrap vts=9999\r0\x16");
    press(&mut vi, b"19998l");
    assert_eq!((vi.pos.col, vi.past_place()), (2, 9998));
    assert!(start.elapsed().as_secs() < 20);
}
