<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/iostat.1. Do not edit it by hand. -->

# iostat

Sample processor and device activity.

Compared with **sysstat 12.7.5**, the version in Debian 13, in 3 of its [4 test cases](../../userland/iostat/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: only the processors (`-c`) · FreeBSD: yes · Breenix: yes

> [!NOTE]
> **Limits:** `-G` and `-U` are additions.
>
> `-g` NAME ALL lists the devices in the order that the kernel does.
>
> The name of a device has a ? in place of each control character.

## Usage

```
iostat [OPTION ...] [DEVICE ...] [INTERVAL [COUNT]]
```

The first reading covers time since boot. Later rows use counter changes over the elapsed interval in seconds. Use `-y` to start at the first interval.

With no DEVICE the report has every device that has been used. Name devices to have those alone, or ALL for every one, used or not.

## Options

- **`-c`**, **`-d`**\
  Report processor percentages alone, or devices alone.

- **`-x`**\
  Report reads, writes, discards, and flushes apart, with merged requests, mean latency in milliseconds, mean request size, mean queue length, and utilization.

- **`-s`**\
  Report a few columns that fit in 80. With `-x` they include the latency, the queue, and the utilization.

- **`-k`**, **`-m`**, **`-G`**\
  Show amounts in KiB, MiB, or GiB.

- **`-h`**\
  Scale the amounts and put the device last: the same as `--human` `--pretty`.

- **`--human`**, **`--pretty`**\
  Scale the amounts to what is easy to read, or only put the device last.

- **`--compact`**\
  Put all of the devices in one table with `-x`, reads and writes together.

- **`--dec=0`**, **`--dec=1`**, **`--dec=2`**\
  Choose the number of decimal places.

- **`-p [DEVICE,... | ALL]`**\
  Include the partitions of the named devices, or of all. With ALL, the devices that are named come first. A partition that is an operand itself needs no option.

- **`-g NAME DEVICE ...`**, **`-H`**\
  Add a line that totals the devices that follow. `-g` may be given more than once. `-H` shows only the totals.

- **`-j ID | LABEL | PATH | UUID | TYPE`**\
  Take and print names from that directory of `/dev/disk`.

- **`-N`**\
  Print the names that the device mapper gives.

- **`-o JSON`**\
  Write JSON.

- **`-t`**, **`-U`**\
  Print the time before each report, as a date or as seconds since 1970.

- **`-y`**\
  Leave out the first report, since boot.

- **`-z`**\
  Leave out devices that were idle in the interval.

- **`-f DIR`**, **`+f DIR`**\
  Read the counters from DIR in place of the system's, or in addition to them.

- **`-V`**\
  Print the version.

## Environment

- **`POSIXLY_CORRECT`**\
  Show amounts in blocks of 512 bytes.

- **`S_COLORS`**\
  never or always. Without it only a terminal gets colors.

- **`S_COLORS_SGR`**\
  Codes for the colors, such as `N=34;1:Z=34;22`, with the letters that [sar(1)](sar.md) explains.

- **`S_TIME_FORMAT`**\
  ISO makes dates YYYY-MM-DD, and those of `-t` also have the time zone.

## Where it works

On FreeBSD the disks are those of iostat(8) there, without partitions. FreeBSD does not count merged requests, discards, flushes, or time waiting for a disk, which show as 0. macOS has no disk counters, so there only `-c` works, and the other reports say that they are not supported.

## Related

[mpstat(1)](mpstat.md), [pidstat(1)](pidstat.md), [sar(1)](sar.md)

[Manual page](../../userland/man/pages/man1/iostat.1) · [All commands](README.md)
