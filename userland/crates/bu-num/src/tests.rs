use super::{Error, Number};
fn n(s: &str) -> Number {
    s.parse().unwrap()
}

#[test]
fn domains_and_zero() {
    assert_eq!(n("1").div(&n("-0.0"), 2), Err(Error::DivisionByZero));
    assert_eq!(n("0").pow(-1, 0), Err(Error::DivisionByZero));
    assert_eq!(n("-1").sqrt(0), Err(Error::NegativeRoot));
    assert_eq!(n("1.5").factors(), Err(Error::NotNatural));
    assert_eq!(n("1.0"), n("1"));
    assert_eq!(n("-.1").div(&n("3"), 0).unwrap().to_string(), "0");
    assert_eq!(n("0.0").pow(0, 4).unwrap(), n("1"));
    assert_eq!(Number::from_bc("ZZ", 36).unwrap(), n("1295"));
    assert_eq!(Number::from_bc("09.9", 8).unwrap(), n("9.8"));
    assert_eq!(Number::from_bc("99.9", 8).unwrap(), n("63.8"));
    assert_eq!(n("1234").bc(10, 4).unwrap(), "12\\\n34");
    assert_eq!(n("1234").bc(10, 0).unwrap(), "1234");
}

#[test]
fn prime_beyond_the_witness_bound() {
    // The Mersenne prime 2^89 - 1.
    let p = n("618970019642690137449562111");
    assert_eq!(p.factors().unwrap(), vec![p]);
}

#[test]
fn division_and_root_bounds() {
    let a = n(&"9876543210".repeat(37));
    let b = n(&"1234567890".repeat(13));
    let q = a.div(&b, 0).unwrap();
    let r = a.rem(&b, 0).unwrap();
    assert!(r >= n("0") && r < b);
    assert_eq!(q.mul(&b, 0).add(&r), a);
    let square = b.mul(&b, 0);
    assert_eq!(square.sqrt(0).unwrap(), b);
    assert_eq!(square.sub(&n("1")).sqrt(0).unwrap(), b.sub(&n("1")));
}

#[test]
fn uneven_products_with_carries() {
    let a = n(&"9".repeat(513));
    let b = n(&"9".repeat(128));
    let expected = n(&format!("{a}{}", "0".repeat(128))).sub(&a);
    assert_eq!(a.mul(&b, 0), expected);
    assert_eq!(b.mul(&a, 0), expected);
}

#[test]
fn limbs_at_their_bounds() {
    // Numbers made of blocks that lead long division to its two corrections of an estimate.
    let blocks = [
        "000000000",
        "999999999",
        "000000001",
        "500000000",
        "499999999",
        "999999998",
    ];
    let mut seed = 1usize;
    let mut number = |size: usize| {
        let mut next = || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7fff_ffff;
            seed >> 16
        };
        n(&(0..size)
            .map(|_| blocks[next() % blocks.len()])
            .collect::<String>())
    };
    for size in 1..400 {
        let (a, b) = (number(size % 7 + 2), number(size % 5 + 1));
        if !b.is_zero() {
            let (q, r) = a.div_rem(&b, 0).unwrap();
            assert!(r < b);
            assert_eq!(q.mul(&b, 0).add(&r), a);
        }
        // (a + b)^2 = a^2 + 2ab + b^2 on both sides of the size where products are split.
        let (a, b) = (number(size / 3 + 1), number(size / 5 + 1));
        let (sum, ab) = (a.add(&b), a.mul(&b, 0));
        let square = sum.mul(&sum, 0);
        assert_eq!(square, a.mul(&a, 0).add(&ab).add(&ab).add(&b.mul(&b, 0)));
        assert_eq!(square.sqrt(0).unwrap(), sum);
        assert_eq!(
            square.rescale(7).to_string().parse::<Number>().unwrap(),
            square
        );
    }
}
