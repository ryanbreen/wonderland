The reference is e2fsprogs 1.47.2's chattr in the pinned Debian image, on
the capture container's tmpfs, which keeps few flags: the cases set and
clear d and A, and record the reference's refusals of i and of a version
number.
The `=` mode's kept flags and the verbose line are covered by host tests
(`cargo test -p chattr`).

Four cases are manual. `immutable` is the reference's own output, which
bcapture would take for a sandbox refusal: setting i needs
CAP_LINUX_IMMUTABLE, which the container drops. `bad-flag`, `no-file`, and
`bad-project` keep the reference's diagnostic line and add this command's
own usage text.

macOS maps only d, i, and a to st_flags, and its i would leave the replay
root undeletable, so `immutable`, `quiet`, and `no-atime` are declared
unsupported there. Breenix keeps i, a, and d, with root for i and a
(need K35); its refusals of the other letters land as the kernel answers.
