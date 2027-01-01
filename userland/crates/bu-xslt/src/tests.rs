use crate::*;
use std::{cell::RefCell, time::Duration};

const SMALL: Limits = Limits {
    memory: 1 << 22,
    depth: 1000,
    time: Duration::from_secs(5),
};
/// Files by name, and what was asked for and said.
#[derive(Default)]
struct Files {
    all: Vec<(&'static str, String)>,
    heard: RefCell<Vec<String>>,
}
impl Library for Files {
    fn read(&self, address: &str, _: &str) -> Option<(Vec<u8>, String)> {
        self.heard.borrow_mut().push(format!("read {address}"));
        let own = self.all.iter().find(|(name, _)| *name == address)?;
        Some((own.1.clone().into_bytes(), address.into()))
    }
    fn say(&self, text: &str) {
        self.heard.borrow_mut().push(text.into());
    }
}
fn sheet(body: &str) -> String {
    format!(
        "<xsl:stylesheet version='1.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>\
         <xsl:output omit-xml-declaration='yes'/>{body}</xsl:stylesheet>"
    )
}
fn root(body: &str) -> String {
    sheet(&format!("<xsl:template match='/'>{body}</xsl:template>"))
}
fn made_with(style: &str, bytes: &[u8], files: &Files, limits: &Limits) -> Result<String, Fault> {
    let style = Sheet::read(style.as_bytes(), "s.xsl", files, limits)?;
    let meter = Meter::new(limits);
    let document = Document::read(bytes, None, "d.xml", &style, &meter)?;
    let made = document
        .through(&style, &[], files, &meter)?
        .write(&meter)?;
    Ok(String::from_utf8_lossy(&made.bytes).into_owned())
}
fn made(style: &str, document: &str) -> Result<String, Fault> {
    made_with(style, document.as_bytes(), &Files::default(), &SMALL)
}
fn why(style: &str, document: &str) -> String {
    made(style, document).unwrap_err().0
}

const SHOP: &str = "<!DOCTYPE shop [<!ENTITY e 'an <b>entity</b>'>\
    <!ATTLIST item id ID #IMPLIED kind CDATA 'plain'>]>\
    <shop><item id='a' price='10.5'><name>Apple</name></item>\
    <item id='b' price='2'><name>pear</name></item>\
    <item id='c' price='-3'><name>Banana</name><!--c--><?p q?></item><m>x &e; y</m></shop>";

#[test]
fn style_sheets_do_what_they_say() {
    let cases = [
        (root("<r a='{1+1}'>x</r>"), "<r a=\"2\">x</r>\n"),
        (
            root(
                "<xsl:for-each select='//item'><xsl:sort select='@price' data-type='number'/>\
                 <xsl:value-of select='name'/>,</xsl:for-each>",
            ),
            "Banana,pear,Apple,\n",
        ),
        (
            sheet(
                "<xsl:key name='k' match='item' use='@id'/><xsl:template match='/'>\
                 <xsl:value-of select=\"key('k', 'b')/name\"/>\
                 <xsl:value-of select=\"id('c')/name\"/></xsl:template>",
            ),
            "pearBanana\n",
        ),
        (
            sheet(
                "<xsl:template match='@*|node()'><xsl:copy>\
                 <xsl:apply-templates select='@*|node()'/></xsl:copy></xsl:template>\
                 <xsl:template match='item'/><xsl:template match='item[2]' priority='1'>\
                 <xsl:number/></xsl:template>",
            ),
            "<shop>2<m>x an <b>entity</b> y</m></shop>\n",
        ),
        (
            root("<x xsl:use-attribute-sets='s' b='own'/>").replace(
                "<xsl:template",
                "<xsl:attribute-set name='s'><xsl:attribute name='a'>1</xsl:attribute>\
                 <xsl:attribute name='b'>2</xsl:attribute></xsl:attribute-set><xsl:template",
            ),
            "<x a=\"1\" b=\"own\"/>\n",
        ),
        (
            root(
                "<xsl:variable name='v'><i>1</i></xsl:variable><xsl:copy-of select='$v'/>\
                 <xsl:value-of select=\"concat($v, format-number(1234.5, '#,##0.00'))\"/>",
            ),
            "<i>1</i>11,234.50\n",
        ),
        (
            root("<xsl:value-of select=\"document('other.xml')\"/>none"),
            "none\n",
        ),
        (
            root("<html><br/><p/></html>"),
            "<html>\n<br><p></p>\n</html>\n",
        ),
    ];
    for (style, right) in cases {
        assert_eq!(made(&style, SHOP).unwrap(), right, "{style}");
    }
}
#[test]
fn what_is_wrong_has_a_line() {
    let style = root("\n\n<xsl:value-of select='1 +'/>");
    assert!(why(&style, "<a/>").starts_with("s.xsl:3: "));
    assert!(why(&root(""), "<a>\n<b></a>").starts_with("line 2: "));
    // What nobody comes to is only told.
    let files = Files::default();
    let style = root("<a/><xsl:if test='0'><xsl:x/><xsl:value-of select='$n + f()'/></xsl:if>");
    assert_eq!(
        made_with(&style, b"<a/>", &files, &SMALL).unwrap(),
        "<a/>\n"
    );
    assert_eq!(files.heard.borrow().len(), 3);
    assert!(why(&style.replace("'0'", "'1'"), "<a/>").contains("\"x\" is not known"));
    for wrong in [
        "",
        "a",
        "<a>",
        "<a/><b/>",
        "<a b='1' b='2'/>",
        "<a>&e;</a>",
        "<a>&#0;</a>",
        "<a:b/>",
        "<a b=1/>",
        "<a>]]></a>",
        "<!DOCTYPE a [<!ENTITY e '&e;'>]><a>&e;</a>",
        "<!DOCTYPE a [<!ENTITY e SYSTEM '/etc/passwd'>]><a>&e;</a>",
        "<!DOCTYPE a [<!ENTITY e '<b>'>]><a>&e;</b></a>",
        "<a xmlns:x='u' xmlns:y='u' x:b='' y:b=''/>",
    ] {
        assert!(made(&root("x"), wrong).is_err(), "{wrong}");
    }
}
#[test]
fn a_style_sheet_reads_only_what_it_is_given() {
    let files = Files {
        all: vec![
            (
                "more.xsl",
                sheet("<xsl:template name='t'>from more</xsl:template>"),
            ),
            ("o.xml", "<o>other</o>".into()),
        ],
        ..Files::default()
    };
    let body = "<xsl:call-template name='t'/><xsl:value-of select=\"document('o.xml')/o\"/>\
                <xsl:message>said</xsl:message><xsl:value-of select=\"document('/etc/hosts')\"/>";
    let style = root(body).replace("<xsl:output", "<xsl:import href='more.xsl'/><xsl:output");
    let made = made_with(&style, b"<a/>", &files, &SMALL).unwrap();
    assert_eq!(made, "from moreother\n");
    let right = ["read more.xsl", "read o.xml", "said", "read /etc/hosts"];
    assert_eq!(*files.heard.borrow(), right);
    let own = root("").replace("<xsl:output", "<xsl:include href='s.xsl'/><xsl:output");
    let files = Files {
        all: vec![("s.xsl", own.clone())],
        ..Files::default()
    };
    let fault = made_with(&own, b"<a/>", &files, &SMALL).unwrap_err();
    assert!(fault.0.contains("includes itself"), "{fault}");
}
#[test]
fn the_limits_hold() {
    let call = "<xsl:template name='t'><xsl:param name='p'/><xsl:call-template name='t'>\
                <xsl:with-param name='p' select='concat($p, $p, 1)'/></xsl:call-template>\
                </xsl:template><xsl:template match='/'><xsl:call-template name='t'/>\
                </xsl:template>";
    assert!(why(&sheet(call), "<a/>").contains("more memory"));
    let plain = call.replace("concat($p, $p, 1)", "1");
    assert!(why(&sheet(&plain), "<a/>").contains("call each other"));
    let circle = "<xsl:template match='/'><xsl:apply-templates select='.'/></xsl:template>";
    assert!(why(&sheet(circle), "<a/>").contains("call each other"));
    let twice = "<xsl:variable name='a' select='$b'/><xsl:variable name='b' select='$a'/>";
    assert!(why(&sheet(twice), "<a/>").contains("needs itself"));
    let sets = "<xsl:attribute-set name='a' use-attribute-sets='a'/><xsl:template match='/'>\
                <r xsl:use-attribute-sets='a'/></xsl:template>";
    assert!(made(&sheet(sets), "<a/>").is_err());
    // Ten entities that each have ten of the one before.
    let mut bomb = String::from("<!DOCTYPE a [<!ENTITY e0 'some text'>");
    for at in 1..10 {
        let ten = format!("&e{};", at - 1).repeat(10);
        bomb += &format!("<!ENTITY e{at} '{ten}'>");
    }
    for own in ["<a>&e9;</a>", "<a b='&e9;'/>"] {
        assert!(made(&root("x"), &format!("{bomb}]>{own}")).is_err());
    }
    let deep = "<a>".repeat(100_000);
    assert!(why(&root("x"), &deep).contains("in each other"));
    assert!(made(&deep, "<a/>").is_err());
    // Three loops in each other take too long.
    let limits = Limits {
        time: Duration::from_millis(200),
        ..SMALL
    };
    let many = format!("<a>{}</a>", "<b/>".repeat(3000));
    for slow in [
        "<xsl:for-each select='//b'><xsl:for-each select='//b'><xsl:for-each select='//b'>\
         <xsl:if test='0'>x</xsl:if></xsl:for-each></xsl:for-each></xsl:for-each>",
        "<xsl:value-of select='count(//b[count(//b[count(//b) = 1]) = 1])'/>",
        "<xsl:value-of select='count(//b[//b[//b = 1] = 1])'/>",
    ] {
        let start = std::time::Instant::now();
        let fault = made_with(&root(slow), many.as_bytes(), &Files::default(), &limits);
        assert!(fault.unwrap_err().0.contains("more time"), "{slow}");
        assert!(start.elapsed() < Duration::from_secs(4), "{slow}");
    }
}
/// Whoever writes the document chooses how long a text is, and how many nodes have it in them.
#[test]
fn long_texts_are_work() {
    let limits = |time| Limits {
        memory: 1 << 26,
        time: Duration::from_millis(time),
        ..SMALL
    };
    let text = "1234567".repeat(1 << 17);
    let deep = format!("{}{text}{}", "<b>".repeat(990), "</b>".repeat(990));
    let deep = |style: &str| {
        let files = Files::default();
        let style = Sheet::read(style.as_bytes(), "s.xsl", &files, &SMALL)?;
        let meter = Meter::new(&limits(10_000));
        let document = Document::read(deep.as_bytes(), None, "d.xml", &style, &meter)?;
        let made = document.through(&style, &[], &files, &Meter::new(&limits(20)));
        made.map(drop)
    };
    for test in [". &gt; 5", "sum(.) = 5", ". = 5", ". = $all", "key('k', .)"] {
        let style = sheet(&format!(
            "<xsl:key name='k' match='c' use='1'/><xsl:template match='/'>\
             <xsl:variable name='t' select='string(.)'/><xsl:variable name='all' select='//b'/>\
             <xsl:value-of select=\"count(//b[{test}])\"/></xsl:template>"
        ));
        let start = std::time::Instant::now();
        let fault = deep(&style).unwrap_err();
        assert!(fault.0.contains("more time"), "{test}: {fault}");
        assert!(start.elapsed() < Duration::from_secs(2), "{test}");
    }
}
/// A text that many see is there once.
#[test]
fn shared_texts_count_once() {
    let long = "x".repeat(50_000);
    let many = format!("<a><t>{long}</t>{}</a>", "<b/>".repeat(500));
    let body = "<xsl:template match='/'><xsl:variable name='t' select='string(a/t)'/>\
        <xsl:for-each select='a/b'><xsl:variable name='own' select='$t'/>\
        <xsl:call-template name='t'><xsl:with-param name='p' select='$own'/>\
        </xsl:call-template></xsl:for-each><xsl:apply-templates select='a/b'>\
        <xsl:with-param name='p' select='concat($t, 1)'/></xsl:apply-templates></xsl:template>\
        <xsl:template name='t' match='b'><xsl:param name='p'/>\
        <xsl:if test='string-length($p) != 50000 + (position() = 0)'>.</xsl:if></xsl:template>";
    assert_eq!(made(&sheet(body), &many).unwrap().len(), 501);
    // Those that differ count for as long as they are there.
    let deep = "<xsl:template match='/'><xsl:for-each select='a/b'><xsl:call-template name='t'>\
        <xsl:with-param name='p' select='concat(../t, position())'/></xsl:call-template>\
        </xsl:for-each><xsl:call-template name='u'><xsl:with-param name='p' select='string(a/t)'/>\
        </xsl:call-template></xsl:template><xsl:template name='t'/><xsl:template name='u'>\
        <xsl:param name='p'/><xsl:message>u</xsl:message><xsl:call-template name='u'>\
        <xsl:with-param name='p' select='concat($p, 1)'/></xsl:call-template></xsl:template>";
    let files = Files::default();
    let fault = made_with(&sheet(deep), many.as_bytes(), &files, &SMALL).unwrap_err();
    assert!(fault.0.contains("more memory"), "{fault}");
    let count = files.heard.borrow().len();
    assert!((40..90).contains(&count), "{count}");
}
#[test]
fn an_unknown_encoding_is_utf_8() {
    let style = root("<r>\u{e9}\u{20ac}</r>");
    let style = style.replace("omit-xml-declaration='yes'", "encoding='windows-1252'");
    let right = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<r>\u{e9}\u{20ac}</r>\n";
    assert_eq!(made(&style, "<a/>").unwrap(), right);
}
/// An attribute never gets another namespace by what comes behind it.
#[test]
fn prefixes_in_use_stay() {
    let new = |name: &str, space: &str| {
        format!("<xsl:attribute name='{name}' namespace='{space}'>v</xsl:attribute>")
    };
    let cases = [
        (
            format!("<a xmlns:p='u1'><b p:x='1'>{}</b></a>", new("p:y", "u2")),
            "<a xmlns:p=\"u1\"><b p:x=\"1\" xmlns:p_1=\"u2\" p_1:y=\"v\"/></a>\n",
        ),
        (
            format!(
                "<a xmlns:ns_1='u1'><b ns_1:x='1'>{}</b></a>",
                new("x", "u2")
            ),
            "<a xmlns:ns_1=\"u1\"><b ns_1:x=\"1\" xmlns:ns_2=\"u2\" ns_2:x=\"v\"/></a>\n",
        ),
        (
            "<a xmlns:p='u1'><b p:x='1'><xsl:copy-of select='/*/namespace::*'/></b></a>".into(),
            "<a xmlns:p=\"u1\"><b p:x=\"1\" xmlns:q=\"u3\"/></a>\n",
        ),
    ];
    for (body, right) in cases {
        let made = made(&root(&body), "<a xmlns:p='u2' xmlns:q='u3'/>").unwrap();
        let sorted = |text: &str| {
            let mut words: Vec<_> = text.split([' ', '>', '/']).map(String::from).collect();
            words.sort();
            words
        };
        assert_eq!(sorted(&made), sorted(right), "{made}");
    }
}
#[test]
fn space_is_kept_where_the_document_says_so() {
    let style = sheet(
        "<xsl:strip-space elements='*'/><xsl:template match='/'><xsl:value-of select='a'/>\
         </xsl:template>",
    );
    let document =
        "<a> <b xml:space='preserve'> <c> </c><c xml:space='default'> <d> </d></c></b> </a>";
    assert_eq!(made(&style, document).unwrap(), "  \n");
}
/// Expressions and elements in each other as deep as they may be fit into the stack.
#[test]
fn the_stack_is_large_enough() {
    let inside = |count: usize, text: &str| "(1+".repeat(count) + text + &")".repeat(count);
    let mut style = String::new();
    for at in 0..19 {
        let next = inside(45, &format!("$v{}", at + 1));
        style +=
            &format!("<xsl:variable name='v{at}'><xsl:value-of select='{next}'/></xsl:variable>");
    }
    style += "<xsl:variable name='v19' select='1'/><xsl:template match='/'>";
    let own = sheet(&format!(
        "{style}<xsl:value-of select='$v0'/></xsl:template>"
    ));
    let long = format!("<xsl:value-of select='{}'/>", ["1"; 120].join("+"));
    assert!(why(&root(&long), "<a/>").contains("too much"));
    let long = format!("<xsl:value-of select='{}'/>", ["1 = 2"; 5000].join(" or "));
    assert_eq!(made(&root(&long), "<a/>").unwrap(), "false\n");
    let deep = root(&format!("{}{}", "<b>".repeat(290), "</b>".repeat(290)));
    let run = move || {
        assert_eq!(made(&own, "<a/>").unwrap(), "856\n");
        assert!(made(&deep, "<a/>").is_ok());
        assert!(
            why(&root(&format!("{deep}{deep}")), "<a/>").contains("\"stylesheet\" is not known")
        );
    };
    let own = std::thread::Builder::new().stack_size(1 << 23).spawn(run);
    own.unwrap().join().unwrap();
}

const STYLE: &str = "<xsl:stylesheet version='1.0' xmlns:x='u:x' \
    xmlns:xsl='http://www.w3.org/1999/XSL/Transform' exclude-result-prefixes='x'>\
    <xsl:output method='html' indent='yes' encoding='ISO-8859-1' doctype-system='s'/>\
    <xsl:strip-space elements='shop x:*'/><xsl:key name='k' match='item' use='@id|name'/>\
    <xsl:decimal-format name='d' decimal-separator=',' grouping-separator='.'/>\
    <xsl:param name='p' select='count(//item) * 2'/><xsl:attribute-set name='s'>\
    <xsl:attribute name='z'>{1}</xsl:attribute></xsl:attribute-set>\
    <xsl:template match='/'><html xsl:use-attribute-sets='s' b='{$p}{{'><head/>\
    <xsl:apply-templates select='shop/*' mode='m'><xsl:sort select='name' order='descending'/>\
    <xsl:with-param name='q' select=\"substring(., 2, 3)\"/></xsl:apply-templates>\
    <xsl:call-template name='t'><xsl:with-param name='n' select='5'/></xsl:call-template>\
    </html></xsl:template><xsl:template match=\"item[position() mod 2 = 1]/name|id('b')\" \
    mode='m' priority='2'><xsl:number level='multiple' count='item|name' format='1.a'/>\
    <xsl:copy-of select='../@*'/></xsl:template><xsl:template match='*' mode='m'>\
    <xsl:param name='q'/><xsl:variable name='v'><i><xsl:value-of select='$q'/></i>\
    </xsl:variable><xsl:copy><xsl:copy-of select='$v'/><xsl:choose>\
    <xsl:when test=\"key('k', @id)[1] and not(@price &lt; 0)\"><xsl:element name='e{@id}'>\
    <xsl:attribute name='x:a'><xsl:number value='17' format='I'/></xsl:attribute>\
    <xsl:value-of select=\"format-number(@price div 3, '#.##0,0#', 'd')\"/></xsl:element>\
    </xsl:when><xsl:otherwise><xsl:comment>o</xsl:comment></xsl:otherwise></xsl:choose>\
    <xsl:apply-templates mode='m'/></xsl:copy></xsl:template><xsl:template name='t'>\
    <xsl:param name='n'/><xsl:if test='$n &gt; 0'><xsl:value-of select=\"translate(\
    normalize-space(string($n)), '123', 'abc')\"/><xsl:call-template name='t'><xsl:with-param \
    name='n' select='$n - 1'/></xsl:call-template></xsl:if></xsl:template></xsl:stylesheet>";

const DAMAGE: Limits = Limits {
    memory: 1 << 22,
    depth: 200,
    time: Duration::from_millis(500),
};
#[test]
fn damaged_documents() {
    let style = Sheet::read(STYLE.as_bytes(), "s", &Files::default(), &SMALL).unwrap();
    let wide: Vec<u8> = SHOP.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let more = b"<?xml version='1.0' encoding='windows-1252'?><!DOCTYPE a SYSTEM 'x' [\
        <!ELEMENT a (b|c)*><!NOTATION n PUBLIC 'q'><!ENTITY % p '<!ENTITY f \"&#38;#60;\">'>%p;\
        <!ENTITY u SYSTEM 'u.png' NDATA n>]><a xml:space='preserve' xmlns:q='u:q' xmlns='d'>\
        <q:b q:c='&f;&#x41;' id='1'/><![CDATA[ ]]&<>]]>&f;\x80<!-- - --></a>";
    let good = [
        SHOP.as_bytes().to_vec(),
        [&[0xff, 0xfe], &wide[..]].concat(),
        more.to_vec(),
    ];
    bu_damage::run("documents of XML", 6000, 1 << 26, &good, |bytes| {
        let meter = Meter::new(&DAMAGE);
        let document = Document::read(bytes, None, "d", &style, &meter);
        let made = document.and_then(|own| own.through(&style, &[], &Files::default(), &meter));
        drop(made.and_then(|own| own.write(&meter)));
    });
}
#[test]
fn damaged_style_sheets() {
    let good = [STYLE.as_bytes().to_vec()];
    bu_damage::run("style sheets", 6000, 1 << 26, &good, |bytes| {
        let Ok(style) = Sheet::read(bytes, "s", &Files::default(), &DAMAGE) else {
            return;
        };
        let meter = Meter::new(&DAMAGE);
        let document = Document::read(SHOP.as_bytes(), None, "d", &style, &meter);
        let made = document.and_then(|own| own.through(&style, &[], &Files::default(), &meter));
        drop(made.and_then(|own| own.write(&meter)));
    });
}
#[test]
fn damaged_expressions_and_entities() {
    let style = root("<a/>");
    let style = Sheet::read(style.as_bytes(), "s", &Files::default(), &SMALL).unwrap();
    let good = [
        "/descendant::item[@price > 2 and position() != last()]/name[1]/text() | //@id",
        "sum(//item/@price) div -count(id('a b')/..) mod 3 * (2 - .5) >= string-length('x')",
        "substring(concat('ab', \"c\", local-name(//*)), 1.5, 1 div 0) = ../processing-instruction('p')",
        "//item[contains(translate(name, 'a', 'b'), 'b')][last()]/ancestor-or-self::node()",
    ];
    let good = good.map(|text| text.as_bytes().to_vec());
    bu_damage::run("expressions", 20_000, 1 << 26, &good, |bytes| {
        let Ok(text) = std::str::from_utf8(bytes) else {
            return;
        };
        let meter = Meter::new(&DAMAGE);
        let document = Document::read(SHOP.as_bytes(), None, "d", &style, &meter).unwrap();
        let params = [("p", Given::Expr(text))];
        drop(document.through(&style, &params, &Files::default(), &meter));
    });
    let good =
        b"<!ENTITY a 'b'><!ENTITY % c 'IGNORE'><![%c;[<!ENTITY d 'e'>]]><!ATTLIST x y (z|w) \
        'z' v NMTOKENS #FIXED ' a  b '><!--x--><?y z?><!ENTITY o PUBLIC 'p' 's'>";
    bu_damage::run(
        "files of entities",
        6000,
        1 << 26,
        &[good.to_vec()],
        |bytes| {
            drop(Entities::new(bytes));
        },
    );
}
