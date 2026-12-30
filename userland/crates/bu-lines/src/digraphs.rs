//! Digraphs: two characters that stand for another one. Ctrl-K in vi, and :digraphs.
//!
//! The pairs are the mnemonics of RFC 1345, and those that Vim's reference manual adds
//! (digraph.txt). What they are was checked against the list that Debian's vi prints.
use super::{texts::about, value::Value, Editor, Result, WRITE};
use bu_bytes::{ByteSlice, Unit};
use std::io::Write;

/// The number of the first character of each line, and the pairs for it and for those after
/// it. A line with # is the heading of those that follow.
const TABLE: &str = r##"A NU
1 SH SX EX ET EQ AK BL BS HT LF VT FF CR SO SI DL D1 D2 D3 D4 NK SY EB CN EM SB EC FS
1D GS RS US SP
23 Nb DO
40 At
5B <( // )> '>
60 '!
7B (! !! !) '? DT PA HO BH NH IN NL SA ES HS HJ VS PD PU RI S2 S3 DC P1 P2 TS CC MW SG
97 EG SS GC SC CI ST OC PM AC NS
# Latin supplement
A1 !I
A1 ~! Ct
A2 c| Pd
A3 $$ Cu
A4 ox Ye
A5 Y- BB
A6 || SE ': Co
A9 cO -a << NO
AC -, -- Rg 'm
AF -= DG
B0 ~o +- 2S
B2 22 3S
B3 33 '' My PI
B6 pp .M
B7 ~. ', 1S
B9 11 -o >> 14 12 34 ?I
BF ~? A!
C0 A` A' A>
C2 A^ A?
C3 A~ A:
C4 A" AA
C5 A@ AE C, E!
C8 E` E' E>
CA E^ E:
CB E" I!
CC I` I' I>
CE I^ I:
CF I" D- N?
D1 N~ O!
D2 O` O' O>
D4 O^ O?
D5 O~ O: *X
D7 /\ O/ U!
D9 U` U' U>
DB U^ U: Y' TH
DE Ip ss a!
E0 a` a' a>
E2 a^ a?
E3 a~ a:
E4 a" aa
E5 a@ ae c, e!
E8 e` e' e>
EA e^ e:
EB e" i!
EC i` i' i>
EE i^ i: d- n?
F1 n~ o!
F2 o` o' o>
F4 o^ o?
F5 o~ o: -: o/ u!
F9 u` u' u>
FB u^ u: y' th y:
FF y" A- a- A( a( A; a; C' c' C> c> C. c. C< c< D< d< D/ d/ E- e- E( e( E. e. E; e; E<
11B e< G> g> G( g( G. g. G, g, H> h> H/ h/ I? i? I- i- I( i( I; i; I. i. IJ ij J> j> K,
137 k, kk L' l' L, l, L< l< L. l. L/ l/ N' n' N, n, N< n< 'n NG ng O- o- O( o( O" o" OE
153 oe R' r' R, r, R< r< S' s' S> s> S, s, S< s< T, t, T< t< T/ t/ U? u? U- u- U( u( U0
16F u0 U" u" U; u; W> w> Y> y> Y: Z' z' Z. z. Z< z<
1A0 O9 o9 OI oi
1A6 yr
1AF U9 u9
1B5 Z/ z/ ED
1CD A< a< I< i< O< o< U< u<
1DE A1 a1 A7 a7 A3 a3 G/ g/ G< g< K< k< O; o; O1 o1 EZ ez j<
1F4 G' g'
2BF ;S
2C7 '<
2D8 '( '. '0 ';
2DD '"
# Greek and Coptic
386 A%
388 E% Y% I%
38C O%
38E U% W% i3 A* B* G* D* E* Z* Y* H* I* K* L* M* N* C* O* P* R*
3A3 S* T* U* F* X* Q* W* J* V* a% e% y% i% u3 a* b* g* d* e* z* y* h* i* k* l* m* n* c*
3BF o* p* r* *s s* t* u* f* x* q* w* j* v* o% u% w%
3D8 'G ,G T3 t3 M3 m3 K3 k3 P3 p3
3F4 '% j3
# Cyrillic
401 IO D% G% IE DS II YI J% LJ NJ Ts KJ
40E V% DZ A= B= V= G= D= E= Z% Z= I= J= K= L= M= N= O= P= R= S= T= U= F= H= C= C% S% Sc
42A =" Y= %" JE JU JA a= b= v= g= d= e= z% z= i= j= k= l= m= n= o= p= r= s= t= u= f= h=
446 c= c% s% sc =' y= %' je ju ja
451 io d% g% ie ds ii yi j% lj nj ts kj
45E v% dz
462 Y3 y3
46A O3 o3
472 F3 f3 V3 v3
480 C3 c3
490 G3 g3
# Hebrew
5D0 A+ B+ G+ D+ H+ W+ Z+ X+ Tj J+ K% K+ L+ M% M+ N% N+ S+ E+ P% P+ Zj ZJ Q+ R+ Sh T+
# Arabic
60C ,+
61B ;+
61F ?+
621 H' aM aH wH ah yH a+ b+ tm t+ tk g+ hk x+ d+ dk r+ z+ s+ sn c+ dd tj zH e+ i+
640 ++ f+ q+ k+ l+ m+ n+ h+ w+ j+ y+ :+ "+ =+ /+ '+ 1+ 3+ 0+
670 aS
67E p+
6A4 v+
6AF gf
6F0 0a 1a 2a 3a 4a 5a 6a 7a 8a 9a
# Latin extended
1E02 B. b.
1E06 B_ b_
1E0A D. d.
1E0E D_ d_ D, d,
1E1E F. f. G- g- H. h.
1E26 H: h: H, h,
1E30 K' k'
1E34 K_ k_
1E3A L_ l_
1E3E M' m' M. m.
1E44 N. n.
1E48 N_ n_
1E54 P' p' P. p. R. r.
1E5E R_ r_ S. s.
1E6A T. t.
1E6E T_ t_
1E7C V? v?
1E80 W!
1E80 W` w!
1E81 w` W' w' W: w: W. w.
1E8A X. x. X: x: Y. y. Z> z>
1E94 Z_ z_ h_ t: w0 y0
1EA2 A2 a2
1EBA E2 e2 E? e?
1EC8 I2 i2
1ECE O2 o2
1EE6 U2 u2
1EF2 Y!
1EF2 Y` y!
1EF3 y`
1EF6 Y2 y2 Y? y?
# Greek extended
1F00 ;' ,' ;! ,! ?; ?, !: ?:
# Punctuation
2002 1N 1M 3M 4M 6M
2009 1T 1H
2010 -1
2013 -N -M -3 !2 =2 '6 '9 .9 9' "6 "9 :9 9" /- /= oo
2025 .. ,.
2030 %0
2032 1' 2' 3'
2057 4'
2035 1" 2" 3" Ca <1 >1 :X
203E '-
2044 /f
# Super- and subscripts
2070 0S
2074 4S 5S 6S 7S 8S 9S +S -S =S (S )S nS 0s 1s 2s 3s 4s 5s 6s 7s 8s 9s +s -s =s (s )s
# Currency
20A4 Li
20A7 Pt
20A9 W=
20AC =e
20AC Eu
20BD =R
20BD =P
# Other
2103 oC
2105 co
2109 oF
2116 N0 PO
211E Rx
2120 SM
2122 TM
2126 Om
212B AO
2153 13 23 15 25 35 45 16 56 18 38 58 78
# Roman numbers
2160 1R 2R 3R 4R 5R 6R 7R 8R 9R aR bR cR
2170 1r 2r 3r 4r 5r 6r 7r 8r 9r ar br cr
# Arrows
2190 <- -! -> -v <> UD
21D0 <=
21D2 =>
21D4 ==
# Mathematical operators
2200 FA
2202 dP TE
2205 /0 DE NB (-
220B -)
220F *P
2211 +Z -2 -+
2217 *- Ob Sb RT
221D 0( 00 -L -V
2225 PP
2227 AN OR (U )U In DI
222E Io
2234 .: :. :R ::
223C ?1
223E CG
2243 ?-
2245 ?=
2248 ?2
224C =?
2250 .=
2253 HI
2260 != =3
2264 =< >=
226A <* *>
226E !< !>
2282 (C )C
2286 (_ )_
2299 0. 02
22A5 -T
22C5 .P
22EE :3 .3
# Technical
2302 Eh
2308 <7 >7 7< 7>
2310 NI
2312 (A
2315 TR
2320 Iu Il
2329 </ />
# Other
2423 Vs
2440 1h 3h 2h 4h
2446 1j 2j 3j 4j
2488 1. 2. 3. 4. 5. 6. 7. 8. 9.
# Box drawing
2500 hh HH vv VV 3- 3_ 3! 3/ 4- 4_ 4! 4/ dr dR Dr DR dl dL Dl LD ur uR Ur UR ul uL Ul UL
251C vr vR
2520 Vr
2523 VR vl vL
2528 Vl
252B VL dh
252F dH Dh
2533 DH uh
2537 uH Uh
253B UH vh
253F vH
2542 Vh
254B VH
2571 FD BD
# Block elements
2580 TB
2584 LB
2588 FB
258C lB
2590 RB .S :S ?S
# Geometric shapes
25A0 fS OS RO Rr RF RY RH RZ RK RX sB
25AC SR Or
25B2 UT uT
25B6 PR Tr
25BC Dt dT
25C0 PL Tl
25C6 Db Dw
25CA LZ 0m
25CE 0o 0M 0L 0R
25D8 Sn Ic
25E2 Fd Bd
# Symbols
2605 *2 *1
261C <H
261E >H
263A 0u 0U SU
2640 Fm
2642 Ml
2660 cS cH cD cC
2669 Md M8 M2
266D Mb Mx MX
# Dingbats
2713 OK
2717 XX
2720 -X
# CJK symbols and punctuation
3000 IS ,_ ._ +" +_ *_ ;_ 0_
300A <+ >+ <' >' <" >" (" )" =T =_ (' )' (I )I
301C -?
# Hiragana
3041 A5 a5 I5 i5 U5 u5 E5 e5 O5 o5 ka ga ki gi ku gu ke ge ko go sa za si zi su zu se ze
305D so zo ta da ti di tU tu du te de to do na ni nu ne no ha ba pa hi bi pi hu bu pu he
3079 be pe ho bo po ma mi mu me mo yA ya yU yu yO yo ra ri ru re ro wA wa wi we wo n5 vu
309B "5 05 *5 +5
# Katakana
30A1 a6 A6 i6 I6 u6 U6 e6 E6 o6 O6 Ka Ga Ki Gi Ku Gu Ke Ge Ko Go Sa Za Si Zi Su Zu Se Ze
30BD So Zo Ta Da Ti Di TU Tu Du Te De To Do Na Ni Nu Ne No Ha Ba Pa Hi Bi Pi Hu Bu Pu He
30D9 Be Pe Ho Bo Po Ma Mi Mu Me Mo YA Ya YU Yu YO Yo Ra Ri Ru Re Ro WA Wa Wi We Wo N6 Vu
30F5 KA KE Va Vi Ve Vo .6 -6 *6 +6
# Bopomofo
3105 b4 p4 m4 f4 d4 t4 n4 l4 g4 k4 h4 j4 q4 x4 zh ch sh r4 z4 c4 s4 a4 o4 e4
311E ai ei au ou an en aN eN er i4 u4 iu v4 nG gn
# Other
3220 1c 2c 3c 4c 5c 6c 7c 8c 9c
FB00 ff fi fl
FB05 ft st"##;

/// All pairs with their characters, or the headings between them.
fn table() -> impl Iterator<Item = std::result::Result<([char; 2], char), &'static str>> {
    TABLE.lines().flat_map(|line| {
        let (first, pairs) = line.split_once(' ').unwrap_or((line, ""));
        let start = u32::from_str_radix(first, 16).ok();
        let heading = start.is_none().then_some(Err(pairs));
        let pairs = pairs
            .split(' ')
            .take(if start.is_some() { usize::MAX } else { 0 });
        let known = pairs.zip(start.unwrap_or(0)..).filter_map(|(pair, code)| {
            let mut pair = pair.chars();
            Some(Ok(([pair.next()?, pair.next()?], char::from_u32(code)?)))
        });
        heading.into_iter().chain(known)
    })
}

/// The pairs that :digraphs has added, in the order in which they came.
#[derive(Default)]
pub(crate) struct Digraphs(Vec<([char; 2], char)>);

const NO_PAIRS: &str = "E1216: digraph_setlist() argument must be a list of lists with two items";

/// The two characters of a digraph that a script gives.
fn pair_in(value: &Value) -> Result<[char; 2]> {
    let text = value.text()?;
    let known = String::from_utf8_lossy(&text);
    let mut all = known.chars();
    let (Some(a), Some(b), None) = (all.next(), all.next(), all.next()) else {
        return Err(about(text, "E1214: Digraph must be just two characters:"));
    };
    match a == '\x1b' || b == '\x1b' {
        true => Err("Escape not allowed in digraph"),
        false => Ok([a, b]),
    }
}
fn character_in(value: &Value) -> Result<char> {
    let text = value.text()?;
    let known = String::from_utf8_lossy(&text);
    let mut all = known.chars();
    match (all.next(), all.next()) {
        (Some(c), None) => Ok(c),
        _ => Err(about(text, "E1215: Digraph must be one character:")),
    }
}

impl Digraphs {
    fn set(&mut self, pair: [char; 2], c: char) {
        match self.0.iter_mut().find(|(known, _)| *known == pair) {
            Some((_, old)) => *old = c,
            None => self.0.push((pair, c)),
        }
    }
    fn exact(&self, pair: [char; 2]) -> Option<char> {
        let own = self.0.iter().find(|(known, _)| *known == pair).copied();
        let known = own.or_else(|| table().flatten().find(|(known, _)| *known == pair));
        known.map(|(_, c)| c)
    }
}

impl Editor {
    /// The character that two others stand for, in either order.
    pub fn digraph(&self, a: char, b: char) -> Option<char> {
        let found = self.digraphs.exact([a, b]);
        // A line cannot hold a newline, which stands for a NUL.
        let shown = |c| if c == '\n' { '\0' } else { c };
        found.or_else(|| self.digraphs.exact([b, a])).map(shown)
    }

    /// The first two characters that stand for this one.
    /// The numbers of the character at a place, as ga shows them.
    pub fn character(&self, row: usize, col: usize) -> String {
        let line = self.buffer.line(row).unwrap_or_default();
        let mut text = Vec::new();
        for unit in line.get(col..).unwrap_or_default().units().take(8) {
            let Unit::Scalar(c) = unit else {
                break;
            };
            // Marks that combine come after their character.
            if !text.is_empty() && bu_locale::wcwidth(c) != 0 {
                break;
            }
            let n = c as u32;
            // With the characters that Ctrl-K takes for it, the message is shorter.
            let pair = self.digraph_of(c).filter(|_| n != 0 && n != 10);
            let digraph = pair.map_or(String::new(), |[a, b]| format!(", Digr {a}{b}"));
            let octal = if pair.is_some() { "Oct" } else { "Octal" };
            text.push(match n {
                0..32 | 127 => {
                    let shown = char::from(n as u8 ^ 0x40);
                    format!("<^{shown}>  {n},  Hex {n:02x},  {octal} {n:03o}{digraph}")
                }
                32..127 => format!("<{c}>  {n},  Hex {n:02x},  {octal} {n:03o}{digraph}"),
                _ => format!("<{c}> {n}, Hex {n:04x}, {octal} {n:o}{digraph}"),
            });
        }
        if text.is_empty() {
            return "NUL".to_owned();
        }
        text.join(" ")
    }

    pub fn digraph_of(&self, c: char) -> Option<[char; 2]> {
        let own = self.digraphs.0.iter().copied();
        let mut all = table().flatten().chain(own);
        all.find(|(_, known)| *known == c).map(|(pair, _)| pair)
    }

    /// :digraphs shows them, or adds some.
    pub(crate) fn digraphs(
        &mut self,
        args: &[u8],
        headings: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        if args.is_empty() {
            return self.list_digraphs(headings, out);
        }
        let text = String::from_utf8_lossy(args);
        let mut rest = text.trim_start();
        while !rest.is_empty() {
            let mut pair = rest.chars();
            let (Some(a), Some(b)) = (pair.next(), pair.next()) else {
                return Err(self.blame(rest.as_bytes(), "Digraph must be just two characters"));
            };
            if a == '\x1b' || b == '\x1b' {
                return Err("Escape not allowed in digraph");
            }
            rest = pair.as_str().trim_start();
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            let number = rest[..digits].parse().ok().and_then(char::from_u32);
            let c = number.ok_or("Number expected")?;
            rest = rest[digits..].trim_start();
            self.digraphs.set([a, b], c);
        }
        Ok(())
    }
    /// The functions of scripts for them.
    pub(crate) fn on_digraphs(
        &mut self,
        name: &[u8],
        given: &[Value],
        _: &mut dyn Write,
    ) -> Result<Option<Value>> {
        let truth = Value::from_truth(true);
        Ok(Some(match name {
            b"digraph_get" => {
                let [a, b] = pair_in(&given[0])?;
                // Measured: two that stand for nothing give the second one.
                Value::Text(self.digraph(a, b).unwrap_or(b).to_string().into_bytes())
            }
            b"digraph_set" => {
                let one = (pair_in(&given[0])?, character_in(&given[1])?);
                self.digraphs.set(one.0, one.1);
                truth
            }
            b"digraph_setlist" => {
                let Value::List(list) = &given[0] else {
                    return Err(NO_PAIRS);
                };
                for item in list.items.borrow().iter() {
                    let Value::List(item) = item else {
                        return Err(NO_PAIRS);
                    };
                    let [pair, c] = &item.items.borrow()[..] else {
                        return Err(NO_PAIRS);
                    };
                    let one = (pair_in(pair)?, character_in(c)?);
                    self.digraphs.set(one.0, one.1);
                }
                truth
            }
            b"digraph_getlist" => {
                let whole = given.first().is_some_and(Value::is_something);
                let own = self.digraphs.0.iter().copied();
                let changed = |pair| self.digraphs.0.iter().any(|(known, _)| *known == pair);
                let known = table()
                    .flatten()
                    .filter(|(pair, _)| whole && !changed(*pair));
                let shown = known.chain(own).map(|([a, b], c)| {
                    let texts = [format!("{a}{b}"), c.to_string()];
                    let texts = texts.map(|text| Value::Text(text.into_bytes()));
                    texts.to_vec().into()
                });
                shown.collect::<Vec<Value>>().into()
            }
            _ => return Ok(None),
        }))
    }

    fn list_digraphs(&mut self, headings: bool, out: &mut dyn Write) -> Result<()> {
        self.table = true;
        /// The columns of one pair, its character, and its number.
        const CELL: usize = 13;
        let mut text = String::new();
        let mut at = 0;
        let own = self.digraphs.0.iter().copied().map(Ok);
        let changed = |pair| self.digraphs.0.iter().any(|(known, _)| *known == pair);
        let all = table().filter(|one| !matches!(one, Ok((pair, _)) if changed(*pair)));
        for one in all.chain(own) {
            let ([a, b], c) = match one {
                Ok(one) => one,
                Err(heading) if headings => {
                    let line = if at > 0 { "\n" } else { "" };
                    text += &format!("{line}{heading}\n");
                    at = 0;
                    continue;
                }
                Err(_) => continue,
            };
            let (shown, width) = match c {
                '\n' => ("^@".to_owned(), 2),
                '\0'..' ' | '\x7f' => (format!("^{}", char::from(c as u8 ^ 0x40)), 2),
                '\u{80}'..'\u{a0}' => (format!("<{:02x}>", c as u32), 4),
                _ => (c.to_string(), bu_locale::wcwidth(c).max(0) as usize),
            };
            let blanks = " ".repeat(2usize.saturating_sub(width));
            let cell = format!("{a}{b} {shown}{blanks} {:>3}", c as u32);
            text += &cell;
            at += 1;
            if (at + 1) * CELL > self.cols.unwrap_or(80) {
                text.push('\n');
                at = 0;
            } else {
                let used = 4 + width.max(2) + (c as u32).to_string().len().max(3);
                text += &" ".repeat(CELL.saturating_sub(used));
            }
        }
        if at > 0 {
            text.push('\n');
        }
        out.write_all(text.as_bytes()).map_err(|_| WRITE)
    }
}
