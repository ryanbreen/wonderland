//! The multicast groups that an interface listens to.
use super::*;
use std::net::{IpAddr, Ipv4Addr};

pub fn print(n: &Net, inet: bool, inet6: bool, names: &Names, w: &mut dyn Write) -> Result<()> {
    writeln!(
        w,
        "IPv6/IPv4 Group Memberships\n\
         Interface       RefCnt Group\n\
         --------------- ------ ---------------------"
    )?;
    let mut row = |dev: &[u8], users: u64, group: IpAddr| -> Result<()> {
        padded(w, dev, 15)?;
        write!(w, " {users:<6} ")?;
        w.write_all(&names.show(group))?;
        w.write_all(b"\n")
    };
    if inet {
        let data = match n.table("igmp") {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                w.flush()?;
                return Err(unsupported("AF INET (igmp)"));
            }
            data => data?,
        };
        let mut dev = vec![];
        // An interface has a line, and each of its groups one below that
        // begins with a space.
        for line in data.split(|&b| b == b'\n').skip(1) {
            let mut f = fields(line);
            let Some(first) = f.next() else { continue };
            if !line[0].is_ascii_whitespace() {
                let name = f.next().ok_or_else(invalid)?;
                dev = name.strip_suffix(b":").unwrap_or(name).to_vec();
                continue;
            }
            let group = Ipv4Addr::from(hex(first)?.to_ne_bytes());
            row(&dev, num(f.next().ok_or_else(invalid)?)?, group.into())?;
        }
    }
    if inet6 {
        for line in lines(&match n.table("igmp6") {
            Err(e) if e.kind() == io::ErrorKind::NotFound => vec![],
            data => data?,
        }) {
            let f: Vec<_> = fields(line).take(4).collect();
            let [_, dev, group, users] = f[..] else {
                return Err(invalid());
            };
            row(dev, num(users)?, ipv6(group)?.into())?;
        }
    }
    Ok(())
}
