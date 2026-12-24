"""Run with the ARM64 Linux binary directory and the B1 capture image as arguments."""
from pathlib import Path
import struct
import subprocess
import sys
import tempfile

binaries = Path(sys.argv[1]).resolve()
image = sys.argv[2]
with tempfile.TemporaryDirectory(dir=binaries) as directory:
    live = Path(directory) / "utmp"
    # Docker allocates pts/0 in a private devpts instance. Include a second
    # terminal so an unfiltered who cannot pass the -m check.
    with live.open("wb") as records:
        # The boot record says that somebody keeps this file.
        records.write(struct.pack("<h2xi32s4s32s256s12xq48x", 2, 0, b"~", b"~~", b"reboot", b"", 1704067200))
        for tty, name in [(b"pts/0", b"longusername12345"), (b"tty91", b"other")]:
            records.write(struct.pack(
                "<h2xi32s4s32s256s12xq48x", 7, 1, tty, b"id", name,
                b"a-very-long-host-name", 1704067200,
            ))
    def rows(*args):
        return subprocess.check_output([
            "docker", "run", "--rm", "--network=none", "-t",
            "-v", f"{binaries}:/commands:ro", "-v", f"{live}:/run/utmp:ro",
            "-e", "LC_ALL=C", "-e", "TZ=UTC", image, "/commands/" + args[0], *args[1:],
        ], text=True).splitlines()

    assert rows("who", "-m") == [
        "longusername12345 pts/0        Jan  1 00:00 (a-very-long-host-name)"
    ]
    heading, session = rows("pinky", "-s", "longusername12345")
    assert heading.endswith("When         Where")
    assert session.startswith("longusername12345 ") and "pts/0" in session
    assert session.endswith("Jan  1 00:00 a-very-long-host-name")
    _, heading, session = rows("w", "longusername12345")
    assert heading == "USER     TTY      FROM             LOGIN@   IDLE   JCPU   PCPU  WHAT"
    assert session.startswith("longuser pts/0    a-very-long-host 01Jan24 ")
    assert session[64:].startswith("/commands/w ")
    short, = rows("w", "-hsfi", "longusername12345")
    assert short.startswith("longuser pts/0     ")
    assert short[26:].startswith("/commands/w ")

    # Without that record the sessions are logind's, and both print the same.
    sessions = Path(directory) / "sessions"
    sessions.mkdir()
    (sessions / "4").write_text(
        "UID=1\nUSER=daemon\nCLASS=user\nTTY=pts/0\nREMOTE=1\nREMOTE_USER=zed\n"
        "REMOTE_HOST=far.example\nLEADER=1\nREALTIME=1704067200000000\n")
    (sessions / "c1").write_text(
        "UID=2\nUSER=bin\nCLASS=greeter\nSEAT=seat0\nTTY=tty1\nLEADER=1\nREALTIME=1704067200000000\n")
    (sessions / "5").write_text(
        "UID=1\nUSER=daemon\nCLASS=manager\nLEADER=1\nREALTIME=1704067200000000\n")
    script = "for c in 'who -u' 'who -bT' 'who -q' users pinky 'w -h'; do $1/$c; done; $1/uptime | grep -o '[0-9]* user'"
    said = [subprocess.check_output([
        "docker", "run", "--rm", "--network=none", "-t", "--tmpfs=/run/systemd/system",
        "-v", f"{binaries}:/commands:ro", "-v", f"{sessions}:/run/systemd/sessions:ro",
        "-e", "LC_ALL=C", "-e", "TZ=UTC", image, "sh", "-c", script, "sh", where,
    ], text=True) for where in ["/usr/bin", "/commands"]]
    assert said[0].replace("sh /usr/bin", "sh /commands") == said[1], said
    assert "daemon   pts/0        Jan  1 00:00   .             1 (zed@far.example)" in said[1]
