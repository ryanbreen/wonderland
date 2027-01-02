//! What random damage makes of a script, what values hold, and how far a script can go. What the
//! language does is compared with recorded answers in the suite of vi.
use crate::{
    cycles,
    tests::{printed, run, runs, with_file},
    Editor,
};
use std::{
    fs,
    path::Path,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::{Duration, Instant},
};

/// A script of its own in a file, and what the commands after it print.
fn says(e: &mut Editor, dir: &Path, name: &str, lines: &str, ask: &str) -> String {
    let file = dir.join(name);
    fs::write(&file, lines).unwrap();
    let mut said = Vec::new();
    let line = format!("source {}", file.display());
    let mut nobody = std::io::empty();
    let result = e.command(line.as_bytes(), &mut nobody, &mut said);
    let said = String::from_utf8_lossy(&said).into_owned();
    match (result, ask) {
        (Err(error), _) => said + &String::from_utf8_lossy(&e.explain(error)),
        (_, "") => said,
        _ => said + &printed(e, ask),
    }
}

#[test]
fn a_long_loop_of_a_script_has_no_limit() {
    with_file("vim9-loop", b"one\n", |e, dir| {
        let lines = "vim9script\n\
            var sum = 0\n\
            for i in range(5000)\n\
            sum += (i % 2 == 0 ? 1 : 0) + [i, [i]][0] * 0\n\
            endfor\n\
            g:sum = sum\n";
        assert_eq!(says(e, dir, "loop", lines, "echo g:sum").trim(), "2500");
    });
}

/// A thread with the stack that the first one of a program has.
fn with_room(test: fn()) {
    let thread = std::thread::Builder::new().stack_size(8 << 20).spawn(test);
    assert!(thread.is_ok_and(|thread| thread.join().is_ok()));
}

#[test]
fn deep_text_and_deep_calls_are_errors() {
    with_room(|| {
        with_file("vim9-deep", b"one\n", |e, dir| {
            let deep =
                |open: &str, close: &str| open.repeat(100_000) + "1" + &close.repeat(100_000);
            for (name, text) in [
                ("parentheses", deep("(", ")")),
                ("lists", deep("[", "]")),
                ("lambdas", deep("() => ", "")),
                ("signs", deep("!", "")),
                ("sums", deep("1 + ", "")),
                ("choices", deep("true ? 1 : ", "")),
                ("calls", deep("abs(", ")")),
                ("types", format!("<{}>[]", deep("list<", ">"))),
            ] {
                for lines in [
                    format!("vim9script\nvar x = {text}\n"),
                    format!("vim9script\ndef F()\nvar x = {text}\nenddef\ndefcompile\n"),
                ] {
                    // Whether it is an error is not the point, but that it ends.
                    let _ = says(e, dir, name, &lines, "");
                }
            }
            let blocks = "if true\n".repeat(5000);
            let _ = says(
                e,
                dir,
                "blocks",
                &format!("vim9script\ndef F()\n{blocks}"),
                "",
            );
            let lines = "vim9script\n\
                def F(n: number): number\n\
                return F(n + 1) + 1\n\
                enddef\n\
                try\n\
                F(0)\n\
                catch /E132:/\n\
                echo 'deep'\n\
                endtry\n";
            assert_eq!(says(e, dir, "recursion", lines, "").trim(), "deep");
        });
    });
}

#[test]
fn objects_and_closures_that_hold_each_other_go() {
    with_file("vim9-cycles", b"one\n", |e, dir| {
        // The memory that other tests take is no reason to look at them between two lines.
        cycles::grew(u64::MAX);
        let class =
            "class Node\npublic var next: any = null\npublic var all: list<any> = []\nendclass\n";
        runs(e, dir, &format!("vim9script\n{class}"));
        cycles::collect();
        for body in [
            "var a = Node.new()\na.next = a",
            "var a = Node.new()\nvar b = Node.new()\na.next = b\nb.next = a",
            "var a = Node.new()\na.all->add(a)",
            "var l: list<any> = []\nl->add(() => l)",
            "var a = Node.new()\na.next = () => a",
        ] {
            let start = cycles::known();
            let lines = format!(
                "vim9script\n{class}def F()\n{body}\nenddef\nfor i in range(20)\nF()\nendfor\n"
            );
            runs(e, dir, &lines);
            assert!(
                cycles::known() >= start + 20,
                "{} after {start} for {body}",
                cycles::known()
            );
            assert!(cycles::collect() >= 20, "{body}");
            assert!(
                cycles::known() <= start + 4,
                "{} for {body}",
                cycles::known()
            );
        }
    });
}

