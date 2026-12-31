//! -Q: -c and -C for some of a port's queues.
use crate::device::run;
use crate::kernel::{cmd, Tool};
use crate::old::{at, call, plain_change, record};
use crate::params::coalesce_request;
use crate::words::{hexadecimal, usage, Reader, Words};
use bu_netcfg::{refuse, Result};

/// The queues that a call can name, and the words of its set of them.
const QUEUES: u32 = 4096;
const SET: usize = QUEUES as usize / 32;
/// The bytes before the queues' own records, and the bytes of each.
const START: usize = 8 + 4 * SET;
const EACH: usize = 92;

/// The settings of a queue. A line of the table is a group, which names each
/// word of the record in its order.
fn lines(one: &[u8], text: &mut String) {
    const GROUPS: [&[(&str, usize)]; 5] = [
        &[
            ("stats-block-usecs", 9),
            ("sample-interval", 22),
            ("pkt-rate-low", 12),
            ("pkt-rate-high", 17),
        ],
        &[("rx-usecs", 1), ("rx-frames", 2), ("rx-usecs-irq", 3), ("rx-frames-irq", 4)],
        &[("tx-usecs", 5), ("tx-frames", 6), ("tx-usecs-irq", 7), ("tx-frames-irq", 8)],
        &[("rx-usecs-low", 13), ("rx-frames-low", 14), ("tx-usecs-low", 15), ("tx-frames-low", 16)],
        &[
            ("rx-usecs-high", 18),
            ("rx-frames-high", 19),
            ("tx-usecs-high", 20),
            ("tx-frames-high", 21),
        ],
    ];
    let n = |word: usize| at(one, 4 * word);
    let on = |word: usize| if n(word) != 0 { "on" } else { "off" };
    text.push_str(&format!("Adaptive RX: {}  TX: {}\n", on(10), on(11)));
    for group in GROUPS {
        for (name, word) in group {
            text.push_str(&format!("{name}: {}\n", n(*word)))
        }
        text.push('\n')
    }
}
/// -Q.
pub fn show(tool: &mut Tool, words: Words) -> Result<()> {
    let (mut set, rest) = match words {
        [b"queue_mask", mask, rest @ ..] => {
            let mask = hexadecimal(mask).filter(|m| m.len() <= SET);
            (mask.ok_or_else(|| refuse("Invalid queue mask\n", 255))?, rest)
        }
        [b"queue_mask"] => return Err(usage("")),
        _ => (vec![], words),
    };
    let Some((what, rest)) = rest.split_first() else {
        return Err(usage(""));
    };
    let change = match *what {
        b"-c" | b"--show-coalesce" => None,
        b"-C" | b"--coalesce" => Some(coalesce_request(&mut Reader::new(&tool.option, rest))?),
        _ => return Err(refuse("The subcommand is not supported yet\n", 161)),
    };
    if set.is_empty() {
        let mut data = record(&[call::CHANNELS], 36);
        run(tool, &mut data, "Cannot get number of queues", 242)?;
        // Receiving, sending, and both.
        let count = at(&data, 20).max(at(&data, 24)).saturating_add(at(&data, 32));
        let count = count.min(QUEUES);
        writeln!(tool.out, "The sub commands will be applied to all {count} queues")?;
        set.resize(SET, 0);
        for q in 0..count as usize {
            set[q / 32] |= 1 << (q % 32)
        }
    }
    set.resize(SET, 0);
    let queues: Vec<_> = (0..QUEUES as usize)
        .filter(|q| set[q / 32] >> (q % 32) & 1 != 0)
        .collect();
    let mut head = vec![call::PER_QUEUE, call::COALESCE];
    head.extend(&set);
    let mut data = record(&head, START + EACH * queues.len());
    run(tool, &mut data, "Cannot get device per queue parameters", 242)?;
    let records = queues.iter().zip(data[START..].chunks_exact_mut(EACH));
    let Some(change) = change else {
        let mut text = String::new();
        for (queue, one) in records {
            text.push_str(&format!("Queue: {queue}\n"));
            lines(one, &mut text)
        }
        return tool.out.write_all(text.as_bytes());
    };
    let mut same = String::new();
    for (queue, one) in records {
        let before = one.to_vec();
        if !plain_change(cmd::COALESCE_SET, &change.attrs, one)? {
            return Err(refuse("a parameter cannot be set for one queue\n", 1));
        }
        if before == one {
            same.push_str(&format!("Queue {queue}, no coalesce parameters changed\n"))
        }
    }
    tool.say(same.as_bytes());
    data[4..8].copy_from_slice(&call::COALESCE_SET.to_ne_bytes());
    run(tool, &mut data, "Cannot set device per queue parameters", 242)
}
