use super::{vm::Vm, *};

#[test]
fn deep_calls_resume_the_caller() {
    let vm = execute(
        "function f(n){return n<=0?0:1+f(n-1)} BEGIN{answer=f(1000)}",
        Default::default(),
    );
    assert_eq!(vm.get("answer").num(), 1000.);
}

#[test]
fn assignment_order_and_record_separator() {
    let vm = execute(
        r#"BEGIN{
        s="A"; s=s (s="B") s; result=(s=s "!")
        $0="one two"; OFS=":"; $3=++i; OFS="-"; first=$0
        NF=2; second=$0; NF=4; $4="end"; last=$0
    }"#,
        Default::default(),
    );
    assert_eq!(vm.get("result").plain().to_vec(), b"ABB!");
    assert_eq!(vm.get("first").plain().to_vec(), b"one:two:1");
    assert_eq!(vm.get("second").plain().to_vec(), b"one-two");
    assert_eq!(vm.get("last").plain().to_vec(), b"one-two--end");
}

fn execute(source: &str, cfg: cli::Config) -> Vm {
    let mut vm = Vm::new(cfg, &parser::parse(source).unwrap()).unwrap();
    vm.execute().unwrap();
    vm
}

#[test]
fn a_kept_piece_does_not_hold_the_whole_record() {
    let source = r#"{ split($1, a, ":"); f($2) } function f(x) { y = x }"#;
    let mut vm = Vm::new(Default::default(), &parser::parse(source).unwrap()).unwrap();
    let mut record = vec![b'x'; 40];
    record.extend_from_slice(b":x yyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyy ");
    record.resize(1 << 15, b'z');
    vm.input_from(record);
    vm.execute().unwrap();
    let a = vm.get("a").array().unwrap();
    let a = a.borrow();
    let piece = a.get(table::Look::Int(1)).unwrap();
    assert_eq!((piece.held(), piece.bytes().unwrap().len()), (40, 40));
}

#[test]
fn strings_of_waiting_calls_count_toward_the_limit() {
    // Each call keeps a string of its own, as an argument or in a variable.
    for call in ["f(s \"x\")", "f(t = s \"x\")"] {
        let source = format!(
            "function f(s, t) {{ return length(s) < 1100000 ? {call} : 0 }} \
             BEGIN {{ s = sprintf(\"%1000000s\", \"\"); f(s) }}"
        );
        let mut vm = Vm::new(Default::default(), &parser::parse(&source).unwrap()).unwrap();
        let Err(Flow::Fail(e)) = vm.execute() else {
            panic!("{call} has no limit");
        };
        assert!(e.text().contains("memory exhausted"), "{}", e.text());
    }
    // One string that they all share counts about once.
    let vm = execute(
        "function f(s, n) { return n ? 1 + f(s, n - 1) : 0 } \
         BEGIN { s = sprintf(\"%100000s\", \"\"); answer = f(s s, 20000) }",
        Default::default(),
    );
    assert_eq!(vm.get("answer").num(), 20000.);
}

#[test]
fn array_aliases_share_first_insertion() {
    let vm = execute(
        "function put(a,b){a[1]=42; return b[1]} BEGIN{answer=put(x,x)}",
        Default::default(),
    );
    assert_eq!(vm.get("answer").num(), 42.);
}

#[test]
fn forwarded_array_arguments_publish_writes_before_return() {
    let vm = execute(
        r#"function put(b){ b[1]=7; seen=g[1] }
    function pass(x){ put(x) }
    BEGIN{ pass(g); copy=seen; pass(a[i++]); item=a[0][1] }"#,
        Default::default(),
    );
    assert_eq!(vm.get("copy").num(), 7.);
    assert_eq!(vm.get("item").num(), 7.);
    assert_eq!(vm.get("i").num(), 1.);
}