#[test]
fn a_callback_can_take_away_what_it_is_called_for() {
    with_file("vim9-callback", b"one\n", |e, dir| {
        for body in [
            "var l = [3, 1, 2]\nl->filter((_, v) => {\nl->remove(0)\nreturn true\n})",
            "var l = [3, 1, 2]\nl->map((_, v) => {\nl = []\nreturn v\n})",
            "var l = [3, 1, 2]\nl->sort((a, b) => {\nl->filter((_, _) => false)\nreturn a - b\n})",
            "var d = {a: 1, b: 2}\nd->filter((k, v) => {\nd->remove('b')\nreturn true\n})",
            "var l = [1, 2, 3]\nfor i in l\nl->filter((_, _) => false)\nendfor",
            "var l = [[1], [2]]\nfor [i] in l\nl[1]->remove(0)\nendfor",
        ] {
            // Its value is an error or not, but the editor goes on.
            let _ = says(
                e,
                dir,
                "callback",
                &format!("vim9script\ndef F()\n{body}\nenddef\nF()\n"),
                "",
            );
            assert_eq!(printed(e, "echo 1 + 1").trim(), "2", "{body}");
        }
    });
}

/// Each part of the language, in a few lines that end by themselves whatever is taken away.
const TEXT: &str = r#"vim9script
# A comment
var count: number = 3
final names: list<string> = ['a', 'b', "c\n"]
const table: dict<number> = {one: 1, 'two': 2, [names[0]]: 3}
enum Color
  Red('r', 1),
  Green('g', 2)
  final letter: string
  final place: number
  def Next(): Color
    return Color.values[(this.ordinal + 1) % 2]
  enddef
endenum
interface Shape
  var size: float
  def Area(): float
endinterface
abstract class Base implements Shape
  var size: float = 1.5  # A half more
  static var made: number
  var _hidden: list<number> = [1, 2]
  static def Count(): number
    ++made
    return made
  enddef
  abstract def Area(): float
endclass
class Square extends Base
  def new(size: float)
    this.size = size
  enddef
  def Area(): float
    return this.size * this.size
  enddef
  def string(): string
    return $'square {this.size}'
  enddef
endclass
type Numbers = list<number>
type Turn = func(number, ?string): string
def Sum(all: Numbers, start = 0, ...more: list<number>): number
  var total = start
  for n in all + more
    if n < 0
      continue
    elseif n > 100
      break
    else
      total += n
    endif
  endfor
  return total
enddef
def Make(): list<func(): number>
  var made: list<func(): number>
  for i in range(3)
    var inner = i
    made->add(() => {
      inner += 1
      return inner
    })
  endfor
  return made
enddef
def Texts(what: any): string
  var [first, second; rest] = ['x', 'y', 'z', 'w']
  var lines =<< trim eval END
    one {first}
      two {second .. rest[0]}
  END
  try
    if type(what) == v:t_string
      throw 'text'
    endif
    echo what + 1
  catch /^text/
    first ..= v:exception
  catch
    second = v:exception[: 4]
  finally
    rest->map((_, v) => v .. '!')
  endtry
  return lines->join(',') .. first .. second .. rest[-1]
enddef
def Show(a: number, b = 'x'): string
  return a .. b
enddef
def Loose(n: any, F: Turn = Show): string
  const big = n > 2 ? 0x1F : 0b11
  var d = {a: [1, 2], b: {c: null_string}}
  d.a[1] = big
  d['b'].c = F(big, 'q')
  unlet d.a[0]
  lockvar d.a
  return string(d) .. (d.b.c ?? 'none')
enddef
echo Sum([1, 2, 300], 4, 5) Make()[0]() Texts('a') Texts([]) Loose(3)
echo Color.Red.Next().letter Square.new(2.0).Area() Base.Count()
echo Square.new(3.0) instanceof(Square.new(3.0), Shape)
var F = function(Sum, [[1]])
echo F() names
  ->copy()
  ->map((i, v) => v .. i)
  ->join('-')
{
  var here = names[1 :]
  echo here len(table)
}
if count > 2 && names[0] ==# 'a' || !true
  setline(1, 'text ' .. count)
  :1s/text/more/
  silent! :$delete _
