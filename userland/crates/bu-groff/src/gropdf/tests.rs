use super::{import::Source, *};

const HEAD: &str = "x T pdf\nx res 72000 1 1\nx init\np1\nx font 5 TR\nf5\ns10000\n";

fn document(text: &str, plan: Plan) -> (String, Vec<String>) {
    let input = ("x".to_owned(), format!("{HEAD}{text}x stop\n").into_bytes());
    let (out, errors) = convert(
        Plan {
            plain: true,
            ..plan
        },
        &[input],
    )
    .unwrap();
    (source::characters(&out), errors)
}

/// Pages can be found again in what we wrote, and a page that is a picture of another
/// has all that it needs.
#[test]
fn a_picture_of_our_own_page() {
    let (inner, errors) = document("V72000\nH72000\ntHello\n", Plan::default());
    assert_eq!(errors, [""; 0]);
    let source = Source::read(&source::bytes(&inner)).unwrap();
    assert_eq!(source.size(), [612.0, 792.0]);
    let mut objects = Objects::default();
    let number = source.copy(&mut objects).unwrap();
    let copy = source::characters(&objects.file(number, number));
    for part in ["/Subtype /Form", "(Hello)Tj", "/BaseFont /Times-Roman"] {
        assert!(copy.contains(part), "{part} is not in {copy}");
    }
}

#[test]
fn slides_and_the_order_of_pages() {
    let pause = "x X ps: exec %%%%PAUSE\n";
    let text =
        format!("V1000\nH0\ntA\n{pause}tB\np2\ntC\nx X pdf: switchtopage before top\np3\ntD\n");
    let pages = |plan: Plan| {
        let (out, errors) = document(&text, plan);
        assert_eq!(errors, [""; 0]);
        let kids = out
            .split_once("/Kids[")
            .unwrap()
            .1
            .split_once(']')
            .unwrap()
            .0;
        let object = |n: &str| {
            let mark = format!("\n{n} 0 obj\n");
            out.split_once(&mark)
                .unwrap()
                .1
                .split_once("endobj")
                .unwrap()
                .0
                .to_owned()
        };
        let letters = |page: &str| {
            let page = object(page);
            let content = page.split_once("/Contents ").unwrap().1;
            let content = object(content.split(' ').next().unwrap());
            let texts: Vec<_> = content
                .split('(')
                .skip(1)
                .map(|t| t.split_once(')').unwrap().0)
                .collect();
            let shown = |c: &char| texts.concat().contains(*c);
            "ABCD".chars().filter(shown).collect::<String>()
        };
        let first = |line: &str| line.split(' ').next().unwrap().to_owned();
        kids.lines()
            .map(|line| letters(&first(line)))
            .collect::<Vec<_>>()
    };
    assert_eq!(pages(Plan::default()), ["D", "A", "AB", "C"]);
    let whole = Plan {
        whole: true,
        ..Plan::default()
    };
    assert_eq!(pages(whole), ["D", "AB", "C"]);
}
