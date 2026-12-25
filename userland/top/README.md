# top

The command follows [top(1)](https://man7.org/linux/man-pages/man1/top.1.html).
[Our manual page](../man/pages/man1/top.1) has the options, keys, fields, and settings, and says where they differ from
the reference. The monitor uses the primary terminal, so the most recent frame stays in view after q.

Prompts, messages, labels, and rows have the words of the reference, because people and scripts know them. The guides
(the help, the field and color screens, the rows above an inspected file, and `-h`) are in our own words.

## Settings

W writes the form that top(1) section 6c describes and the reference writes, and either program reads the other's file.
The capture `settings` compares the file that the same keys give, and `settings-kept` one with every kind of line that is
read and written again. The captures name their folder through `/proc/self/cwd`, because the settings of the reference are
only below an absolute path. So they run on Linux and Breenix alone.

## Numbers

The first sample is of about 200 ms, as a comparison with the reference showed. CPU ticks use USER_HZ and memory uses
proc_meminfo(5) units. RES comes from VmRSS of proc_pid_status(5), since the count in proc_pid_stat(5) is kept in
batches for each processor. DATA uses statm page counts. The optional smaps read supplies RSS, PSS, USS, and the file,
private anonymous, and shared anonymous portions of RSS and PSS. Breenix reports Anonymous per mapping. A mixed mapping
without a proportional breakdown contributes no guessed split.

The keys ! and 5 need topology records. The x86 reader uses APIC IDs and the CPUID SMT shift because Breenix reports
logical indices as core IDs. Breenix writes 0 for iowait, irq, softirq, steal, Flags, and Swap, and has no WCHAN, CGROUPS,
CGNAME, OOMa, OOMs, LXC, AGID, AGNI, NU, LOGID, or namespace inodes. Those columns show a hyphen, or -1 for AGID, NU, and
LOGID.

## Snapshot input

For offline inspection set `TOP_SNAPSHOTS` to a directory containing
numbered filesystem roots. Each contains proc and optionally etc/passwd and
etc/group. Root 0 supplies the baseline, root 1 the first frame, and so on.
Use -n to stop at the last available frame. The clock uses btime plus uptime.
For -p0, make 0/proc/self a relative link to the recorded PID. Signal and
priority actions cannot affect live tasks during replay.

The batch golden is the unchanged output of bcapture --linux. The capture
fixture reconstructs the displayed measurements as proc records, including
page counts and CPU deltas. A fresh live capture will have different values
and needs a matching fixture. The independent workers fixture puts recent
CPU activity and the largest resident set on different tasks, with a FIFO
priority, a long name, and unequal thread counts. Its terminal cases use the
runner's 80-column window with a stale COLUMNS value, and `geometry` takes the
width of a batch from COLUMNS. The expected terminal bytes follow the bu-screen
protocol and include the final carriage return.

In `workers`, PID 7 starts after the baseline and earns 15 of the next
60 ticks (25.0%). PID 9 keeps its 20 lifetime ticks (0.0% this interval).
`geometry` sorts PID 9 first by nTH and checks that rt, 12.0g, 2.3g, and
1.0g fit before the state and CPU columns. `nlwp` checks the rejected
spelling. `no-tty` supplies TERM without a terminal to reach the tty check.

`broken-pipe` reads the first five bytes of `top -b -d0 -p0 -o nMin`,
then closes the pipe. The prefix and empty stderr come from the same
Linux image as `no-tty`, with -n1 added for capture. A direct pipe
comparison with the reference established its status of 0. The case
is manual because bcapture --linux cannot close the reader after a prefix.
