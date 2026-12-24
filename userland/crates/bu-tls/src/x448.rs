//! X448 (RFC 7748 section 5), with the arithmetic of the other curves.
use super::num::{Field, Num};

static FIELD: Field<7> = Field::new(Num::hex(
    "fffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
));

/// The shared coordinate, which is zero for a point of a small order.
pub(super) fn x448(scalar: &[u8; 56], point: &[u8; 56]) -> [u8; 56] {
    let f = &FIELD;
    let mut k = *scalar;
    k[0] &= 252;
    k[55] |= 128;
    k.reverse();
    let mut u = *point;
    u.reverse();
    // A coordinate can be above the modulus, and then counts modulo that.
    let start = f.encode(Num::read(&u).reduce(0, f.m));
    let (mut x2, mut z2, mut x3, mut z3) = (f.one(), Num::ZERO, start, f.one());
    let mut swap = 0;
    let factor = f.encode(Num::hex("98a9"));
    for bit in Num::<7>::read(&k).bits() {
        swap ^= bit;
        (x2, x3) = (x2.select(x3, swap), x3.select(x2, swap));
        (z2, z3) = (z2.select(z3, swap), z3.select(z2, swap));
        swap = bit;
        let (a, b) = (f.add(x2, z2), f.sub(x2, z2));
        let (aa, bb) = (f.square(a), f.square(b));
        let e = f.sub(aa, bb);
        let (da, cb) = (f.mul(f.sub(x3, z3), a), f.mul(f.add(x3, z3), b));
        x3 = f.square(f.add(da, cb));
        z3 = f.mul(start, f.square(f.sub(da, cb)));
        x2 = f.mul(aa, bb);
        z2 = f.mul(e, f.add(aa, f.mul(factor, e)));
    }
    x2 = x2.select(x3, swap);
    z2 = z2.select(z3, swap);
    let mut out = [0; 56];
    f.decode(f.mul(x2, f.inverse(z2))).write(&mut out);
    out.reverse();
    out
}
/// The public half, for the base point 5.
pub(super) fn base(scalar: &[u8; 56]) -> [u8; 56] {
    let mut point = [0; 56];
    point[0] = 5;
    x448(scalar, &point)
}

#[test]
fn examples_of_rfc_7748() {
    let hex = |s: &str| -> [u8; 56] {
        std::array::from_fn(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
    };
    // Section 5.2.
    assert_eq!(
        x448(
            &hex("3d262fddf9ec8e88495266fea19a34d28882acef045104d0d1aae121700a779c984c24f8cdd78fbff44943eba368f54b29259a4f1c600ad3"),
            &hex("06fce640fa3487bfda5f6cf2d5263f8aad88334cbd07437f020f08f9814dc031ddbdc38c19c6da2583fa5429db94ada18aa7a7fb4ef8a086"),
        ),
        hex("ce3e4ff95a60dc6697da1db1d85e6afbdf79b50a2412d7546d5f239fe14fbaadeb445fc66a01b0779d98223961111e21766282f73dd96b6f")
    );
    // Section 6.2.
    let own = hex("9a8f4925d1519f5775cf46b04b5800d4ee9ee8bae8bc5565d498c28dd9c9baf574a9419744897391006382a6f127ab1d9ac2d8c0a598726b");
    let peer = hex("3eb7a829b0cd20f5bcfc0b599b6feccf6da4627107bdb0d4f345b43027d8b972fc3e34fb4232a13ca706dcb57aec3dae07bdc1c67bf33609");
    assert_eq!(base(&own), hex("9b08f7cc31b7e3e67d22d5aea121074a273bd2b83de09c63faa73d2c22c5d9bbc836647241d953d40c5b12da88120d53177f80e532c41fa0"));
    assert_eq!(x448(&own, &peer), hex("07fff4181ac6cc95ec1c16a94a0f74d12da232ce40a77552281d282bb60c0b56fd2464c335543936521c24403085d59a449a5037514a879d"));
    assert_eq!(x448(&own, &[0; 56]), [0; 56]);
}
