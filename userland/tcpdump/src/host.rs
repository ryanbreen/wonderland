//! What this machine says about its interfaces.

/// The name of the interface with this number, from its kernel.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn interface_name(index: u32) -> Option<Vec<u8>> {
    use bu_sys::netcfg::IFREQ;
    const SIOCGIFNAME: u32 = 0x8910;
    let mut request = [0; IFREQ];
    request[16..20].copy_from_slice(&index.to_ne_bytes());
    bu_sys::netcfg::interface(SIOCGIFNAME, &mut request).ok()?;
    let end = request[..16].iter().position(|b| *b == 0)?;
    Some(request[..end].to_vec())
}
/// Only Linux writes captures that have such numbers.
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub fn interface_name(_: u32) -> Option<Vec<u8>> {
    None
}
