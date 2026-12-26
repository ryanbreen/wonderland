The image has no speaker and no console, so its cases end before a tone: a device that is
none, two devices, and one that is not there. What beep does without `-e` depends on the
system and its devices, so no case can hold it: `src/tests.rs` has both answers of a system
without a speaker, and `tests/bell.rs` the terminal's bell on macOS and FreeBSD.

The tones were compared on a Debian 13 machine with Linux 6.12, with a sound device made
through uinput as the speaker, and with its text console. Both programs got the same
command lines, about 100 of them, and wrote the same events there: the pitch, the silence
after each tone, and the last silence. They cover the values of -f, -l, -r, -d, and -D,
several notes with -n, -s and -c with lines, characters, and an empty input, the names of
devices, the variables of sudo, a setuid copy, SIGINT and SIGTERM during a tone and during
a pause, and the other signals that stop or end beep, after which only ours is silent.
beep(1) lists what differs on purpose. `src/tests.rs` holds the numbers as the original
read them, and bu-sys's `console::speaker` the bytes of an event.
