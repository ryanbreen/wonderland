#!/usr/bin/env python3
"""Run random small programs of Vim's script language in Vim and in vi, and compare what they give.

    python3 scripts.py --vi PATH SEED COUNT

Each editor has at most 1 GB of memory, because some of the programs grow without an end.
This runs in the reference image (tools/bcapture/README.md) as an ordinary user. Nothing that a
program does reaches out of a new folder below /tmp. The same seed makes the same programs. Of the
programs that differ it prints the shortest, one of each kind, with the first value that differs.
"""

import argparse
import concurrent.futures
import os
import random
import re
import resource
import subprocess
import tempfile

# What every program has. P() keeps the values, with the items of dictionaries in the order of
# their keys, because Vim has them in none.
PRELUDE = r"""
let g:out = []
func! C(v, d) abort
  if a:d > 6 | return '...' | endif
  let t = type(a:v)
  if t == 4
    return {'D': map(sort(items(a:v)), {i, x -> [x[0], C(x[1], a:d + 1)]})}
  elseif t == 3
    return map(copy(a:v), {i, x -> C(x, a:d + 1)})
  elseif t == 2
    return ['F', get(a:v, 'name'), C(get(a:v, 'args'), a:d + 1), C(get(a:v, 'dict'), a:d + 1)]
  endif
  return a:v
endfunc
func! P(...) abort
  for v in a:000
    call add(g:out, string(C(v, 0)))
  endfor
endfunc
func! Add(a, b) abort
  return a:a + a:b
endfunc
func! Cat(a, ...) abort
  return a:a . join(a:000, '/')
endfunc
func! Opt(a, b = 7, c = a:b * 2) abort
  return [a:a, a:b, a:c]
endfunc
func! Self() dict abort
  return get(self, 'n', 'none')
endfunc
func! Down(n) abort
  return a:n <= 0 ? 0 : a:n + Down(a:n - 1)
endfunc
" What a deferred call gets to work with.
let g:D = {'n': 0}
func! D.up(by) dict abort
  let self.n += a:by
  call P(self.n)
endfunc
"""

