# systemctl cases

The reference is Debian's systemctl of systemd 257.13. Its container runs no systemd, so a case
reads a folder (`--root`) or has a wrong command line. The fixture has the same three services
twice: as unit files, which we wrote for the reference, and as Breenix's table in
`etc/breenix/services`. Each program reads its own.

Two kinds of case are manual: what ours changes in Breenix's list of disabled services, and the
words that Breenix has no use for (`mask`, `edit`, and `--user`), which ours refuses.

A wrong value is named in the reference's own words with no `systemctl:` before them, as in
`Failed to parse lines 'x'`. That is the exception to the `cmd: message` convention that
CONTRIBUTING.md allows. The same holds for journalctl, timedatectl, hostnamectl, and localectl.

The cases whose names end in `-unknown` ask the running init of Breenix for a service that is not
there, and `hosts.tsv` leaves them out elsewhere. What they expect is from a Debian that runs
systemd. The service table, the state that init tells, and the forms of times have host tests
(`cargo test -p bu-service`).
