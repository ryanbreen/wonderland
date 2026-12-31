//! Damaged documents end, without a crash and in bounded time, whatever reads them:
//! each preprocessor, then the formatter, then the driver of a device.
use bu_groff::{
    filters::{Context, Document, ORDER},
    groff, gropdf, grops, grotty, source,
};
use bu_roff::{nroff, Device, Settings};
use std::time::{Duration, Instant};

const EQUATIONS: &str = "\
.EQ (1) I
delim $$
define half % 1 over 2 %
.EN
The value $x sub i sup 2$ and $half + {a over b}$ here.
.EQ
left ( x over y sup 2 right ) = sqrt a ~ sum from {k=0} to n {x sup k} over {k!}
pile { a above b above \"text\" } matrix { ccol { 1 above 2 } rcol { 3 above 4 } }
size +2 bold x hat under dyad vec size 6 { fat y } font CW z up 20 q back 30 r
mark x lineup = accent \"~\" left floor a right ceiling prime ... int from 0 to inf
.EN
";
const PICTURES: &str = "\
.PS 3 4
scale = 1; x = 3; boxwid = .5
define two { box $1; arrow right 1 \"a\" above $2 }
two(\"in\", dashed); two(ht .3 fill .5, <-> dotted .1)
A: [ B: circle rad .2; line from B.e to B.e + (1, .5) then down .2 then left ]
for i = 1 to 5 by *1.5 do X move to A.B + (i, sin(i)); circle rad .1 X
if x > 2 && x != 4 then { ellipse wid 1 ht .5 at 2nd last circle.ne } else { box }
arc cw from (0,0) to (1,1) rad 1 ->; spline right then up 1 then left .5 <-
\"text\" at 1/3 of the way between last box.nw and 1st circle rjust
line chop to A.B.c color \"red\" outlined \"blue\"; box rad .1 thick 2 same
sprintf(\"%g and %.2f\", x, rand()) ljust; reset; print x
.ft B
.PE
";

const TABLES: &str = "\
.TS
box center tab(;) delim($$);
cb s s | cp+2v14, l | n || r1 s, l 5 a lw(1i) x.
Title;_
=
one;1.25;T{
some text in a block
.br
T}
_
\\^;$x over 2.5$ 1,000;\\_
.T&
^ l t l d. 
two;\\Rx;three
.sp 1
four;five;six\\
teen
.TE
";

const ENCODED: &str = "\
.\\\" -*- mode: troff; coding: latin-1 -*-
.ds a \u{e9}\u{e8} \u{20ac} \u{1f600} e\u{301}
.so /nothing/x
\\*a \u{5d0}\u{4e00} -- \u{feff}\u{2028}text
.de X
.so x
..
.X
";

const PAGE: &str = "\
.TH LAMP 1 \"2026-01-02\" \"lamp 1.2\" \"User Commands\"
.SH NAME
lamp \\- turn a light on
.SH DESCRIPTION
.B lamp
turns on the \\m[red]lights\\m[] of a \\f[CR]room\\fP, \\s+2see\\s0
.UR http://example.com/lamps
the list
.UE .
.TP
.BI \\-b \" LEVEL\"
How \\u\\(12\\d bright.
.EX
lamp \\-b 3 hall
.EE
.de NOTE
\\X'html:<i>x</i>'\\$1\\D'l 1i 0'\\l'2i'
..
.NOTE a\\h'1i'b
.IP \\(bu 2n
.ce 2
one
two
.SS More
.RS 2i
.nf
a	b
.RE
";

/// Pseudo-random numbers that are the same in every run.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % n.max(1)
    }

    /// Change a few places of a text: bytes, and pieces that move, go, or come twice.
    fn damage(&mut self, text: &mut Vec<u8>) {
        for _ in 0..=self.below(6) {
            let at = self.below(text.len());
            let end = (at + self.below(40)).min(text.len());
            match self.below(5) {
                0 => drop(text.drain(at..end)),
                1 => {
                    let piece = text[at..end].to_vec();
                    let to = self.below(text.len());
                    text.splice(to..to, piece);
                }
                2 => text.insert(at, b"\"'{}()[]\\.$%-*0189 \n\t;:"[self.below(23)]),
                3 => text.splice(at..end, *b"99999999").for_each(drop),
                _ => {
                    if let Some(byte) = text.get_mut(at) {
                        *byte = self.below(256) as u8;
                    }
                }
            }
        }
    }
}

fn check(option: &str, text: &str, seed: u64) {
    let (_, filter) = ORDER
        .iter()
        .find(|(options, _)| options.contains(option))
        .unwrap();
    let mut random = Random(seed);
    for round in 0..150 {
        let mut damaged = text.as_bytes().to_vec();
        random.damage(&mut damaged);
        let began = Instant::now();
        let device = [Device::Ps, Device::Utf8, Device::Html][round % 3];
        let context = Context {
            device,
            ..Context::default()
        };
        let mut documents = vec![Document {
            name: "x".into(),
            text: damaged.clone(),
        }];
        filter(&context, &mut documents, &mut Vec::new());
        let documents: Vec<_> = documents
            .into_iter()
            .map(|d| (d.name, source::latin1(&d.text)))
            .collect();
        let settings = Settings {
            device,
            intermediate: device != Device::Utf8,
            man: true,
            ..Settings::default()
        };
        let (output, _) = nroff(&settings, &documents, &mut Vec::new());
        if device != Device::Utf8 && !output.is_empty() {
            groff::convert(&context, &[], output).unwrap();
        }
        let took = began.elapsed();
        let shown = String::from_utf8_lossy(&damaged);
        assert!(took < Duration::from_secs(20), "{took:?} for {shown}");
    }
}

#[test]
fn damaged_equations_end() {
    check("e", EQUATIONS, 0x1234_5678_9abc_def1);
}

#[test]
fn damaged_tables_end() {
    check("t", TABLES, 0x1234_5678_9abc_def3);
}

#[test]
fn damaged_pictures_end() {
    check("p", PICTURES, 0x1234_5678_9abc_def2);
}

#[test]
fn damaged_characters_end() {
    check("k", ENCODED, 0x1234_5678_9abc_def4);
    check("s", ENCODED, 0x1234_5678_9abc_def5);
}

#[test]
fn damaged_pages_end() {
    check("s", PAGE, 0x1234_5678_9abc_def6);
}

/// Output of the formatter with all that it can say to a driver.
const OUTPUT: &str = "\
x T pdf
x res 72000 1 1
x init
p1
x font 5 TR
x X ps:exec [/Dest /pdf:bm1 /View [/FitH -31000 u] /DEST pdfmark
x X ps:exec [/Dest /pdf:bm1 /Title (P\\(1\\) \\[u2264]) /Level 1 /OUT pdfmark
x X ps:exec [/Title (Below) /Count -2 /Action << /Subtype /URI /URI (x:y) >> /OUT pdfmark
x X ps:exec [/Rect [252050 u -144000 u 504050 u 0 u] /Subtype /Text /Contents (note) /ANN pdfmark
x X ps:exec [/Title (A title) /DOCINFO pdfmark
f5
s10000
V48000
H72500
x X pdf: markstart 5790 -100 2000 /Subtype /Link /Dest /pdf:bm1 /Border [0 0 0] /Color [.3 0 .6]
tText
wh2500
tmore
n12000 0
V60000
tnext
x X pdf: markend
mr 65535 0 19660
DFk 65535 0 19660 6553
DP 72000 0 0 72000
Da 36000 0 0 -36000
D~ 100 100 200 0 300 300
Dt 3000 0
De 3000 5000
x X pdf: background fillbox 100 50 300 700 2
x X ps: exec gsave currentpoint 2 copy translate 30 rotate neg exch neg exch translate
x X ps: exec %%%%BEGINONCE
C+-
N65
x X ps: exec %%%%ENDONCE
x X ps: exec %%%%PAUSE
x X pdf: pagename one
x X pdf: transition SLIDE Fly 2 H I 90 1.5 true
x X pdf: pdfpic @ -C 100000z 0 300000u
x H 12000
x S 20
tslanted
p2
x X pdf: switchtopage before one
x X tty: link http://example.org/
tlast
x trailer
V792000
x stop
";

/// Drivers say what is wrong with their input, or make something of it.
#[test]
fn output() {
    let folder = std::env::temp_dir().join(format!("damaged-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let picture = folder.join("x.pdf");
    let text = OUTPUT.replace('@', picture.to_str().unwrap());
    let mut random = Random(4_000_037);
    let plan = |plain: bool| gropdf::Plan {
        plain,
        ..gropdf::Plan::default()
    };
    for round in 0..300 {
        // A picture that is damaged, and one that is whole.
        let (page, _) =
            gropdf::convert(plan(true), &[("x".into(), text.clone().into_bytes())]).unwrap();
        let mut page = page;
        if round % 2 == 1 {
            random.damage(&mut page);
        }
        std::fs::write(&picture, &page).unwrap();
        let mut damaged = text.clone().into_bytes();
        if round > 1 {
            random.damage(&mut damaged);
        }
        let began = Instant::now();
        let _ = gropdf::convert(plan(false), &[("x".into(), damaged.clone())]);
        let other = |device: &str| {
            let text = source::characters(&damaged).replace("x T pdf", &format!("x T {device}"));
            [("x".to_owned(), source::bytes(&text))]
        };
        let _ = grops::convert(grops::plan(&[]).unwrap(), &other("ps"));
        let _ = grotty::convert(bu_roff::Terminal::default(), &other("utf8"));
        let took = began.elapsed();
        let shown = String::from_utf8_lossy(&damaged);
        assert!(took < Duration::from_secs(20), "{took:?} for {shown}");
    }
    std::fs::remove_dir_all(&folder).unwrap();
}