# The expressions. A line "KIND:" starts the forms of a kind, and "KIND 0:" those without parts.
# "@num" is an expression of that kind, "@any" is one of any kind, "@num0" is one without parts, and
# "@{a @| b}" is one of the two. A number and "x" in front say how often a form comes.
GRAMMAR = r"""
num 0:
0 @| 1 @| 2 @| 3 @| -1 @| 10 @| 7 @| 0x1f @| 017 @| 0b101 @| 0o17 @| 255 @| 100000 @| 2147483647 @| -5 @| 08
num:
6x @num @{+ @| - @| * @| / @| %} @num
(@num @{== @| != @| < @| > @| <= @| >= @| <? @| >#} @num)
(@str @{== @| != @| ==# @| ==? @| !=? @| < @| > @| <= @| >=? @| is @| isnot} @str)
(@float @{== @| != @| < @| > @| >=} @float)
(@list @{== @| != @| ==? @| is @| isnot} @list)
(@dict @{== @| != @| is @| isnot} @dict)
(@blob @{== @| != @| is} @blob)
2x (@num @{&& @| ||} @num)
!@num
-@num
(@str @{=~ @| !~ @| =~# @| =~? @| !~?} @pat)
len(@any)
strlen(@str)
stridx(@str, @str)
strridx(@str, @str@{ @| , 2})
index(@list, @any@{ @| , 1 @| , 0, 1 @| , -1})
count(@{@list @| @str @| @dict}, @any)
@{max @| min}(@list)
str2nr(@str@{ @| , 16 @| , 8 @| , 2 @| , 10})
@{and @| or @| xor}(@num, @num)
invert(@num)
type(@any)
empty(@any)
has_key(@dict, @str)
match(@{@str @| @list}, @pat@{ @| , 1 @| , 0, 2 @| , -1})
matchend(@str, @pat)
char2nr(@str)
float2nr(@float)
strchars(@str@{ @| , 1 @| , 0})
get(@list, @num, @num)
@{strwidth @| strdisplaywidth @| strcharlen}(@str)
(@num @{<< @| >>} @{1 @| 3 @| 0 @| 70 @| @num})
@{byteidx @| charidx @| byteidxcomp @| strgetchar}(@str, @num)
Down(@{0 @| 3 @| 9})
exists(@{'g:v1' @| '*Add' @| '*strlen' @| 'v1' @| 'v:true' @| '*Nope' @| '&ts' @| ':echo'})
@str->@{strlen() @| str2nr() @| stridx("a")}
2x @item
str 0:
4x '@{ @| a @| abc @| foo bar @| Hello @| it''s @| 12 @| -7x @| 0x1F @| 1.5 @| a,b,c @| été @| ß @| 日本 @| x\y @| tail  @| aXbXc @| %d @| 007 @| 0b11 @| 1e3 @| foo.bar @| a|b @| a"b}'
4x "@{ @| tab\there @| a\nb @| \x41\x42 @| \u00e9 @| \101 @| q\"q @| b\\s @| \<Esc>x @| \<C-a> @| \U1F600 @| e\u0301 @| \r @| \e[0m @| a|b @| it's @| \<lt>x @| \z @| 0123456789}"
@{$'n={1 + 2}' @| $"v={'a' .. 1}z" @| $'{{x}}' @| $'{3}{4}'}
str:
7x @{@str @| @num} @{. @| ..} @{@str @| @str @| @num @| @float}
string(@{@num @| @str @| @float @| @list @| @bool @| @blob})
join(@list@{ @| , ',' @| , ''})
@{toupper @| tolower}(@str)
repeat(@str, @{0 @| 2 @| 3 @| -1})
strpart(@str, @num0@{ @| , 2 @| , -1 @| , 1, 1})
@str[@{0 @| 1 @| -1 @| 5 @| @num0}]
2x @str[@{ @| 0 @| 1 @| -2 @| 3 @| @num0}:@{ @| 0 @| 1 @| -1 @| -2 @| 9 @| @num0}]
3x substitute(@str, @pat, @{'X' @| '[&]' @| '\1-\2' @| '\u&' @| '\U&\E.' @| '' @| '\=submatch(0) . 1' @| {m -> m[0] . 'q'} @| "\\n" @| '\n' @| '\r'}, @{'' @| 'g'})
2x printf('<@{%d @| %5d @| %-5d| @| %05d @| %+d @| %x @| %#x @| %o @| %b @| %08b @| %.3d}>', @num)
2x printf('<@{%s @| %10s @| %-10s| @| %.2s @| %S @| %5S @| %.2S}>', @any)
printf('<@{%f @| %.2f @| %e @| %g @| %G @| %10.3f @| %+.1f @| %.0f @| %#g @| %.10g}>', @float)
printf('<@{%*d @| %.*f @| %2$s %1$s @| %s}>', @num, @any)
nr2char(@{65 @| 233 @| 0x4e2d @| 10 @| @num0})
escape(@str, @{'a' @| ' \' @| '' @| "\""})
matchstr(@str, @pat@{ @| , 1 @| , 0, 2})
tr(@str, @{'abc', 'xyz' @| 'a', 'é' @| 'é', 'e' @| 'ab', 'x'})
trim(@str@{ @| , 'a' @| , ' a', 1 @| , '', 2})
reverse(@str)
strcharpart(@str, @num0@{ @| , 2 @| , 1, 1})
json_encode(@{@list @| @str @| @num @| @float @| @bool @| {'a': @str}})
fnamemodify(@{'/a/b.c' @| 'x/y.tar.gz' @| 'b' @| '/a/b/' @| ''}, @{':t' @| ':r' @| ':e' @| ':h' @| ':t:r' @| ':e:e' @| ':s?b?c?' @| ':gs?a?b?'})
simplify(@{'a/../b' @| './x//y' @| '/../a' @| 'a/b/..' @| '../x'})
@{shellescape @| fnameescape}(@str)
slice(@str, @num0@{ @| , 2 @| , -1})
list2str(@{[65, 66] @| [233, 0x301] @| @list0})
get(@dict, @str0, @str)
map(@str, @{{i, c -> c . '.'} @| 'toupper(v:val)' @| {i, c -> i}})
filter(@str, @{'v:val =~ "[a-m]"' @| {i, c -> i % 2}})
@str->@{toupper() @| substitute('a', 'b', 'g') @| split('')->join('_') @| repeat(2)}
@{strtrans @| keytrans @| sha256 @| glob2regpat}(@str)
eval(@{'1 + 2' @| "'a' . 1" @| string(@str)})
execute(@{'echo 1' @| 'echo "a" 2 | echon 3' @| ['echo 1', 'echo [2]'] @| 'echo {"a": 1.5}'})
2x @item
pat:
'@{a @| b\+ @| \d\+ @| [a-c] @| ^. @| .$ @| x* @| \s @| \w\+ @| o\|a @| \(a\)\(b\) @| \cABC @| \CA @| . @| \<\w @| , @| \v(\w)(.) @| [^a] @| \u @| \zsb @| o\{2} @| \%[ab] @| $ @| ^ @| \n @| é @| \ze.}'
item:
@list[@{0 @| 1 @| -1 @| @num}]
@dict[@{'a' @| 'b' @| 'x' @| @str}]
get(@dict, 'a')
2x @call
call:
call(@func, [@{ @| @any @| @any, @any @| @any, @any, @any}])
@{Add @| Cat @| Opt}(@{@any @| @any, @any @| @any, @any, @any})
@any->{x -> @any0}()
float 0:
0.0 @| 1.5 @| -2.25 @| 3.14159 @| 1.0e10 @| 1.0e-5 @| 123456.789 @| 2.0 @| 1.0e100 @| 0.1
float:
5x @{@float @| @num} @{+ @| - @| * @| /} @float
3x @{sqrt @| sin @| cos @| atan @| exp @| floor @| ceil @| round @| trunc @| log @| log10 @| tanh @| sinh @| abs @| acos @| cosh @| tan @| asin}(@{@float @| @num})
pow(@float, @{2 @| 0.5 @| -1 @| 3.0})
str2float(@{'1.5' @| 'abc' @| '1e3' @| '-0x10' @| 'inf' @| '-nan' @| ' 2.5x' @| '1.0e400' @| @str})
@{fmod @| atan2}(@float, @float)
-@float
bool 0:
v:true @| v:false @| v:null @| v:none
bool:
json_decode(@{'true' @| 'null'})
blob 0:
0z @| 0z00 @| 0z01.02 @| 0z0123ABCD @| 0zFF00FF @| 0z61626364
blob:
@blob + @blob
@blob[@{ @| 0 @| 1 @| -2}:@{0 @| 1 @| -1}]
list2blob(@{[1, 2, 255] @| [] @| [256] @| [-1] @| @list})
@{reverse @| copy}(@blob)
map(@blob, @{'v:val + 1' @| {i, b -> i} @| '300'})
filter(@blob, @{'v:val' @| {i, b -> i}})
add(@blob0, @{1 @| 255 @| 256 @| 'x'})
insert(@blob0, @{9 @| 256 @| -1}@{ @| , 1 @| , -1 @| , 9})
func 0:
function('Add') @| {a, b -> a + b} @| {-> 42} @| function('len') @| {x -> x} @| function('Cat', ['q']) @| {x, y -> string(x) . string(y)} @| {... -> a:0} @| function('Down') @| funcref('Add', [1])
func:
{x -> @num}
{x, ... -> [x, a:0, a:000]}
function('@{Add @| Cat @| Opt}', [@any])
function('Self', {'n': @num0})
each:
{i, x -> x} @| 'v:val' @| {i, x -> [i, x]} @| 'v:val . ""' @| {_, x -> type(x)} @| 'v:key' @| 'string(v:val)' @| {i, x -> i + 1}
list 0:
[] @| [1, 2, 3] @| ['b', 'a', 'c'] @| [3, 1, 2] @| [1, 'a', [2]] @| range(5) @| ['x'] @| [1.5, 2] @| [[1, 2], [3, 4]] @| ['A', 'b', 'C', 'a']
list:
5x [@{ @| @any @| @any, @any @| @any, @any, @any, }]
2x @list + @list
3x @list[@{ @| 0 @| 1 @| -2 @| @num0}:@{ @| 0 @| 1 @| -1 @| 9 @| @num0}]
2x split(@str@{ @| , @pat @| , @pat, 1 @| , '' @| , '\zs'})
2x sort(@list@{ @| , 'n' @| , 'i' @| , 1 @| , 'N' @| , 'f' @| , {a, b -> a - b} @| , {a, b -> a == b ? 0 : a > b ? -1 : 1} @| , 'l'})
uniq(@list@{ @| , 'i' @| , 'n'})
2x @{map @| mapnew}(@list, @each)
filter(@list, @{'v:val' @| {i, x -> i % 2} @| 'v:key > 0' @| {i, x -> !empty(x)} @| 'v:val isnot 1'})
@{reverse @| copy @| deepcopy}(@list)
range(@{3 @| 1, 5 @| 5, 1, -2 @| 0 @| 2, 1 @| 3, 1 @| 1, 9, 4 @| 1, 2, 0})
add(@list, @any)
insert(@list, @any@{ @| , 1 @| , -1 @| , 9})
extend(@list, @list@{ @| , 1 @| , -1 @| , 0})
sort(@{keys @| items @| values}(@dict))
matchlist(@str, @pat)
matchstrpos(@{@str @| @list}, @pat)
flatten@{ @| new}(@list@{ @| , 1 @| , 0 @| , -1})
str2list(@str)
repeat(@list, 2)
slice(@list, @num0@{ @| , 2 @| , -1})
Opt(@any@{ @| , @any @| , @any, @any})
json_decode(@{'[1, 2.5, "a", null, true]' @| '{"a": [1]}' @| '[1,' @| '"\u00e9\n"' @| ' 12 ' @| '{"a":1,"a":2}' @| '[1 2]' @| 'tru' @| '' @| '-3e2' @| '[Infinity]' @| json_encode(@list0)})
reduce(@list, @{{a, x -> a + x} @| {a, x -> [a, x]} @| {a, x -> a . x}}@{ @| , 0 @| , [] @| , ''})
blob2list(@blob)
dict 0:
{} @| {'a': 1} @| {'a': 1, 'b': 2} @| #{x: 1, y: 'z'} @| {1: 'one'} @| {'n': [1, 2], 'm': {'k': 0}} @| #{a-b: 3}
dict:
4x {@{ @| 'a': @any @| 'b': @any, 'x y': @any @| 1: @any, 'a': @any, 'n': @any}}
#{k: @any, l: @any}
extend@{ @| new}(@dict, @dict@{ @| , 'keep' @| , 'force' @| , 'error'})
map(@dict, @each)
filter(@dict, @{'v:val' @| 'v:key =~ "a"' @| {k, v -> k == 'a'}})
copy(@dict)
"""