endif
legacy let g:old = 1 + 2
vim9cmd echo g:old + 1
defcompile
echo execute('disassemble Sum')->len() > 9
"#;

/// A small generator of numbers, so that a seed says what happens.
struct Chance(u64);
impl Chance {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % end.max(1) as u64) as usize
    }
    /// The parts of a text: words, numbers, and signs.
    fn damage(&mut self, text: &str) -> Vec<u8> {
        let mut parts: Vec<&[u8]> = Vec::new();
        let bytes = text.as_bytes();
        let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
        let mut start = 0;
        for at in 1..=bytes.len() {
            if at == bytes.len() || !(word(bytes[at]) && word(bytes[at - 1])) {
                parts.push(&bytes[start..at]);
                start = at;
            }
        }
        let first = parts
            .iter()
            .position(|part| *part == b"\n")
            .map_or(0, |at| at + 1);
        for _ in 0..=self.below(4) {
            if parts.len() <= first {
                break;
            }
            let (at, other) = (
                first + self.below(parts.len() - first),
                first + self.below(parts.len() - first),
            );
            match self.below(6) {
                0 => drop(parts.remove(at)),
                1 => parts.insert(at, parts[other]),
                2 => parts.swap(at, other),
                3 => parts[at] = [&b"\n"[..], b"", b" ", b"\xff", b"{", b"(", b"<"][self.below(7)],
                4 => drop(parts.drain(at..(at + self.below(30)).min(parts.len()))),
                _ => parts.truncate(at.max(first + 1)),
            }
        }
        parts.concat()
    }
}

/// So many texts in a usual run of the tests. RANDOM_SECONDS and RANDOM_SEED ask for others.
const ROUNDS: u64 = 300;
/// The seed of the text that runs now.
static NOW: AtomicU64 = AtomicU64::new(0);

#[test]
fn a_damaged_script_never_ends_the_editor() {
    with_room(|| {
        let given = |name| std::env::var(name).ok()?.parse::<u64>().ok();
        let (seconds, first) = (given("RANDOM_SECONDS"), given("RANDOM_SEED").unwrap_or(1));
        let start = Instant::now();
        // A text that does not end is found too.
        std::thread::spawn(|| {
            let mut last = 0;
            loop {
                std::thread::sleep(Duration::from_secs(30));
                let now = NOW.load(Relaxed);
                if now == last && now != u64::MAX {
                    eprintln!("RANDOM_SEED={now} does not end");
                    std::process::abort();
                }
                last = now;
            }
        });
        with_file("vim9-random", b"one\ntwo\n", |e, dir| {
            // The whole text runs without an error, so that what is damaged is reached.
            let whole = says(e, dir, "whole", TEXT, "");
            assert!(
                !whole.contains("Error") && !whole.contains(": E"),
                "{whole}"
            );
            let file = dir.join("damaged");
            for round in 0.. {
                match seconds {
                    Some(seconds) if start.elapsed().as_secs() >= seconds => break,
                    None if round >= ROUNDS => break,
                    _ => {}
                }
                let seed = first + round;
                NOW.store(seed, Relaxed);
                let text = Chance(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1).damage(TEXT);
                fs::write(&file, text).unwrap();
                let begun = Instant::now();
                let _ = run(e, format!("sandbox source {}", file.display()));
                let took = begun.elapsed().as_secs();
                assert!(took < 20, "RANDOM_SEED={seed} took {took} seconds");
                assert_eq!(printed(e, "echo 1 + 1").trim(), "2", "RANDOM_SEED={seed}");
            }
        });
        NOW.store(u64::MAX, Relaxed);
    });
}

