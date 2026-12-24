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
