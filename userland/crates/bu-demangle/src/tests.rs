use super::{demangle, Options};

#[test]
fn local_entities_and_member_functions() {
    for (input, expected) in [
        ("_ZZ4mainE1x", "main::x"),
        ("_ZGVZ4mainE1x", "guard variable for main::x"),
        ("_ZZ4mainENKUlvE_clEv", "main::{lambda()#1}::operator()() const"),
        ("_ZN12_GLOBAL__N_13fooEv", "(anonymous namespace)::foo()"),
        ("_ZThn8_N1D1fEv", "non-virtual thunk to D::f()"),
        ("_Z1fM1AKFvvE", "f(void (A::*)() const)"),
        ("_ZStlsISt11char_traitsIcEERSt13basic_ostreamIcT_ES5_PKc",
         "std::basic_ostream<char, std::char_traits<char> >& std::operator<< <std::char_traits<char> >(std::basic_ostream<char, std::char_traits<char> >&, char const*)"),
    ] {
        assert_eq!(demangle(input.as_bytes(), true), expected.as_bytes(), "{input}");
    }
}

#[test]
fn template_substitutions_and_qualifiers() {
    assert_eq!(
        demangle(b"_ZNK3BoxIiE3getERKS0_", true),
        b"Box<int>::get(Box<int> const&) const"
    );
    assert_eq!(demangle(b"_Z3runIiEvT_", true), b"void run<int>(int)");
    assert_eq!(
        demangle(b"_Z2idRKiS0_", true),
        b"id(int const&, int const&)"
    );
}

#[test]
fn source_name_length_counts_bytes() {
    assert_eq!(demangle(b"_Z1\xff", true), b"\xff");
}

#[test]
fn invalid_names_are_preserved() {
    for name in [
        b"_Z1fS0_".as_slice(),
        b"_Z99999999999999999999999999999",
        b"_ZN3fooEv,",
    ] {
        assert_eq!(demangle(name, true), name);
    }
}

#[test]
fn packs_results_and_expressions() {
    for (input, expected) in [
        ("_Z3fooIJidEEvDpT_", "void foo<int, double>(int, double)"),
        ("_Z3fooIiJEEvT_DpT0_", "void foo<int>(int)"),
        (
            "_Z1fIiEDTcl3barfp_EET_",
            "decltype (bar({parm#1})) f<int>(int)",
        ),
        // The scope is a word, not a type, so `S2_` is the first argument.
        (
            "_Z1fIiENSt9enable_ifIXsr3stdE11is_signed_vIT_EES1_E4typeES1_",
            "std::enable_if<std::is_signed_v<int>, int>::type f<int>(int)",
        ),
        (
            "_Z2f7IKiEvM1QFPFvT_EcERKS2_",
            "void f7<int const>(void (* (Q::*)(char))(int const), int const&)",
        ),
        (
            "_Z2f6I1QEvMS0_KDoFT_iE",
            "void f6<Q>(Q (Q::*)(int) noexcept const)",
        ),
        (
            "_Z2f5I1QEvT_Qsr3FooIS1_E5value",
            "void f5<Q>(Q) requires Foo<Q>::value",
        ),
        ("_Z1fIiERFvvEv", "void (&f<int>())()"),
        // No space follows an empty pack.
        ("_Z1f1AI1BIiEJEE", "f(A<B<int>>)"),
    ] {
        assert_eq!(
            demangle(input.as_bytes(), true),
            expected.as_bytes(),
            "{input}"
        );
    }
}

#[test]
fn both_formats_of_rust() {
    for (input, full, brief) in [
        (
            "_ZN4core3fmt9Formatter3pad17h0123456789abcdefE",
            "core::fmt::Formatter::pad::h0123456789abcdef",
            "core::fmt::Formatter::pad",
        ),
        (
            "_RNvMs1_Cs5jJU2pSapiy_1cINtB5_2BoKb1_Kln5_Ko7_E4showB5_",
            "<c[3df255716524fd54]::Bo<true: bool, -5: i32, 7: u128>>::show",
            "<c::Bo<true, -5, 7>>::show",
        ),
        (
            "_RNvMs0_Cs5jJU2pSapiy_1cINtB5_2ChKce9_E4showB5_",
            "<c[3df255716524fd54]::Ch<'\\u{e9}': char>>::show",
            "<c::Ch<'\\u{e9}'>>::show",
        ),
    ] {
        assert_eq!(demangle(input.as_bytes(), true), full.as_bytes(), "{input}");
        let options = Options {
            verbose: false,
            ..Options::default()
        };
        assert_eq!(
            options.decode(input.as_bytes()),
            brief.as_bytes(),
            "{input}"
        );
    }
}

/// Damaged names end, in bounded time and space.
#[test]
fn damaged_names_end() {
    let names = [
        "_ZN4llvm4yaml7yamlizeI1VEENSt9enable_ifIXsr16has_ScalarTraitsIT_EE5valueEvE4typeERNS0_2IOERS4_b",
        "_ZZNK3lamMUliT_E_clIiEEDaiS_ENKUlDpT_E_clIJiiEEEDaS3_",
        "_Z1fIJidEEDTcl3barspfp_EEDpT_",
        "_RINvMsi_NtCsfZhQezLe05Y_9hashbrown3rawINtB6_12RawIterRangeTReEE4nextKb0_ECs5jJU2pSapiy_1c",
        "_Z1fPFRA3_cM1AFPFviEcEE",
        "_ZStlsISt11char_traitsIcEERSt13basic_ostreamIcT_ES5_PKc",
    ];
    let options = Options {
        types: true,
        extended: true,
        ..Options::default()
    };
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut random = |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 16) as usize % below
    };
    for _ in 0..60_000 {
        let mut name = names[random(names.len())].as_bytes().to_vec();
        for _ in 0..1 + random(4) {
            let (at, from) = (random(name.len()), random(name.len()));
            match random(4) {
                0 => name[at] = name[from],
                1 => name[at] = b"_ISTEJDpN0123456789Xsrcl"[random(24)],
                2 => name.truncate(at.max(2)),
                _ => {
                    let part = name[at.min(from)..at.max(from)].to_vec();
                    name.splice(at..at, part);
                }
            }
        }
        let start = std::time::Instant::now();
        let out = options.decode(&name);
        assert!(out.len() < 1 << 24, "{}", name.escape_ascii());
        assert!(start.elapsed().as_secs() < 5, "{}", name.escape_ascii());
    }
}