KINDS = ["num", "num", "str", "str", "list", "list", "dict", "float", "func", "bool", "blob"]


def grammar():
    forms, here = {}, None
    for line in GRAMMAR.strip("\n").split("\n"):
        if re.fullmatch(r"[a-z]+( 0)?:", line):
            here = forms.setdefault(line[:-1].replace(" ", ""), [])
            continue
        if here is None:
            raise ValueError(line)
        times = re.match(r"(\d+)x ", line)
        form = line[times.end() :] if times else line
        # A line with alternatives at its top is one form for each.
        parts = form.split(" @| ") if "@{" not in form else [form]
        here.extend(parts * (int(times[1]) if times else 1))
    return forms


FORMS = grammar()


def alternatives(text):
    """The parts of "@{a @| b}", without those of others in it, and where it ends."""
    depth, at, start, parts = 0, 0, 0, []
    while at < len(text):
        if text.startswith("@{", at):
            depth, at = depth + 1, at + 2
        elif text.startswith("@| ", at) and depth == 0:
            parts.append(text[start:at])
            at = start = at + 3
        elif text[at] == "{":
            depth, at = depth + 1, at + 1
        elif text[at] == "}":
            if depth == 0:
                return parts + [text[start:at]], at + 1
            depth, at = depth - 1, at + 1
        else:
            at += 1
    raise ValueError(text)


