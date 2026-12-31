<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/sadc.8. Do not edit it by hand. -->

# sadc

Append binary activity samples.

Compared with **sysstat 12.7.5**, the version in Debian 13, in all of its [5 test cases](../../userland/sadc/suite).

## Usage

```
sadc [-DFfL] [-C TEXT] [-S SET] [INTERVAL [COUNT]] [FILE]
```

Write a sample immediately and then every INTERVAL seconds. Omit COUNT to continue until interrupted. With neither number, write a restart marker or, with `-C`, a comment.

Without FILE the binary stream goes to standard output. A dash selects the daily file under `/var/log/sysstat`. A directory selects the daily file there. The short name saDD is reused in a new month. Use `-D` for saYYYYMMDD. Use `-L` to request an exclusive lock and `-f` to flush the file data. `-F` begins a file anew that takes no sample as it is, and removes what is in it.

Each collector locks the file for as long as it takes and writes a sample, and none changes a file that another one has locked. With `-L` a sample is then left out at once and without a message, and a restart marker or a comment is an error. Without `-L` sadc waits for up to 10 seconds. After that it leaves the sample out and says so, and goes on with the next one. For the last sample, a restart marker, or a comment, that is an error. A file on a file system that has no locks takes no sample.

Select extra counters with `-S` and a comma list of DISK, INT, IPV6, POWER, SNMP, and XDISK, which has partitions and file systems too. ALL is every group without partitions and file systems, and XALL is every group. The name of one report, such as `A_DISK` or `A_PWR_TEMP`, as `sadf -H` lists them, selects that report alone, or on other systems than Linux the group that has it. Names such as `A_CPU`, whose counters are always there, select nothing more. An existing file keeps its original selection.

## Format

On Linux a new file has the form of sysstat 12.7.5, with the version of that form in it, so sar and sadf of sysstat and of Wonderland both read it, and either sadc can add to it. A report that the system has nothing for is not in the file.

That form has the counters of Linux and cannot say that a count is not known. So on other systems a file has a form of Wonderland, which its own sar and sadf read. It begins with BUSA, a version, the date, and a selection mask. Lengths delimit each sample and its byte fields.

A file that is there keeps its form, whichever of the two it is. Nothing is added to a file of sysstat that has a report in a form that is not known, nor on another system than Linux, nor to a file of another machine: one with another system or processor type. A machine that got another host name goes on with its file, and sadc says once that the file has the old name.

Which reports a file has is settled by its first sample. A disk or an interface that comes later is added to its report. A report that had nothing at all then, such as that of a sensor that is plugged in later, is in the next file.

The date at the start of a daily file is that of its day, also when the first sample comes just after midnight. The file saDD of another month is begun anew, whatever its form, when it says from which day it is. When it does not, that is an error, and the file stays.

A sample that cannot be written whole, as on a full disk, is taken out again and is an error, so later samples stay readable. Where a file ends within a sample, because the system went down, sadc takes that part away, however long it is, says how long it was, and adds its sample behind the last whole one. A file that ends within its start begins anew. Other damage is an error, and nothing is changed.

## Environment

`SA_DIR` selects the daily log directory in place of `/var/log/sysstat`. `S_TIME_DEF_TIME=UTC` selects UTC for daily names.

## Related

[sar(1)](sar.md), [sadf(1)](sadf.md), [sysstat(5)](sysstat.5.md), [sa1(8)](sa1.md), [sa2(8)](sa2.md)

[Manual page](../../userland/man/pages/man8/sadc.8) · [All commands](README.md)
