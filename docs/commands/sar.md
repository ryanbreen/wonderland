<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/sar.1. Do not edit it by hand. -->

# sar

Display current or recorded system activity.

Compared with **sysstat 12.7.5**, the version in Debian 13, in all of its [11 test cases](../../userland/sar/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Usage](#usage) · [Options](#options) · [Reports](#reports) · [Environment](#environment) · [Files of sysstat](#files-of-sysstat) · [Limits](#limits) · [Where it works](#where-it-works) · [Related](#related)

## Usage

```
sar [REPORT ...] [OPTION ...] [-o [FILE]] INTERVAL [COUNT]
sar [REPORT ...] [OPTION ...] [-f [FILE] | -DAYS] [-s [TIME]] [-e [TIME]] [-i SECONDS]
```

With an INTERVAL in seconds, report what the system did in each interval, COUNT times or until it is interrupted, and then the averages. An interrupt also ends with the averages. An INTERVAL of 0 gives one report of the time since boot.

Without an INTERVAL, read the samples of a file. That is today's daily file, the file of `-f`, or the daily file of the given number of DAYS ago.

The heading comes with every interval if a report has several rows or names an item. A report of one row has it once, or once for each screen on a terminal.

## Options

- **`-P LIST`**\
  Report these processors: numbers and ranges such as 0,2-4, the word all for their sum, or ALL.

- **`--dev=LIST`**, **`--fs=LIST`**, **`--iface=LIST`**, **`--int=LIST`**\
  Report only these disks, file systems, interfaces, or interrupts.

- **`-z`**\
  Leave out devices that did nothing.

- **`-h`**\
  The same as `--human` `--pretty`.

- **`--human`**\
  Give sizes a unit, and percentages a percent sign.

- **`-p`**, **`--pretty`**\
  Put the name of an item last on its line.

- **`--dec=0`**, **`--dec=1`**, **`--dec=2`**\
  The number of decimals.

- **`-j SID | ID | LABEL | PATH | UUID | TYPE`**\
  Name disks by a name that stays the same: one of a folder of `/dev/disk`, or SID for the World Wide Name of the hardware.

- **`-x`**\
  Add the lowest and the highest value of each column before the averages.

- **`-t`**\
  Show the times of a file as they were where it was recorded.

- **`-C`**\
  Show the comments that sadc put in the file.

- **`-f [FILE]`**\
  Read FILE, or the daily file of that folder.

- **`-o [FILE]`**\
  Show the samples and also append them to FILE, or to the daily file. The file holds every counter, not only those of the reports. When another collector has locked the file for 10 seconds, a message says that the sample is not added, and the report goes on.

- **`-D`**\
  Name a new daily file saYYYYMMDD rather than saDD.

- **`-s [TIME]`**, **`-e [TIME]`**\
  Start or end at a time of a file, HH:MM, HH:MM:SS, or ten digits for the seconds since 1970. Without a TIME they are 08:00 and 18:00. A time of day is one that the report shows, so with `-t` it is in the time zone of the file.

- **`-i SECONDS`**\
  Use the samples of a file that are at least this far apart.

- **`-V`**, **`--help`**\
  Print the version, or a summary of the options.

## Reports

Without one, the report is `-u`.

- **`-A`**\
  Everything that the system counts, for every processor.

- **`-B`**\
  Paging: KiB read and written, faults, and the pages freed, scanned, and moved.

- **`-b`**\
  Transfers of all disks together.

- **`-d`**\
  Transfers of each disk.

- **`-F [MOUNT]`**\
  Space and files of each file system that has a device, by the device or by the folder where it is mounted. The last lines are a summary, which is the last reading.

- **`-H`**\
  Huge pages.

- **`-I [SUM | ALL]`**\
  Interrupts, for all processors together or in a column for each processor of `-P`.

- **`-m CPU,FAN,FREQ,IN,TEMP,BAT,USB`**\
  Clock speeds, fans, mean clock speeds, voltages, temperatures, batteries, and the USB devices that are connected. ALL is all of them.

- **`-n LIST`**\
  The network, by the keywords DEV and EDEV (interfaces and their errors), NFS and NFSD, SOCK and SOCK6 (sockets in use), IP, ICMP, TCP, UDP, IP6, ICMP6, and UDP6, EIP, EICMP, ETCP, EIP6, and EICMP6 (their errors), FC (Fibre Channel), and SOFT (the packets that each processor handled). ALL is all of them.

- **`-q [CPU,IO,LOAD,MEM,PSI]`**\
  The queue and load averages (LOAD, and without a list), or the time that tasks were held up for a processor, for input and output, or for memory. PSI is those three, and ALL is everything.

- **`-r [ALL]`**\
  Memory, and with ALL how the kernel uses its part.

- **`-S`**\
  Swap space.

- **`-u [ALL]`**\
  Processor time, and with ALL interrupts and guests apart.

- **`-v`**\
  Entries of the kernel's tables of folders, files, inodes, and pseudoterminals.

- **`-W`**\
  Pages swapped in and out.

- **`-w`**\
  Processes created, and context switches.

- **`-y`**\
  Serial lines.

## Environment

- **`S_COLORS`**\
  never or always. Without it only a terminal gets colors.

- **`S_COLORS_SGR`**\
  Codes for the colors, such as `N=34;1:Z=34;22`. C is a comment, I a name, N a number, R a restart, W and M high percentages, X and H the highest, and Z zero.

- **`S_REPEAT_HEADER`**\
  The number of lines after which a report of one row repeats its heading.

- **`S_TIME_FORMAT`**\
  ISO makes the date YYYY-MM-DD.

- **`S_TIME_DEF_TIME`**\
  UTC makes the days of the daily files those of UTC.

- **`SA_DIR`**\
  The folder of the daily files, in place of `/var/log/sysstat`.

## Files of sysstat

A data file that sar or sadc of sysstat 11.7 to 12.7 wrote, as in Debian 13, is read like one of Wonderland. No description of these files is published, and what is known of them comes from files of known systems. All 43 reports of sysstat 12.7.5 are known, and these files are refused with an error:

- those of an older version, which `sadf -c` converts,
- those of a newer version, if the number of their form is not 0x2175, as `sadf -H` prints it,
- those of a system with longs of 4 bytes, and
- those of a system with the other order of bytes.

If a version of sysstat has another form for a report, a warning names that report, and the others are shown.

Such a file has the numbers of the disks and not their names. The names are those that the numbers have on the system that reads the file, or else those of the kernel's fixed numbers, or else as in dev259-0.

On Linux `-o` writes such a file too, and adds to one, as [sadc(8)](sadc.md) says.

## Limits

`--sadc`, which prints where the original finds its collector, is refused: here sar collects by itself. With `-o` the options of sadc `-S` are not needed.

`-s`, `-e`, and `-i` with an INTERVAL are an error. They choose from a file.

`-b` counts the disks that are hardware, which have a device link in `/sys/block`. An array, a logical volume, or a loop device is not counted, because its transfers reach a disk below it. Where a file or a system does not say which disks are hardware, `-b` counts every device but the partitions.

The columns of ICMP and EICMP follow the names in `/proc/net/snmp`. Where the kernel has newer counters among them, the original shows other counters under some names.

A counter that went back shows 0 for the interval, but a disk or an interface whose transfers and amounts both went back was replaced, and counts from zero. So does a processor whose idle time went back to less than the interval. A counter of a disk or an interface that passed the end of its 32 bits goes on from there. In these cases the original can show what was counted since the start of the system as if it were of one interval.

A report whose counters the sample before did not have shows a `-` for what they gained.

A name that a device, a file, or a comment brought has a ? in place of each control character, so that it cannot change the terminal.

Where a file is damaged, or ends within a sample because the disk was full, sar shows what comes before that, and then an error. A sample that does not fit on the disk is taken out again, so that later ones can follow. A table of interrupts that names many more processors than it counts is damage too.

A report that `-o` had nothing for in its first sample is not in the file.

## Where it works

A report that a system has no counters for is an error that names the report. If other reports remain, sar shows those, and `-A` and the keyword ALL leave such reports out. A value that a system does not count is a `-` in its column.

On macOS there are `-u`, `-r`, `-S`, `-q`, and `-F`. macOS does not count buffers, committed, dirty, slab, stack, and page table memory, tasks in the queue's list, or tasks that are blocked.

FreeBSD also has `-B`, `-b`, `-d`, `-W`, `-w`, the sum of `-I`, and DEV and EDEV of `-n`. Of an interface it does not count compressed packets, lost carriers, or the errors of frames and queues, nor does it tell how much of its speed is used. It does not count merged requests, and of `-B` it has only what was read and written.

Breenix has the reports of Linux but `-v`, `-y`, the sensors, batteries, and USB devices of `-m`, and NFS, NFSD, SOCK, SOCK6, FC, and SOFT of `-n`. An older Breenix also lacks the pressure reports of `-q`.

On Linux, `-m`, `-y`, `-n` NFS, `-n` NFSD, `-n` FC, and the pressure reports of `-q` depend on the hardware and on how the kernel was built.

## Related

[iostat(1)](iostat.md), [mpstat(1)](mpstat.md), [pidstat(1)](pidstat.md), [sadf(1)](sadf.md), [sysstat(5)](sysstat.5.md), [sa1(8)](sa1.md), [sa2(8)](sa2.md), [sadc(8)](sadc.md)

[Manual page](../../userland/man/pages/man1/sar.1) · [All commands](README.md)