class Program:
    """One random program. `names` has the variables that it can use, with their kinds."""

    def __init__(self, chance):
        self.chance, self.names, self.count = chance, {}, 0
        self.function = chance.random() < 0.6

    def pick(self, *all):
        return self.chance.choice(all)

    def known(self, kind):
        names = [name for name, its in self.names.items() if its == kind]
        return self.chance.choice(names) if names else None

    def new(self, kind):
        self.count += 1
        name = ("F%d" if kind == "func" else "v%d") % self.count
        if self.chance.random() < 0.15:
            name = ("l:" if self.function else "g:") + name
        return name

    def fill(self, form, depth):
        out = ""
        while form:
            before, sign, rest = form.partition("@")
            out += before
            if not sign:
                break
            if rest.startswith("{"):
                parts, end = alternatives(rest[1:])
                # A blank in front of the bar is not part of what comes before it.
                last = parts.pop()
                parts = [part.removesuffix(" ") for part in parts] + [last]
                out += self.fill(self.chance.choice(parts), depth)
                form = rest[1 + end :]
                continue
            kind = re.match(r"([a-z]+)(0?)", rest)
            out += self.make(kind[1], 0 if kind[2] else depth)
            form = rest[kind.end() :]
        return out

    def make(self, kind, depth):
        if kind == "any":
            kind = self.chance.choice(KINDS)
        if kind in KINDS:
            if self.chance.random() < 0.03:
                kind = self.chance.choice(KINDS)
            name = self.known(kind) if self.chance.random() < 0.3 else None
            if name:
                return name
        bare = FORMS.get(kind + "0")
        if bare and (depth <= 0 or self.chance.random() < 0.1):
            return self.fill(self.chance.choice(bare), 0)
        made = self.fill(self.chance.choice(FORMS[kind]), depth - 1)
        if kind in KINDS and self.chance.random() < 0.05:
            return "(%s ? %s : %s)" % (self.make("num", 0), made, self.make(kind, 0))
        return "(%s)" % made if self.chance.random() < 0.06 else made

    def lines(self, count, depth, loop):
        out, names = [], dict(self.names)
        for _ in range(count):
            out += self.statement(depth, loop)
        if depth < 2:
            # A name of a block that may not have run is not used after it.
            self.names = {name: kind for name, kind in self.names.items() if name in names}
        return out

    def block(self, depth, loop):
        return self.lines(self.pick(1, 1, 2), depth - 1, loop)

    def change(self, kind, name):
        make = self.make
        if kind in ("num", "float"):
            return "let %s %s= %s" % (name, self.chance.choice("+-*/%."), make(kind, 1))
        if kind == "str":
            return "let %s %s= %s" % (name, self.pick(".", ".."), make(self.pick("str", "num"), 1))
        if kind == "list":
            part = self.pick("[0:1]", "[1:]", "[:0]", "[:]")
            return self.pick(
                "let %s += %s" % (name, make("list", 1)),
                "let %s[%s] = %s" % (name, self.pick(0, -1, 1, 9), make("any", 1)),
                "let %s%s %s %s" % (name, part, self.pick("=", "+="), make("list", 1)),
                "let %s[0] %s= %s" % (name, self.chance.choice("+-.*"), make("num", 1)),
                "unlet %s[%s]" % (name, self.pick("0", "1", "-1", "0:1", "1:")),
                "call %s(%s, %s)" % (self.pick("add", "remove", "insert"), name, make("num", 1)),
            )
        if kind == "dict":
            return self.pick(
                "let %s.a = %s" % (name, make("any", 1)),
                "let %s['b'] = %s" % (name, make("any", 1)),
                "let %s.a += 1" % name,
                "let %s.a .= 'q'" % name,
                "let %s.c = {} | let %s.c.d = 1" % (name, name),
                "unlet %s.a" % name,
                "unlet! %s.zz" % name,
                "call remove(%s, 'a')" % name,
            )
        if kind == "blob":
            change = self.pick("[0] = 9", " += 0z11", "[1] = 256", "[0:1] = 0zAABB", "[0] += 1")
            return "let %s%s" % (name, change)
        return "unlet " + name

    def lock(self, name, kind):
        """Lock a part of a list or a dictionary, and change it."""
        part = "[%s]" % self.pick(0, 1, -1, "0:1") if kind == "list" else ".a"
        out = ["%s %s%s" % (self.pick("lockvar", "lockvar!", "lockvar 1"), name, part)]
        out += ["try", self.change(kind, name), "catch", "call P(v:exception)", "endtry"]
        if self.chance.random() < 0.5:
            out += ["unlockvar! " + name]
        return out + ["call P(%s)" % name]

    def visit(self, name, kind):
        """Change a list or a dictionary in the function that it is gone through with."""
        change = self.pick(
            "add(%s, 1)", "remove(%s, 0)", "extend(%s, [5])", "reverse(%s)", "map(%s, 0)",
            "filter(%s, 0)", "insert(%s, 7)", "len(%s)", "copy(%s)",
        ) if kind == "list" else self.pick(
            "remove(%s, 'a')", "extend(%s, {'z': 1})", "map(%s, 0)", "filter(%s, 0)", "len(%s)",
        )
        each = "{k, x -> %s}" % (change % name)
        way = self.pick("map", "filter", "mapnew", "foreach", "reduce" if kind == "list" else "map")
        out = ["try", "call %s(%s, %s)" % (way, name, each), "catch", "call P(v:exception)"]
        return out + ["endtry", "call P(%s)" % name]

    def leave(self):
        """A way out of a :try, and another one in its :finally."""
        ways = ["throw 'one'", "call P(1)", "let v0 = undefined"]
        ways += ["return 1", "return 2"] if self.function else []
        name = self.new("num")
        first, last = self.pick(*ways), self.pick("break", "continue", *ways)
        inner = ["try", first, "finally", last, "endtry"]
        if self.chance.random() < 0.4:
            inner = ["try", self.pick("break", *ways), "finally"] + inner + ["endtry"]
        return ["for %s in [1, 2]" % name, *inner, "endfor", "call P(%s)" % name]

    def later(self):
        """A call that waits for the end of the function."""
        return self.pick(
            ["defer call(g:D.up, [%s], g:D)" % self.make("num", 0)],
            ["let F0 = g:D.up", "defer F0(1)"],
            ["let F0 = {-> P('later')}", "defer F0()"],
            ["let v0 = [1]", "defer P(v0)", "let v0 += [2]"],
        )

    def boxed(self):
        """Something that the sandbox does or makes."""
        return self.pick(
            ["sandbox call P(%s)" % self.make("any", 1)],
            ["sandbox let F0 = {-> setenv('NOTHING', '1')}", "call P(F0())"],
            ["sandbox let F0 = {x -> [x]}", "call P(F0(%s))" % self.make("any", 0)],
            ["sandbox call setline(1, 'x')"],
            ["sandbox let v0 = map([1, 2], 'v:val + 1')", "call P(v0)"],
        )

    def statement(self, depth, loop):
        make, kind, choice = self.make, self.chance.choice(KINDS), self.chance.randrange(46)
        name = self.known(kind)
        if choice >= 40:
            kind = self.pick("list", "list", "dict")
            name = self.known(kind)
        if choice in (40, 41) and name:
            return self.lock(name, kind)
        if choice in (42, 43) and name:
            return self.visit(name, kind)
        if choice == 43 or choice == 44 and not self.function:
            return self.boxed()
        if choice == 44:
            return self.later()
        if choice >= 40:
            return self.leave()
        if choice < 11:
            value, name = make(kind, 2), self.new(kind)
            self.names[name] = kind
            return ["%s %s = %s" % (self.pick("let", "let", "let", "const"), name, value)]
        if choice < 15 and name:
            return [self.change(kind, name)]
        if choice < 18 and depth > 0:
            out = ["if " + make("num", 2)] + self.block(depth, loop)
            if self.chance.random() < 0.3:
                out += ["elseif " + make("num", 2)] + self.block(depth, loop)
            if self.chance.random() < 0.5:
                out += ["else"] + self.block(depth, loop)
            return out + ["endif"]
        if choice < 21 and depth > 0:
            name = self.new("num")
            if self.chance.random() < 0.15:
                each = self.pick("items({'a': 1})", "[[1, 2], [3, 4]]", "[[1]]", "[[1, 2, 3]]")
                head = "for [%s, %s] in %s" % (name, self.new("num"), each)
            else:
                head = "for %s in %s" % (name, make(self.pick("list", "list", "str", "blob"), 1))
            self.names[name] = "num"
            return [head] + self.block(depth, True) + ["endfor"]
        if choice < 23 and depth > 0:
            name = self.new("num")
            head = ["let %s = 0" % name, "while %s < %d" % (name, self.chance.randrange(1, 5))]
            return head + ["let %s += 1" % name] + self.block(depth, True) + ["endwhile"]
        if choice < 27 and depth > 0:
            out = ["try"] + self.block(depth, loop)
            if self.chance.random() < 0.8:
                which = self.pick("", "/.*/", "/E121/", r"/^Vim\%((\a\+)\)\=:E/", "/foo/", "/E7/")
                out += [("catch " + which).strip(), "call P(v:exception)"]
                out += self.block(depth, loop)
            if self.chance.random() < 0.4:
                out += ["finally"] + self.block(depth, loop)
            return out + ["endtry"]
        if choice == 27 and loop:
            return ["if %s | %s | endif" % (make("num", 1), self.pick("break", "continue"))]
        if choice == 28:
            return ["throw " + self.pick("'foo'", "'E7 x'", make("str", 1))]
        if choice == 29 and self.function:
            return [self.pick("return", "return " + make("any", 2))]
        if choice == 30 and name:
            how = self.pick("lockvar", "unlockvar", "lockvar!", "lockvar 1", "unlockvar!", "lockvar 0")
            return [how + " " + name]
        if choice == 31:
            names = self.pick("a1, b1", "a1; b1", "a1, b1; c1")
            return ["let [%s] = %s" % (names, make("list", 1)), "call P(a1, b1)"]
        if choice == 32:
            return ['execute "call P(" . %s . ")"' % make("num", 1)]
        if choice == 33:
            texts = [self.pick("  a", "    b {1 + 1}", "c'd", "", "{{x}}") for _ in range(2)]
            how = self.pick("trim END", "END", "trim eval END")
            return ["let h9 =<< " + how] + texts + ["END", "call P(h9)"]
        if choice == 34 and self.function:
            return ["defer P(%s)" % make("any", 1)]
        if choice == 35:
            part = self.pick("'a'", "1 + 1")
            return ["let my_{%s}x = %s" % (part, make("num", 1)), "call P(my_{%s}x)" % part]
        return ["call P(%s)" % make("any", 3)]

    def text(self, number):
        body = self.lines(self.chance.randrange(2, 7), 2, False)
        values = [name for name, kind in self.names.items() if kind != "func"]
        body += ["call P(%s)" % name for name in values[:6]]
        if not self.function:
            return ["try"] + body + ["catch", "call P(v:exception)", "endtry"]
        head = "func! T%d()%s" % (number, self.pick("", " abort", " abort", " range"))
        call = ["try", "call P(T%d())" % number, "catch", "call P(v:exception)", "endtry"]
        return [head] + body + ["endfunc"] + call + ["delfunc! T%d" % number]


