//! Intel SDM vol. 2A, CPUID 0BH (topology) and 04H (deterministic cache).
use crate::machine::{Cache, Machine};
use bu_sys::{
    cpu::cpuid,
    sysinfo::{cpu_affinity, set_cpu_affinity},
};
use std::io;

/// What sysfs of an older Breenix does not say of the topology and the caches. Read it on
/// each CPU in turn. No thread can run on one that is off line, and sched_setaffinity(2)
/// answers EINVAL for it, so it stays unplaced.
pub(super) fn probe(machine: &mut Machine) -> io::Result<()> {
    let mut original = [0; 8];
    cpu_affinity(&mut original)?;
    let result = machine.online().into_iter().try_for_each(|id| {
        let bit = u32::try_from(id)
            .ok()
            .and_then(|id| 1u64.checked_shl(id))
            .ok_or_else(|| io::Error::other("CPU outside affinity mask"))?;
        set_cpu_affinity(&bit.to_ne_bytes())?;
        decode(machine, id);
        Ok(())
    });
    let restore = set_cpu_affinity(&original);
    machine.regroup();
    machine.caches.sort_by(|a, b| a.name.cmp(&b.name));
    result.and(restore)
}

fn decode(machine: &mut Machine, id: usize) {
    let max = cpuid(0, 0).eax;
    if max < 0x0b {
        return;
    }
    let mut smt = 0;
    let mut package = 0;
    let mut apic = 0;
    for index in 0..32 {
        let r = cpuid(0x0b, index);
        if r.ebx & 0xffff == 0 {
            break;
        }
        apic = r.edx;
        match (r.ecx >> 8) & 0xff {
            1 => smt = r.eax & 31,
            2 => package = r.eax & 31,
            _ => (),
        }
    }
    if package == 0 || package < smt {
        return;
    }
    machine.place(
        id,
        ((apic & ((1 << package) - 1)) >> smt).into(),
        (apic >> package).into(),
    );
    machine.unplaced = false;
    for index in 0..32 {
        let r = cpuid(4, index);
        let (suffix, kind) = match r.eax & 31 {
            1 => ("d", "Data"),
            2 => ("i", "Instruction"),
            3 => ("", "Unified"),
            _ => break,
        };
        let level = (r.eax >> 5) & 7;
        let sharing = ((r.eax >> 14) & 0xfff) + 1;
        let instance = (apic / sharing.next_power_of_two()) as usize;
        let line = u64::from((r.ebx & 0xfff) + 1);
        let partitions = u64::from(((r.ebx >> 12) & 0x3ff) + 1);
        let ways = u64::from((r.ebx >> 22) + 1);
        let sets = u64::from(r.ecx) + 1;
        let Some(size) = (line * partitions * ways).checked_mul(sets) else {
            continue;
        };
        let name = format!("L{level}{suffix}");
        match machine
            .caches
            .iter_mut()
            .find(|c| c.name == name && c.id == instance)
        {
            Some(cache) => cache.shared.push(id),
            None => machine.caches.push(Cache {
                name,
                id: instance,
                level: level as usize,
                kind: kind.into(),
                size,
                ways: Some(ways),
                sets: Some(sets),
                line: Some(line),
                partitions: Some(partitions),
                shared: vec![id],
                ..Cache::default()
            }),
        }
    }
}