/// What is made in the sandbox stays there: whoever calls it later, it can start no program.
#[test]
fn what_the_sandbox_makes_stays_in_it() {
    with_file("vim9-boxed", b"one\n", |e, dir| {
        let old = "def g:Old(): string\n\
            return system('echo out')\n\
            enddef\n\
            def g:Gives(): func\n\
            return () => system('echo out')\n\
            enddef\n";
        fs::write(dir.join("old"), old).unwrap();
        for (name, make, call) in [
            ("def", "sandbox def g:F(): string\nreturn system('echo out')\nenddef", "g:F()"),
            ("joined", "silent!sandbox def g:F(): string\nreturn system('echo out')\nenddef", "g:F()"),
            ("file", "sandbox source old", "g:Old()"),
            ("inner", "sandbox source old", "g:Gives()()"),
            ("lambda", "sandbox g:L = () => system('echo out')", "g:L()"),
            ("partial", "sandbox g:L = function('system', ['echo out'])", "g:L()"),
            ("named", "sandbox g:L = 'system'", "function(g:L, ['1' .. (() => 'x')()])->type()"),
            ("text", "sandbox execute \"def g:F(): string\\n return system('echo out')\\nenddef\"", "g:F()"),
            ("late", "sandbox execute \"def g:F(): func\\n return () => system('echo out')\\nenddef\"", "g:F()()"),
            ("compiled", "sandbox execute \"def g:F(): string\\n return system('echo out')\\nenddef\"\ndefcompile", "g:F()"),
            ("again", "def! g:F(): string\nreturn 'mine'\nenddef\nsandbox def! g:F(): string\nreturn system('echo out')\nenddef", "g:F()"),
        ] {
            let make = make.replace("source old", &format!("source {}", dir.join("old").display()));
            for lines in [
                format!("vim9script\n{make}\ng:said = 'none'\ntry\ng:said = '' .. {call}\ncatch /E48/\ng:said = 'kept'\nendtry\n"),
                format!("vim9script\n{make}\ndef G()\ng:said = 'none'\ntry\ng:said = '' .. {call}\ncatch /E48/\ng:said = 'kept'\nendtry\nenddef\nG()\n"),
            ] {
                let said = says(e, dir, name, &lines, "echo g:said");
                let want = if name == "named" { "2" } else { "kept" };
                assert_eq!(said.trim(), want, "{name}: {lines}");
            }
            let _ = says(e, dir, "end", "vim9script\nunlet! g:L\nsilent! delfunction! g:F\n", "");
        }
        // The sandbox ends with what was in it, also when that failed.
        let after =
            "vim9script\ntry\nsandbox call g:Old()\ncatch\nendtry\necho system('echo out')\n";
        assert_eq!(says(e, dir, "after", after, "").trim(), "out");
    });
}

/// What outside made is the same as before when the sandbox names it, and is of the sandbox when
/// that gives it an argument, a dictionary, or an object.
#[test]
fn what_the_sandbox_names_is_what_it_was() {
    with_file("vim9-named", b"one\n", |e, dir| {
        let outside = "vim9script\n\
            class A\n\
            def Get(): string\n\
            return system('echo out')\n\
            enddef\n\
            static def Own(): string\n\
            return system('echo out')\n\
            enddef\n\
            endclass\n\
            var a = A.new()\n\
            def Mine(): string\n\
            return system('echo out')\n\
            enddef\n\
            def g:Run(more = ''): string\n\
            return system('echo out')\n\
            enddef\n\
            function g:Old(...)\n\
            return system('echo out')\n\
            endfunction\n\
            g:dict = {F: function('g:Old')}\n\
            def g:Names(which: string)\n\
            if which == 'def'\n\
            g:L = Mine\n\
            elseif which == 'class'\n\
            g:L = A.Own\n\
            elseif which == 'object'\n\
            g:L = a.Get\n\
            elseif which == 'inner'\n\
            g:L = () => Mine()\n\
            endif\n\
            enddef\n";
        assert_eq!(says(e, dir, "outside", outside, ""), "");
        for (make, want) in [
            ("call g:Names('def')", "out"),
            ("call g:Names('class')", "out"),
            ("let g:L = function('g:Run')", "out"),
            ("let g:L = funcref('g:Run')", "out"),
            ("let g:L = function('g:Old')", "out"),
            ("let g:L = funcref('g:Old')", "out"),
            ("let g:L = function(function('g:Old'))", "out"),
            ("call g:Names('object')", "kept"),
            ("call g:Names('inner')", "kept"),
            ("let g:L = function('g:Run', ['x'])", "kept"),
            ("let g:L = function('g:Old', ['x'])", "kept"),
            ("let g:L = function('g:Old', {'x': 1})", "kept"),
            ("let g:L = {-> g:Run()}", "kept"),
            ("let g:L = function({-> g:Run()})", "kept"),
        ] {
            let lines = format!(
                "sandbox {make}\ntry\nlet g:said = g:L()\ncatch /E48/\nlet g:said = 'kept'\nendtry\n"
            );
            assert_eq!(
                says(e, dir, "names", &lines, "echo g:said").trim(),
                want,
                "{make}"
            );
        }
    });
}

