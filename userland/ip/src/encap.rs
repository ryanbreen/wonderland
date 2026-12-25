//! What a route or a next hop puts around a packet: the lightweight tunnels
//! of ip-route(8). Attribute numbers are those of the kernel's uapi headers
//! linux/lwtunnel.h and linux/mpls_iptunnel.h.
use crate::out::Row;
use crate::{Ip, Json};
use bu_netcfg::kernel::Attrs;
use bu_netcfg::Result;

/// Kinds by number, from 1.
const KINDS: [&str; 10] = [
    "mpls",
    "ip",
    "ila",
    "ip6",
    "seg6",
    "bpf",
    "seg6local",
    "rpl",
    "ioam6",
    "xfrm",
];
/// Parts of a GRE header (RFC 2890) that a packet carries.
const FLAGS: [(u16, &str); 3] = [(4, "key"), (1, "csum"), (8, "seq")];

impl Ip<'_> {
    /// `kind` and `data` are the numbers of the two attributes. Only the
    /// settings of mpls, ip, and ip6 print; the others show their kind.
    pub fn route_encap(
        &mut self,
        row: &mut Row,
        attrs: &Attrs,
        kind: u16,
        data: u16,
    ) -> Result<()> {
        let (Some(n), Some(own)) = (attrs.u16(kind), attrs.get(data)) else {
            return Ok(());
        };
        let own = Attrs::parse(own)?;
        let name = match n.checked_sub(1).and_then(|i| KINDS.get(usize::from(i))) {
            Some(name) => name.to_string(),
            None => n.to_string(),
        };
        let mut json = vec![("encap_type", name.as_str().into())];
        row.text(format!(" encap {name} "));
        match name.as_str() {
            "mpls" => {
                let labels: Vec<_> = own
                    .get(1)
                    .unwrap_or_default()
                    .chunks_exact(4)
                    .map(|l| u32::from_be_bytes([l[0], l[1], l[2], l[3]]) >> 12)
                    .map(|l| l.to_string())
                    .collect();
                row.text(format!(" {} ", labels.join("/")));
                json.push(("dst", labels.join("/").into()));
                if let Some(ttl) = own.u8(2) {
                    row.text(format!("ttl {ttl} "));
                    json.push(("ttl", u32::from(ttl).into()))
                }
            }
            "ip" | "ip6" => {
                let id = own.get(1).and_then(|b| b.try_into().ok());
                if let Some(id) = id.map(u64::from_be_bytes) {
                    row.text(format!("id {id} "));
                    json.push(("id", id.into()))
                }
                for (attr, word) in [(3, "src"), (2, "dst")] {
                    if let Some(a) = own.get(attr) {
                        let text = self.address_text(a);
                        row.paint(
                            Self::paint(a),
                            [word.as_bytes(), b" ", &text, b" "].concat(),
                        );
                        json.push((word, text.into()))
                    }
                }
                let words = if name == "ip" {
                    [(4, "ttl"), (5, "tos")]
                } else {
                    [(4, "hoplimit"), (5, "tc")]
                };
                for (attr, word) in words {
                    if let Some(n) = own.u8(attr) {
                        row.text(format!("{word} {n} "));
                        json.push((word, u32::from(n).into()))
                    }
                }
                let bits = own.get(6).and_then(|b| b.try_into().ok());
                let bits = bits.map_or(0, u16::from_be_bytes);
                for (bit, word) in FLAGS {
                    if bits & bit != 0 {
                        row.text(format!("{word} "));
                        json.push((word, true.into()))
                    }
                }
            }
            _ => (),
        }
        row.put("encap", Json::Object(json));
        Ok(())
    }
}
