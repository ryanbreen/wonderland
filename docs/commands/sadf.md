<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/sadf.1. Do not edit it by hand. -->

# sadf

Export recorded system activity.

Compared with **sysstat 12.7.5**, the version in Debian 13, in 13 of its [19 test cases](../../userland/sadf/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
sadf [-c | -d | -g | -j | -J | -p | -r | -x] [OPTION ...] [INTERVAL [COUNT]]
     [FILE | -DAYS] [-- REPORT ...]
```

Print the samples of an activity file for another program. FILE is a file that sar or sadc wrote, or a folder with daily files. The files of sysstat are readable too, as [sar(1)](sar.md) says. Without it, read today's daily file, or that of the given number of DAYS ago.

After two dashes come the reports and the options of [sar(1)](sar.md) that choose processors, devices, file systems, interfaces, or interrupts. Without them the report is `-u`. For example, `sadf -j -- -r` exports the use of memory.

INTERVAL takes the samples that are at least that many seconds apart, and COUNT is how many of them to print.

## Options

- **`-C`**\
  Include the comments of the file.

- **`-H`**\
  Print what the file says about itself: the program that wrote it, the system, the time, and which reports it has. With `-j` or `-x`, print only what the document says about the file, and no samples. `-d` and `-p` have nothing to say about it, and print the same with `-H` as without.

- **`-O WORD[,WORD ...]`**\
  More about a format. For `-g`:

  - **`autoscale`**\
    Draw the values of a graph on one scale: a value that is far less than the largest is multiplied by 10, 100, or more, and its name says by how much.

  - **`bwcol`**\
    Draw in black, white, and grays.

  - **`customcol`**\
    Draw in the colors of `S_COLORS_PALETTE`.

  - **`height=N`**\
    Make the picture N high.

  - **`oneday`**\
    Make the time axis a whole day.

  - **`packed`**\
    Put the graphs of one report side by side.

  - **`showidle`**\
    Draw the idle time of the processors too.

  - **`showinfo`**\
    Write the date and the host on each graph.

  - **`showtoc`**\
    Begin with a list of the graphs, each a link to it.

  - **`skipempty`**\
    Leave out graphs whose values are all zero.

  For `-r` and `-g`, `debug` adds what may help to find an error. For `-c`, `hz=N` says how many ticks a second the system had that the file is from. Without it, that is the number of ticks of the system that sadf runs on.

- **`-T`**\
  Give times as the local time here, not as UTC.

- **`-t`**\
  Give times as they were where the file was recorded.

- **`-U`**\
  Give times as seconds since 1970. JSON and XML still have dates.

- **`-P LIST`**\
  Report these processors, as in sar.

- **`--dev=LIST`**, **`--fs=LIST`**, **`--iface=LIST`**, **`--int=LIST`**\
  Report only these disks, file systems, interfaces, or interrupts.

- **`-s [TIME]`**, **`-e [TIME]`**\
  Start or end at a time, as in sar. A time of day is in UTC, or with `-T` or `-t` in the time zone that these give.

- **`-V`**, **`--help`**\
  Print the version, or a summary of the options.

## Formats

- **`-p`**\
  A line for each value: the host, the interval, the time, the item or a dash, the name of the value, and the value, with a tab between them. This is the format without an option.

- **`-d`**\
  A heading that begins with #, then a line for each item, with a semicolon between the fields. The reports follow one another. With `-h` each sample is one line that has every report.

- **`-j`**\
  One JSON document with the host and each sample's reports.

- **`-x`**\
  The same as an XML document.

- **`-r`**\
  The counters as the file has them, with the time of each sample. A counter that is there twice has its value of the sample before too. `-O debug` adds the size and the number of the items of each report.

- **`-g`**\
  An SVG picture with a graph for each group of values that go together. Each graph has its title, its values with the least and the most of each, and the times along the bottom. Parts of a whole, such as the use of a processor, are bars, and other values are lines. A line ends where the system started again. `-O` chooses more about the pictures.

- **`-c`**\
  Not a report: a file of an older version of sysstat, written to standard output in the form that sar and sadf read now, as in `sadf -c sa15 > sa15.new`.

- **`-J`**\
  A JSON object on each line for each report of each sample, and for each restart and, with `-C`, each comment, whose type is event. This format is an addition.

## Environment

- **`S_COLORS_PALETTE`**\
  The colors of `-O customcol`, as a list of `KEY=RRGGBB` with colons between. The digits 0 to 9 and the letters A to F are the colors of the values, and G is the grid, H the names in the list of the graphs, I the date and the host, K the background, L the lines of the axes, T the titles, W errors, and X the numbers and times of the axes.

- **`S_TIME_DEF_TIME`**\
  UTC makes the days of the daily files those of UTC.

- **`SA_DIR`**\
  The folder of the daily files, in place of `/var/log/sysstat`.

## Limits

`-l`, which exports to a PCP archive, is refused with an error, as it is by the sadf of Debian. `-H` with `-J` is an error too.

`-c` converts files of sysstat 10.2 to 11.6 on Linux with longs of 8 bytes and this system's order of bytes. The files of 11.7 and later need no conversion, and older files are refused. What a file of Wonderland itself has from Linux is converted too.

The pictures have the graphs, the titles, and the values of the original, and a drawing of our own. Interrupts, serial lines, weighted frequencies, and USB devices have no graph.

`-d` puts the names of the USB report's columns in the order of its values. The original has the maker and the product first in the heading and last in the values.

In JSON and XML the characters of comments and names that have a meaning there are escaped, where the original writes them as they are and the document may not be valid. Bytes that are not UTF-8 become the replacement character. `-d` and `-p` have a ? in place of each control character.

Where a file is damaged or ends within a sample, sadf prints what comes before that, ends the document, and then reports an error. The times in the picture of `-g` are those of the clocks at each moment, also after a change to or from summer time.

## Related

[sar(1)](sar.md), [sysstat(5)](sysstat.5.md), [sa1(8)](sa1.md), [sa2(8)](sa2.md), [sadc(8)](sadc.md)

[Manual page](../../userland/man/pages/man1/sadf.1) · [All commands](README.md)
