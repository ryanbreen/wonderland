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
