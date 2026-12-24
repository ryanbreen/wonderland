# ps(1) coverage

The forms used most are `aux`, `-ef`, `-eo` with `--sort`, selection with `-p`
and `-u`, and `--forest`. `-L` reads each task's stat under the process ID.

These are the options and their aliases, by what they do: what to select, what
to show, how to show it, and the fields and formats that need more of the system.

```
a -A -a -d --deselect -e -N T r x
-C -G -g --Group --group p -p --pid --ppid -s --sid t -t --tty U -U -u --User --user
-L -f --format j -j o -o u
c --cols --columns --cumulative --delimiter f --forest h n --no-headers --no-heading S --sort --width -H --headers k --lines --rows w -w
--version -V V --help --info
q -q --quick-pid -F l -l O -O -P s v X -D --date-format e --signames H m -m -T -c -y L -M Z -Z --context
```

`--help` alone, or with a section it does not know, prints what the reference
prints. The sections themselves have the same names and the same options in words
of our own, so the unit tests cover them. `--info` tells the version, the size of
the screen, the user, the terminal, and the size of a page. The reference adds
facts about its own insides.

With `--signames` the reference reads each mask, which is hexadecimal, as a
decimal number, so it names the wrong signals: for HUP and TERM it prints
`HUP,ABRT,FPE,KILL,USR1,SEGV,USR2`. ps here names those that are in the mask.

The label columns (`-M`, `Z`, `-Z`,
`--context`, `label`, and `context`) read `/proc/PID/attr/current`, and the
cgroup and namespace columns read `/proc/PID/cgroup` and `/proc/PID/ns`. Where
the kernel has none of these, they show a hyphen.

Field names, presets and selection rules follow [ps(1)](https://man7.org/linux/man-pages/man1/ps.1.html).
The pinned reference predates `fds` and `environ`. The host fixture checks
those directly. It counts numeric directory entries, including dangling
links. Memory sizes use writable ranges for `size`, smaps counters for
`pss` and `uss`, and stat code bounds for `trs`. `drs` subtracts the code
span from virtual size before conversion to KiB. Breenix currently reports
zero for both bounds, so `trs` is zero and `drs` equals VSZ. Listing multiple tasks reads these files once per selected PID.

A missing value prints `-`. In particular, Breenix reserves the stat slots
for flags, registers, stack address, and wait channel. It lacks autogroup,
container, service manager, NUMA, huge page, OOM, and capability reports, which
have values on Linux. These fields do not count toward coverage. The X preset displays the
available identity, state, terminal, time and command alongside placeholders.

Linux captures use absent targets so the headers, diagnostics and status
stay deterministic. The btest workers supply live IDs and names for the
manual cases. The host fixture fixes the accounting clock and credentials
for sorting, tree structure and byte comparisons.
