//! Macros that the devices for paper have from the start, written in roff. What they do
//! is described in groff_tmac(5), gropdf(1), and the manual of the `pdfmark` macros.
use bu_roff::Device;

/// The same for a web page, which names the file.
const IMAGES: &str = r#".de PSPIC
.  while '\\$1'\\$1' \{\
.    ie '\\$1'-L' .shift
.    el .ie '\\$1'-C' .shift
.    el .ie '\\$1'-R' .shift
.    el .ie '\\$1'-I' .shift 2
.    el .break
.    if !\\n[.$] .break
.  \}
.  br
.  output x X devtag:.block <p style="text-align:center"><img src="\\$1" alt=""></p>
..
.als PDFPIC PSPIC
"#;

/// `PSPIC` and `PDFPIC`: put a picture from a file into the text.
const PICTURES: &str = r#".de PSPIC
.  pspic*where \\$@
.  shift \\n[pspic*gone]
.  br
.  pspic*eps \\$@
..
.de PDFPIC
.  pspic*where \\$@
.  shift \\n[pspic*gone]
.  br
.  ie d pspic*pdf .pspic*pdf \\$@
.  el .pspic*eps \\$@
..
.de pspic*where
.  nr pspic*all \\n[.$]
.  nr pspic*at 1
.  nr pspic*in 0
.  while '\\$1'\\$1' \{\
.    if !\\n[.$] .break
.    ie '\\$1'-L' .nr pspic*at 0
.    el .ie '\\$1'-C' .nr pspic*at 1
.    el .ie '\\$1'-R' .nr pspic*at 2
.    el .ie '\\$1'-I' \{\
.      nr pspic*at 3
.      nr pspic*in (m;\\$2)
.      shift
.    \}
.    el .break
.    shift
.  \}
.  nr pspic*gone \\n[pspic*all]-\\n[.$]
..
.de pspic*eps
.  psbb \\$1
.  ie (\\n[llx] : \\n[lly] : \\n[urx] : \\n[ury]) \{\
.    nr ps-wid \\n[urx]-\\n[llx]
.    nr ps-ht \\n[ury]-\\n[lly]
.    pspic*size \\$2 \\$3
.    ne \\n[ps-desht]u+1v
.    ie '\*[.T]'ps' \{\
\v'\\n[ps-desht]u'\h'\\n[ps-offset]u'\X'ps: import \\$1 \\n[llx] \\n[lly] \\n[urx] \\n[ury] \\n[ps-deswid] \\n[ps-desht]'\v'-\\n[ps-desht]u'
.    \}
.    el \h'\\n[ps-offset]u'\D'p 0 \\n[ps-desht]u \\n[ps-deswid]u 0 0 -\\n[ps-desht]u'
.    br
.    sp \\n[ps-desht]u
.  \}
.  el .pspic*error-hook \\$1
..
.de pspic*error-hook
..
.de pspic*size
.  nr ps-deswid (i;0\\$1)
.  if !\\n[ps-deswid] \{\
.    nr ps-deswid (p;\\n[ps-wid])
.    if (\\n[ps-deswid] > (\\n[.l]-\\n[.i])) .nr ps-deswid \\n[.l]-\\n[.i]
.  \}
.  nr ps-desht (\\n[ps-deswid]*1000/\\n[ps-wid]*\\n[ps-ht]+500/1000)
.  if \\n[.$]>1 .if (\\n[ps-desht] > (i;\\$2)) \{\
.    nr ps-desht (i;\\$2)
.    nr ps-deswid (\\n[ps-desht]*1000/\\n[ps-ht]*\\n[ps-wid]+500/1000)
.  \}
.  nr ps-offset 0
.  if \\n[pspic*at]=1 .nr ps-offset (\\n[.l]-\\n[.i]-\\n[ps-deswid]/2)
.  if \\n[pspic*at]=2 .nr ps-offset (\\n[.l]-\\n[.i]-\\n[ps-deswid])
.  if \\n[pspic*at]=3 .nr ps-offset \\n[pspic*in]
..
"#;

