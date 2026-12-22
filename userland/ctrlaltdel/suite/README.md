# ctrlaltdel cases

The daily forms are `hard` and `soft`. Full coverage adds the report with
no argument and `-h -V`. See
[ctrlaltdel(8)](https://man7.org/linux/man-pages/man8/ctrlaltdel.8.html)
and [reboot(2)](https://man7.org/linux/man-pages/man2/reboot.2.html).
Breenix serves LINUX_REBOOT_CMD_CAD_ON and CAD_OFF through K61 and starts
with `soft`.

`hard`, `soft`, and `ignored-extra` need privilege. The pinned container
runs the reference unprivileged, so it fails with EPERM, which bcapture
does not record; the goldens keep that refusal and run as the
unprivileged variant. The report with no argument reads
/proc/sys/kernel/ctrl-alt-del, whose value depends on the host's kernel
(the container's says `hard`, Breenix's says `soft`), so the suite leaves
it out and the host tests cover both readings and both settings.