def limit():
    """An editor whose memory grows without end hurts nobody else."""
    resource.setrlimit(resource.RLIMIT_AS, (1 << 30, 1 << 30))


def run(editor, programs, folder):
    """What each program gives, by its number, and how the editor ended."""
    script, out = os.path.join(folder, "script.vim"), os.path.join(folder, "out")
    lines = [PRELUDE]
    for number, program in programs:
        lines += ["call add(g:out, '#### %d')" % number] + program
    lines.append("call writefile(g:out, 'out')")
    with open(script, "w", encoding="utf-8") as file:
        file.write("\n".join(lines) + "\n")
    if os.path.exists(out):
        os.remove(out)
    how = ["-N", "-u", "NONE", "-i", "NONE", "-es", "-S", script, "-c", "qa!"]
    places = {"HOME": folder, "LANG": "C.UTF-8", "TERM": "xterm", "PATH": os.environ["PATH"]}
    try:
        end = subprocess.run(
            [editor, *how], cwd=folder, env=places, stdin=subprocess.DEVNULL,
            capture_output=True, timeout=60, preexec_fn=limit,
        ).returncode
    except subprocess.TimeoutExpired:
        end = "no end"
    given, last = {}, None
    if os.path.exists(out):
        with open(out, encoding="utf-8", errors="replace") as file:
            for line in file.read().split("\n"):
                if line.startswith("#### "):
                    last = given.setdefault(int(line[5:]), [])
                elif last is not None:
                    # The number of a function without a name is another one.
                    line = re.sub(r"<lambda>\d+", "<lambda>N", line)
                    last.append(re.sub(r"'\d+'", "'N'", line))
    return given, end


