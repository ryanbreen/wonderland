# accton cases

The daily forms are `on`, `off`, and a file. Full coverage adds `-h -V`.
See [acct(2)](https://man7.org/linux/man-pages/man2/acct.2.html) and
[acct(5)](https://man7.org/linux/man-pages/man5/acct.5.html). Breenix
serves acct(2) and writes version 3 records through K55.

Every case is written by hand. Turning accounting on or off needs
privilege, and the pinned container runs the reference unprivileged, so it
fails with EPERM, which bcapture does not record. The goldens keep the
reference's wording for that refusal, and the cases run as the
unprivileged variant. `bad-option` is usage text, which bcapture leaves to
be written by hand. The container cannot turn accounting on, so host tests
cover the calls that `on`, `off`, and a file make, and the exit status that
carries the error number.
