//! Filters: from the words of pcap-filter(7) to a program for classic BPF.
mod graph;
mod lex;
mod make;
mod parse;

use crate::{
    bpf::{self, About, Insn},
    links,
};
pub use make::Setting;

/// A filter that is ready to use.
pub struct Filter {
    pub program: Vec<Insn>,
    /// The kernel cannot run it, or it would not see what the filter asks about.
    pub here: bool,
}
impl Filter {
    pub fn takes(&self, packet: &[u8], length: usize) -> bool {
        self.takes_with(packet, length, &About::default())
    }
    pub fn takes_with(&self, packet: &[u8], length: usize, about: &About) -> bool {
        bpf::run(&self.program, packet, length as u32, about) != 0
    }
}

/// Make a filter. `take` is what its program returns for a packet that matches.
pub fn compile(text: &str, setting: &Setting, take: u32, optimize: bool) -> Result<Filter, String> {
    let blank = text.trim_matches([' ', '\t', '\n', '\r']).is_empty();
    if blank {
        return Ok(Filter {
            program: vec![Insn::new(bpf::RET, take)],
            here: false,
        });
    }
    let read = |make| -> Result<_, String> {
        let mut parser = parse::Parser::new(text, make);
        let tree = parser.all()?;
        Ok((parser.make.with_start(tree), parser.make))
    };
    let make = || make::Maker::new(setting);
    let (mut tree, made) = read(make())?;
    if setting.kernel && setting.link == links::ETHERNET && made.tagged {
        // Linux takes the first VLAN tag out of a frame, or it does not.
        let taken = read(make().with_tag(true))?.0;
        let plain = read(make().with_tag(false))?.0;
        let is = make::is_taken;
        tree = is().and(taken).or(is().not().and(plain));
    }
    let mut graph = graph::Graph::new(&tree);
    if optimize {
        graph.optimize();
        if graph.is_empty() {
            return Err("expression rejects all packets".into());
        }
    }
    let program = graph.program(take);
    // The kernel wants neither jumps back nor more than this many instructions, and it reads
    // more than the packet at the places that are less than nothing.
    let hard = |insn: &Insn| match insn.code & 7 {
        bpf::JMP => insn.code & 0xf0 == bpf::JA && insn.k > i32::MAX as u32,
        bpf::LD => insn.code & 0xe0 == bpf::ABS && insn.k > i32::MAX as u32 && insn.k < bpf::SYSTEM,
        _ => false,
    };
    let here = made.whole || program.len() > 4096 || program.iter().any(hard);
    Ok(Filter { program, here })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn takes(link: u16, filter: &str, packet: &[u8]) -> bool {
        let setting = Setting {
            link,
            swapped: false,
            netmask: None,
            live: false,
            kernel: false,
        };
        let found = [true, false].map(|optimize| {
            compile(filter, &setting, 1, optimize)
                .is_ok_and(|filter| filter.takes(packet, packet.len()))
        });
        assert_eq!(found[0], found[1], "{filter}");
        found[0]
    }
    const TCP: [u8; 40] = {
        let mut p = [0; 40];
        (p[0], p[9], p[23]) = (0x45, 6, 80);
        p
    };

    /// The original finds only the longest form of PPP, and no wireless frame with four addresses.
    #[test]
    fn headers_of_every_length_are_passed() {
        for start in [
            &[0xff, 3, 0, 0x21][..],
            &[0xff, 3, 0x21],
            &[0, 0x21],
            &[0x21],
        ] {
            let packet = [start, &TCP].concat();
            assert!(takes(links::PPP, "tcp dst port 80", &packet), "{start:x?}");
            assert!(!takes(links::PPP, "ip6", &packet), "{start:x?}");
        }
        for (first, second, length) in [(8, 0, 24), (0x88, 1, 26), (8, 3, 30), (0x88, 3, 32)] {
            let mut frame = vec![0; length];
            (frame[0], frame[1]) = (first, second);
            let rest = [&[0xaa, 0xaa, 3, 0, 0, 0, 8, 0][..], &TCP].concat();
            let whole = [&frame[..], &rest].concat();
            assert!(takes(links::WIFI, "tcp dst port 80", &whole), "{length}");
            // The flags of radiotap say that zeros fill the header up.
            frame.resize(length.next_multiple_of(4), 0);
            let radio = [&[0, 0, 9, 0, 2, 0, 0, 0, 0x20][..], &frame, &rest].concat();
            assert!(
                takes(links::RADIOTAP, "tcp dst port 80", &radio),
                "{length}"
            );
        }
    }
}
