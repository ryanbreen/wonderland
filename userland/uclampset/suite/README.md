# uclampset cases

The daily options are `-m -M -p -s`. Full coverage adds `-a -R -v -h -V`. See
[uclampset(1)](https://man7.org/linux/man-pages/man1/uclampset.1.html).

The reference is util-linux 2.41.5's uclampset in the pinned Debian image,
whose kernel has no utilization clamps, as Breenix has none. `command` and
`command-verbose` record the refused change, after which the command does not
run. `system` and `system-min` record the missing limits, and `no-process` a
PID that no task has. A Linux host may have clamps, and other hosts have no
such call, so `hosts.tsv` declares those five unsupported where the answer
differs. The rest record the refused arguments.

What uclampset does on a kernel with clamps was observed by running the
reference on one, in a virtual machine. The host tests (`cargo test -p
uclampset`) hold those results over a stand-in kernel, with the usage that a
call with nothing to change prints. It is Wonderland's own text, not the
reference's.
