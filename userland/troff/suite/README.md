# troff cases

The daily options are `-T -m`. Full coverage adds `-a -b -c -C -d -E -f -F -i -I -M -n -o -r -R
-U -w -W -z -v -h`. See
[troff(1)](https://manpages.debian.org/trixie/groff-base/troff.1.en.html) and
[groff_out(5)](https://manpages.debian.org/trixie/groff/groff_out.5.en.html).

The cases record the formatter's own output for each device (`text`, `text-pdf`,
`text-terminal`, and so on), and what each option changes in it. What the requests and escapes
do is in nroff's suite and in groff's.

The reference is groff 1.23.0's. They are recorded from the reference, except for the help text,
the usage, the version, and the message about a device that is not there, which names our own.
Those are marked `manual`.

The widths of characters come from the metrics that Adobe published for its fonts.

Limits:

- these requests are taken and change nothing: `backtrace`, `brnl`, `brpnl`, `cp`, `hpf`,
  `hpfa`, `hpfcode`, `pev`, `pm`, `pnr`, `ptr`, `spreadwarn`, and `warnscale`;
- `.sy`, `.pso`, `.pi`, `.open`, and `.opena` need `-U`, as in the reference.