#[test]
fn traditional_field_variables_are_ordinary_scalars() {
    let vm = execute(
        r#"BEGIN { FS=":"; FPAT="[0-9]+"; $0="a:23"; first=$1 }"#,
        cli::Config {
            traditional: true,
            ..Default::default()
        },
    );
    assert_eq!(vm.get("first").plain().to_vec(), b"a");
}

#[test]
fn coprocess_half_close_and_pipe_input() {
    let vm = execute(
        r#"BEGIN {
        cmd="cat"
        print "through" |& cmd
        close(cmd,"to")
        cmd |& getline reply
        close(cmd)
        cmd="printf line"
        cmd | getline line
        close(cmd)
    }"#,
        Default::default(),
    );
    assert_eq!(vm.get("reply").plain().to_vec(), b"through");
    assert_eq!(vm.get("line").plain().to_vec(), b"line");
    assert_eq!(vm.get("NR").num(), 0.);
}

#[test]
fn lost_output_belongs_to_its_file() {
    // Nothing can be written to a descriptor that was opened to be read.
    let file = std::fs::File::open("/dev/null").unwrap();
    let path = format!("/dev/fd/{}", std::os::fd::AsRawFd::as_raw_fd(&file));
    for (name, goes_on) in [("-", false), ("other", false), (&*path, true)] {
        let source = format!(r#"BEGIN {{ PROCINFO["{name}", "NONFATAL"]; print "x" > "{path}" }}"#);
        let mut vm = execute(&source, Default::default());
        assert_eq!(vm.close_all(true).is_ok(), goes_on, "{name}");
    }
    let source = format!(
        r#"BEGIN {{ PROCINFO["NONFATAL"]; f = "{path}"
        print "x" > f; first = close(f); why = ERRNO; print "y" > f; second = close(f) }}"#
    );
    let vm = execute(&source, Default::default());
    assert_eq!(vm.get("first").num(), -1.);
    assert_eq!(vm.get("why").plain().to_vec(), b"Bad file descriptor");
    // It was opened anew, and did not go to standard output.
    assert_eq!(vm.get("second").num(), -1.);
    // Open to be read as well, it is closed last opened first, and the input has no say in the
    // output. The original gives 0 for both.
    let source = format!(
        r#"BEGIN {{ PROCINFO["NONFATAL"]; f = "{path}"
        print "x" > f; getline x < f; input = close(f); output = close(f) }}"#
    );
    let vm = execute(&source, Default::default());
    assert_eq!(vm.get("input").num(), 0.);
    assert_eq!(vm.get("output").num(), -1.);
}

#[test]
fn profile_counts_what_ran() {
    let source = "BEGIN { while (i < 3) if (++i > 1) f(i); else x++\nswitch (i) { case 3: y; break; default: z } }\nfunction f(a) { return a + 1 } /x/\n";
    let cfg = cli::Config {
        source: source.into(),
        profile: Some("-".into()),
        ..Default::default()
    };
    let program = parser::compile(&cfg, false).unwrap();
    let mut vm = Vm::new(cfg, &program).unwrap();
    vm.input_from(b"ax\nb\n".to_vec());
    vm.execute().unwrap();
    let program = parser::compile(&vm.cfg, true).unwrap();
    let text = String::from_utf8(pretty::source(&vm.cfg, &program, Some(&vm.profile()))).unwrap();
    let (_, body) = text.split_once("\n\n").unwrap();
    assert_eq!(
        body,
        "\t# BEGIN rule(s)

\tBEGIN {
     3  \twhile (i < 3) {
     3  \t\tif (++i > 1) { # 2
     2  \t\t\tf(i)
     1  \t\t} else {
     1  \t\t\tx++
\t\t\t}
\t\t}
     1  \tswitch (i) {
     1  \tcase 3:
     1  \t\ty
     1  \t\tbreak
\t\tdefault:
\t\t\tz
\t\t}
\t}

\t# Rule(s)

     2  /x/ { # 1
     1  \tprint
\t}


\t# Functions, listed alphabetically

     2  function f(a)
\t{
     2  \treturn (a + 1)
\t}
"
    );
}
