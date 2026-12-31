# systemctl cases

The reference is Debian's systemctl of systemd 257.13. Its container runs no systemd, so a case
reads a folder (`--root`) or has a wrong command line. The fixture has the same three services
twice: as unit files, which we wrote for the reference, and as Breenix's table in
`etc/breenix/services`. Each program reads its own.

The cases whose names begin with `units-` are for systemd's side. Their fixture is a tree of unit files of
ours without a table of Breenix, so ours reads and links unit files there on every system.
`units-enable-plain` and `units-preset-all` are manual, because ours says the same in other words.

[`systemd-lab`](../../systemd-lab) compares what needs a running systemd.

The cases whose names begin with `names-` are about the names of units: an alias and what goes for the unit behind it,
specifiers in `[Install]`, instances, and a target without a file.

Two more kinds of case are manual: what ours changes in Breenix's list of disabled services, and the
words that Breenix has no use for (`daemon-reexec` and `--user`), which ours refuses.

A wrong value is named in the reference's own words with no `systemctl:` before them, as in
`Failed to parse lines 'x'`. That is the exception to the `cmd: message` convention that
CONTRIBUTING.md allows. The same holds for journalctl, timedatectl, hostnamectl, and localectl.

The cases whose names end in `-unknown` ask the running init of Breenix for a service that is not
there, and `hosts.tsv` leaves them out elsewhere. What they expect is from a Debian that runs
systemd. The service table, the state that init tells, and the forms of times have host tests
(`cargo test -p bu-service`).