/// Marks, links, and facts of a PDF.
const PDF: &str = r#".nr PDFHREF.LEADING 2000
.nr PDFHREF.VIEW.LEADING 5000
.ds PDFHREF.BORDER 0 0 0
.ds PDFHREF.COLOUR 0.35 0.00 0.60
.defcolor pdf:href rgb 0.35 0.00 0.60
.ds PDFHREF.TEXT.COLOUR pdf:href
.de pdfinfo
.  ds pdf*key \\$1
.  shift
.  output x X ps:exec [\\*[pdf*key] (\\$*) /DOCINFO pdfmark
..
.de pdfview
.  output x X ps:exec [\\$* /DOCVIEW pdfmark
..
.de pdf*here
.  nr pdf*y 0
.  if \\n[nl]>0 .nr pdf*y \\n[nl]
.  if !'\\n[.z]'' .nr pdf*y \\n[.d]
.  nr pdf*y 5000-\\n[pdf*y]
.  output x X ps:exec [/Dest /\\$1 /View [/FitH \\n[pdf*y] u] /DEST pdfmark
..
.nr pdf*marks 0 1
.de pdfbookmark
.  ds pdf*tag
.  if '\\$1'-T' \{\
.    ds pdf*tag \\$2:
.    shift 2
.  \}
.  nr pdf*level (u;\\$1)
.  shift
.  pdf*here pdf:\\*[pdf*tag]bm\\n+[pdf*marks]
.  output x X ps:exec [/Dest /pdf:\\*[pdf*tag]bm\\n[pdf*marks] /Title (\\$*) /Level \\n[pdf*level] /OUT pdfmark
..
.de pdfhref
.  ds pdf*before
.  ds pdf*after
.  ds pdf*to
.  ds pdf*file
.  nr pdf*show 0
.  ds pdf*kind \\$1
.  shift
.  if '\\*[pdf*kind]'O' \{\
.    pdfbookmark \\$@
.    return
.  \}
.  while \\n[.$] \{\
.    ie '\\$1'-D' \{ .ds pdf*to \\$2
.      shift
.    \}
.    el .ie '\\$1'-N' \{ .ds pdf*to \\$2
.      shift
.    \}
.    el .ie '\\$1'-F' \{ .ds pdf*file \\$2
.      shift
.    \}
.    el .ie '\\$1'-P' \{ .ds pdf*before \\$2
.      shift
.    \}
.    el .ie '\\$1'-A' \{ .ds pdf*after \\$2
.      shift
.    \}
.    el .ie '\\$1'-E' .nr pdf*show 1
.    el .if !'\\$1'-X' \{\
.      if '\\$1'--' .shift
.      break
.    \}
.    shift
.  \}
.  if '\\*[pdf*to]'' .ds pdf*to \\$1
.  if '\\*[pdf*kind]'M' \{\
.    pdf*here \\*[pdf*to]
.    if \\n[pdf*show] \&\\$*
.  \}
.  if '\\*[pdf*kind]'W' .pdf*link "/Action << /Subtype /URI /URI (\\*[pdf*to]) >>" \\$@
.  if '\\*[pdf*kind]'L' \{\
.    ie '\\*[pdf*file]'' .pdf*link "/Dest /\\*[pdf*to]" \\$@
.    el .pdf*link "/Action << /Subtype /GoToR /F (\\*[pdf*file]) /D (\\*[pdf*to]) >>" \\$@
.  \}
..
.de pdf*link
.  ds pdf*what \\$1
.  shift
.  ie \\n[.$] .ds pdf*text \\$*
.  el .ds pdf*text \\*[pdf*to]
.  nr pdf*wide \w'\\*[pdf*text]'
\&\\*[pdf*before]\c
\X'pdf: markstart \\n[rst] \\n[rsb] \\n[PDFHREF.LEADING] /Subtype /Link \\*[pdf*what] /Border [\\*[PDFHREF.BORDER]] /Color [\\*[PDFHREF.COLOUR]]'\c
\m[\\*[PDFHREF.TEXT.COLOUR]]\\*[pdf*text]\m[]\X'pdf: markend'\\*[pdf*after]
..
.de pdfnote
.  ds pdf*title
.  if '\\$1'-T' \{\
.    ds pdf*title /Title (\\$2)
.    shift 2
.  \}
.  nr pdf*x \\n[.o]+\\n[.i]+\\n[.k]
.  nr pdf*x2 \\n[pdf*x]+3.5i
.  nr pdf*y 0
.  if \\n[nl]>0 .nr pdf*y \\n[nl]
.  nr pdf*y2 0-\\n[pdf*y]-2i
.  nr pdf*y 0-\\n[pdf*y]
.  output x X ps:exec [/Rect [\\n[pdf*x] u \\n[pdf*y2] u \\n[pdf*x2] u \\n[pdf*y] u] \\*[pdf*title] /Subtype /Text /Contents (\\$*) /ANN pdfmark
..
.de pdfpagename
.  output x X pdf: pagename \\$*
..
.de pdfswitchtopage
.  output x X pdf: switchtopage \\$*
..
.de pdfpause
.  output x X ps: exec %%%%PAUSE
..
.de pdftransition
.  output x X pdf: transition \\$*
..
.de pdfbackground
.  output x X pdf: background \\$*
..
.de pdfmarksuspend
.  output x X pdf: marksuspend
..
.de pdfmarkrestart
.  output x X pdf: markrestart
..
.de pdfsync
..
.de pspic*pdf
.  ds pdf*side -C
.  if \\n[pspic*at]=0 .ds pdf*side -L
.  if \\n[pspic*at]=2 .ds pdf*side -R
.  nr pdf*in 0
.  if \\n[pspic*at]=3 \{\
.    ds pdf*side -L
.    nr pdf*in \\n[pspic*in]
.  \}
.  ie \\n[.$]=3 \{\
.    nr ps-deswid (i;\\$2)
.    nr ps-desht (i;\\$3)
.  \}
.  el \{\
.    psbb \\$1
.    if !(\\n[llx] : \\n[lly] : \\n[urx] : \\n[ury]) .return
.    nr ps-wid \\n[urx]-\\n[llx]
.    nr ps-ht \\n[ury]-\\n[lly]
.    pspic*size \\$2 \\$3
.  \}
.  ne \\n[ps-desht]u
\h'\\n[pdf*in]u'\X'pdf: pdfpic \\$1 \\*[pdf*side] \\n[ps-deswid]u \\n[ps-desht]u \\n[.l]u'
.  br
.  sp \\n[ps-desht]u
..
"#;

/// The macros of a device, and what to call them in messages.
pub fn of(device: Device) -> Vec<(String, String)> {
    let mut list = Vec::new();
    if matches!(device, Device::Ps | Device::Pdf) {
        list.push(("pspic.tmac".to_owned(), PICTURES.to_owned()));
    }
    if device == Device::Html {
        list.push(("pspic.tmac".to_owned(), IMAGES.to_owned()));
    }
    if device == Device::Pdf {
        list.push(("pdf.tmac".to_owned(), PDF.to_owned()));
    }
    list
}
