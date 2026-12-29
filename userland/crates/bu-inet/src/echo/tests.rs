use super::*;

#[test]
fn an_error_names_the_packet_that_it_quotes() {
    let mut data = vec![0; 8 + 32];
    data[..8].copy_from_slice(&[3, 4, 0, 0, 0, 0, 5, 20]);
    let packet = &mut data[8..];
    // A header with four bytes of options, and UDP's.
    packet[0] = 0x46;
    packet[9] = 17;
    packet[16..20].copy_from_slice(&[192, 0, 2, 1]);
    packet[24..28].copy_from_slice(&[1, 2, 3, 4]);
    let (error, protocol, rest) = quoted(&data, false).unwrap();
    let target = Ipv4Addr::new(192, 0, 2, 1).into();
    assert_eq!((error.target, error.info), (target, 1300));
    assert_eq!((protocol, &rest[..4]), (17, &[1, 2, 3, 4][..]));
    // A packet that was cut off inside its header says nothing.
    assert!(quoted(&data[..8 + 19], false).is_none());
    assert!(quoted(&data, true).is_none());
}
