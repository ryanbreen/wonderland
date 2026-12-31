#!/usr/bin/env python3
"""gpg, gpg-agent, gpg-connect-agent, and gpgconf: ours among Debian's, and Debian's among ours.

    python3 side_by_side.py FOLDER-OF-OURS [SCENE...]

Run this in a container that you can throw away, with Debian's gpg, gpg-agent, gpgconf, and
openssh-client. It goes through its scenes with Debian's four programs, then with each of ours in the
place of Debian's, and then with ours alone, and prints where a transcript differs from the first one.
Messages for a person are left out where a program of ours has words of its own.
"""

import difflib
import os
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

HOME = Path("/tmp/agent-side-by-side")
NAMES = ("gpg", "gpg-agent", "gpg-connect-agent", "gpgconf")
THEIRS = {name: f"/usr/bin/{name}" for name in NAMES}
# It asks nobody: it says the next word of a list, and writes down what for.
PINENTRY = """#!/bin/sh
cd "$(dirname "$0")"
echo OK
twice=
while read -r word rest; do case $word in
    GETPIN)
        read -r first < words; sed -i 1d words; echo "asked${twice:+ twice}" >> asked
        if [ "$first" = no ]; then echo "ERR 83886179 cancelled"; else
        [ -z "$twice" ] || echo "S PIN_REPEATED"; echo "D $first"; echo OK; fi; twice=;;
    SETREPEAT) twice=1; echo OK;;
    CONFIRM) echo confirmed >> asked; echo OK;;
    GETINFO) echo "D 1"; echo OK;;
    *) echo OK;;
esac; done
"""


class Lab:
    def __init__(self, programs):
        self.programs, self.lines, self.names = programs, [], {}
        shutil.rmtree(HOME, ignore_errors=True)
        (HOME / "h").mkdir(parents=True, mode=0o700)
        os.chdir(HOME)
        Path("ask").write_text(PINENTRY)
        Path("ask").chmod(0o755)
        Path("text").write_text("The cat sat on the mat.\n")
        Path("h/gpg-agent.conf").write_text(f"pinentry-program {HOME}/ask\nenable-ssh-support\n")
        Path("h/gpg.conf").write_text(f"agent-program {programs['gpg-agent']}\ntrust-model always\n")
        self.env = {"PATH": "/usr/bin:/bin", "HOME": str(HOME), "GNUPGHOME": str(HOME / "h"), "LC_ALL": "C.UTF-8", "SHELL": "/bin/sh"}

    def name(self, found):
        """Random numbers get a name in the order in which they come."""
        return self.names.setdefault(found[0].upper()[-16:], f"N{len(self.names)}")

    def run(self, *words, answers=(), status=False, shows=True):
        """A command, what it answers, and what a person was asked for it."""
        Path("words").write_text("".join(own + "\n" for own in answers))
        Path("asked").write_text("")
        argv = [self.programs.get(words[0], words[0]), *map(str, words[1:])]
        if words[0] == "gpg":
            argv[1:1] = ["--batch", "--status-fd", "1"]
        if words[0] == "gpg-connect-agent":
            argv[1:1] = ["--agent-program", self.programs["gpg-agent"]]
        started = time.monotonic()
        done = subprocess.run(argv, capture_output=True, env=self.env, timeout=60, stdin=subprocess.DEVNULL)
        if time.monotonic() - started > 5:
            print(f"slow: {' '.join(argv)}: {time.monotonic() - started:.0f} s, {done.stderr.decode(errors='replace')}", file=sys.stderr, flush=True)
        number = re.compile(r"[0-9A-Fa-f]{40}|\b[0-9A-F]{16}\b")
        text = number.sub(self.name, done.stdout.decode(errors="replace"))
        text = re.sub(r"\b1[78]\d{8}\b|\d{4}-\d\d-\d\d", "TIME", text)
        text = re.sub(r"SHA256:\S{43}|AAAA\S{20,}", "KEY", text)
        text = re.sub(r"(SIG_ID|PROGRESS|PINENTRY_LAUNCHED|CACHE_NONCE|PASSWD_NONCE).*", r"\1", text)
        text = "\n".join(own for own in text.splitlines() if "PROGRESS" not in own and "PINENTRY_LAUNCHED" not in own)
        self.lines += ["$ " + number.sub(self.name, " ".join(map(str, words))), *(text.splitlines() if shows else []), f"[{done.returncode}]", *Path("asked").read_text().splitlines()]
        return done.stdout.decode(errors="replace")

    def end(self):
        self.run("gpgconf", "--kill", "gpg-agent")
        self.run("gpg-connect-agent", "--no-autostart", "NOP", "/bye", shows=False)
        rows = sorted(own.name for own in Path("h").iterdir() if own.name.startswith("S."))
        self.lines.append(f"sockets: {rows}")


WORD = "correct horse 1"