/// A script that the sandbox refused is read when something outside needs it, and what could not
/// be made without it is made then. One with a mistake of its own stays wrong.
#[test]
fn a_script_that_the_sandbox_refused_is_read_outside() {
    with_file("vim9-refused", b"one\n", |e, dir| {
        fs::create_dir_all(dir.join("autoload")).unwrap();
        let proj = "vim9script\n\
            export var name = 'here'\n\
            export def Get(): string\n\
            return 'got'\n\
            enddef\n";
        fs::write(dir.join("autoload/proj.vim"), proj).unwrap();
        run(e, format!("set rtp={}", dir.display())).unwrap();
        let user = "vim9script\n\
            import autoload 'proj.vim'\n\
            def Inner(): string\n\
            return proj.name .. proj.Get()\n\
            enddef\n\
            def g:Use(): string\n\
            return Inner()\n\
            enddef\n\
            def g:Wrong()\n\
            echo proj.name\n\
            var x: number = 'a'\n\
            enddef\n";
        assert_eq!(says(e, dir, "user", user, ""), "");
        for name in ["proj#Get()", "g:Use()", "g:Wrong()", "proj#name"] {
            let _ = says(
                e,
                dir,
                "boxed",
                &format!("silent! sandbox echo {name}\n"),
                "",
            );
        }
        assert_eq!(printed(e, "echo g:Use()").trim(), "heregot");
        assert_eq!(printed(e, "echo proj#name proj#Get()").trim(), "here got");
        let wrong = "try\ncall g:Wrong()\ncatch\nlet g:said = v:exception\nendtry\n";
        assert!(says(e, dir, "wrong", wrong, "echo g:said").contains("E1012"));
        assert!(says(e, dir, "wrong", wrong, "echo g:said").contains("E1091"));
    });
}

/// All loops and calls have one count, so that none goes on without a look for Ctrl-C.
#[test]
fn calls_and_loops_in_loops_are_counted() {
    with_file("vim9-count", b"one\n", |e, dir| {
        for (name, lines) in [
            ("calls", "def F(n: number): number\nreturn n < 2 ? n : F(n - 1) + F(n - 2)\nenddef\nF(16)\n"),
            ("loops", "def F()\nfor i in range(100)\nfor k in range(20)\nendfor\nendfor\nenddef\nF()\n"),
            ("while", "def F()\nfor i in range(100)\nvar k = 0\nwhile k < 20\nk += 1\nendwhile\nendfor\nenddef\nF()\n"),
            ("walk", "class A\ndef string(): string\nreturn 'a'\nenddef\nendclass\nvar x: any = range(3000)->mapnew((_, v) => [v, A.new()])\ng:n = len(string(x))\n"),
        ] {
            let before = crate::value::LOOKS.get();
            assert_eq!(says(e, dir, name, &format!("vim9script\n{lines}"), ""), "", "{name}");
            assert!(crate::value::LOOKS.get() > before, "{name}");
        }
    });
}

/// A function that holds the one before it, many times over, goes without a call for each.
#[test]
fn a_long_chain_of_closures_goes() {
    with_room(|| {
        with_file("vim9-chain", b"one\n", |e, dir| {
            let lines = "vim9script\n\
                def F(): number\n\
                var L: func = () => 0\n\
                for i in range(200000)\n\
                var Before = L\n\
                L = () => Before\n\
                endfor\n\
                return 1\n\
                enddef\n\
                var O: func = () => 0\n\
                for i in range(20000)\n\
                var Before = O\n\
                O = function((_) => 1, [Before])\n\
                endfor\n\
                O = () => 0\n\
                echo F()\n";
            assert_eq!(says(e, dir, "chain", lines, "").trim(), "1");
        });
    });
}