def compare(options, first):
    numbers = range(first, min(first + 100, options.count))
    programs = [
        (n, Program(random.Random("%d/%d" % (options.seed, n))).text(n)) for n in numbers
    ]
    differ = []
    with tempfile.TemporaryDirectory(prefix="scripts") as folder:
        both = [run(editor, programs, folder)[0] for editor in (options.vim, options.vi)]
        for number, program in programs:
            given = [one.get(number) for one in both]
            if None in given or given[0] != given[1]:
                # Another program can have ended the file or left something behind.
                alone = [(number, program)]
                given = [run(editor, alone, folder) for editor in (options.vim, options.vi)]
                given = [one.get(number, ["ended: %s" % end]) for one, end in given]
            if given[0] != given[1]:
                differ.append((program, *given))
    return differ


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("seed", type=int)
    parser.add_argument("count", type=int)
    parser.add_argument("--vi", required=True)
    parser.add_argument("--vim", default="/usr/bin/vim")
    parser.add_argument("--show", type=int, default=20)
    parser.add_argument("--jobs", type=int, default=6)
    options = parser.parse_args()
    with concurrent.futures.ThreadPoolExecutor(options.jobs) as pool:
        found = pool.map(lambda first: compare(options, first), range(0, options.count, 100))
        differ = [one for some in found for one in some]
    print("%d of %d programs differ" % (len(differ), options.count))
    differ.sort(key=lambda one: len("\n".join(one[0])))
    kinds = set()
    for program, vim, vi in differ:
        at = next(i for i in range(len(vim) + 1) if vim[i : i + 1] != vi[i : i + 1])
        values = vim[at : at + 1], vi[at : at + 1]
        kind = re.sub(r"[\d.]+|'[^']*'", "", str(values))[:120]
        if kind not in kinds and len(kinds) < options.show:
            kinds.add(kind)
            print("\n".join(["", *program, "vim: %s" % values[0], "vi:  %s" % values[1]]))


if __name__ == "__main__":
    main()