def keys(lab):
    """A key is made, used, locked with another word, given away, deleted, and taken back."""
    lab.run("gpg", "--quick-gen-key", "una@example.org", "ed25519", "sign", "never", answers=[WORD])
    prints = [line.split(":")[9] for line in lab.run("gpg", "--with-colons", "-k").splitlines() if line.startswith("fpr")]

    lab.run("gpg", "--quick-add-key", prints[0], "cv25519", "encr", "never", answers=[WORD])
    # Of two keys of one second, either is the newer one.
    lab.run("sleep", 2)
    lab.run("gpg", "--quick-add-key", prints[0], "rsa2048", "encr", "never", answers=[WORD])
    lab.run("gpg-connect-agent", "RELOADAGENT", "/bye")
    lab.run("gpg", "-o", "signed", "-s", "text", answers=["wrong", WORD])
    lab.run("gpg", "-o", "again", "-s", "text")
    lab.run("gpg", "-o", "sealed", "-r", "una@example.org", "-e", "text")
    lab.run("gpg", "-d", "sealed")
    lab.run("gpg", "-o", "worded", "-c", "text", answers=["other horse 2"])
    lab.run("gpg", "-d", "worded")
    lab.run("gpg-connect-agent", "RELOADAGENT", "/bye")
    lab.run("gpg", "-d", "worded", answers=["other horse 2"])
    lab.run("gpg", "-d", "sealed", answers=["no"])
    lab.run("gpg", "--passwd", prints[0], answers=[WORD, "third horse 3"])
    lab.run("gpg-connect-agent", "RELOADAGENT", "/bye")
    lab.run("gpg", "-d", "sealed", answers=["third horse 3"])
    lab.run("gpg", "-o", "secret", "--export-secret-keys", prints[0], answers=["third horse 3"] * 3)
    lab.run("gpg", "--yes", "--delete-secret-keys", prints[0])
    lab.run("gpg", "-K")
    lab.run("gpg", "--import", "secret", answers=["third horse 3"])
    lab.run("gpg-connect-agent", "RELOADAGENT", "/bye")
    lab.run("gpg", "-d", "sealed", answers=["third horse 3"])
    # Whatever program wrote these files, Debian's reads them, and ours.
    for program in {THEIRS["gpg"], OURS["gpg"]}:
        for own in ("signed", "again"):
            done = subprocess.run([program, "--verify", own], env=lab.env, capture_output=True)
            lab.lines.append(f"{own}: {done.returncode}")


def logins(lab):
    """ssh-add and ssh-keygen with the agent."""
    lab.run("gpg-connect-agent", "/bye")
    lab.env["SSH_AUTH_SOCK"] = lab.run("gpgconf", "--list-dirs", "agent-ssh-socket").strip()
    for kind in ("ed25519", "ecdsa", "rsa"):
        subprocess.run(["ssh-keygen", "-q", "-t", kind, "-N", "", "-C", f"my {kind}", "-f", kind], check=True)
        lab.run("ssh-add", kind, answers=[WORD])
    lab.run("ssh-add", "-l")
    for kind in ("ed25519", "ecdsa", "rsa"):
        lab.run("ssh-keygen", "-Y", "sign", "-n", "file", "-f", f"{kind}.pub", "text", answers=[WORD])
        Path("allowed").write_text("una " + Path(f"{kind}.pub").read_text())
        with open("text") as text:
            done = subprocess.run(["ssh-keygen", "-Y", "verify", "-n", "file", "-f", "allowed", "-I", "una", "-s", "text.sig"], stdin=text, capture_output=True)
        lab.lines.append(f"{kind}: {done.returncode}")
        Path("text.sig").unlink(missing_ok=True)
    lab.run("gpg-connect-agent", "KEYINFO --ssh-list", "/bye")
    # Ours forgets the passphrase of this key as well, and the page says so.
    lab.run("ssh-add", "-d", "rsa.pub")
    lab.run("ssh-add", "-l")


def settings(lab):
    """Options are changed, and the agent goes by them."""
    def change(text):
        done = subprocess.run([lab.programs["gpgconf"], "--runtime", "--change-options", "gpg-agent"], input=text.encode(), env=lab.env, capture_output=True)
        lab.lines += [f"change [{done.returncode}]", *(own for own in Path("h/gpg-agent.conf").read_text().splitlines() if own and own[0] != "#")]
    lab.run("gpg-connect-agent", "/bye")
    change("default-cache-ttl:0:1\nallow-preset-passphrase:0:1\n")
    change("max-cache-ttl:0:77\n")
    change("max-cache-ttl:16:\n")
    lab.run("gpg", "--quick-gen-key", "una@example.org", "ed25519", "sign", "never", answers=[WORD])
    lab.run("sleep", 3)
    lab.run("gpg", "-o", "signed", "-s", "text", answers=[WORD])


SCENES = [keys, logins, settings]


def transcript(programs, scene):
    lab = Lab(programs)
    try:
        scene(lab)
    finally:
        lab.end()
    return lab.lines


if __name__ == "__main__":
    OURS = {name: f"{Path(sys.argv[1]).resolve()}/{name}" for name in NAMES}
    mixes = [(f"our {name}", {**THEIRS, name: OURS[name]}) for name in NAMES] + [("ours alone", OURS)]
    bad = 0
    for scene in [own for own in SCENES if own.__name__ in sys.argv[2:] or not sys.argv[2:]]:
        first = transcript(THEIRS, scene)
        for title, programs in mixes:
            rows = list(difflib.unified_diff(first, transcript(programs, scene), "Debian's", title, lineterm="", n=2))
            bad += bool(rows)
            print(f"{scene.__name__}, {title}: {'differs' if rows else 'the same'} ({len(first)} lines)", *rows, sep="\n", flush=True)
    sys.exit(bool(bad))
