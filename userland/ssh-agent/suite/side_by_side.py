#!/usr/bin/env python3
"""ssh-keygen, ssh-agent, ssh-add, ssh, and sshd: ours among Debian's, and Debian's among ours.

    python3 side_by_side.py FOLDER-OF-OURS

Run this as root in a container that you can throw away: it makes an account, keys, servers, and
root's ~/.ssh. It does the same with Debian's five programs, then with each of ours in the place of
Debian's, and then with ours alone, and prints where a transcript differs from the first one. It
needs openssh-client, openssh-server, and https://github.com/ryanbreen/bcrypt-pbkdf in
/usr/local/bin, owned by root.
"""

import difflib
import os
import pty
import re
import select
import shutil
import signal
import socket
import subprocess
import sys
import time
from pathlib import Path

HOME = Path("/work/keys-side-by-side")
SSH = Path("/root/.ssh")
THEIRS = {name: f"/usr/bin/{name}" for name in ("ssh-keygen", "ssh-agent", "ssh-add", "ssh")}
THEIRS["sshd"] = "/usr/sbin/sshd"
PORT = 2299


class Lab:
    def __init__(self, programs):
        self.programs, self.lines = programs, []
        shutil.rmtree(HOME, ignore_errors=True)
        shutil.rmtree(SSH, ignore_errors=True)
        HOME.mkdir(parents=True)
        SSH.mkdir(mode=0o700)
        os.chdir(HOME)
        self.env = {"PATH": "/usr/local/bin:/usr/bin:/bin", "HOME": "/root", "LANG": "C.UTF-8", "SHELL": "/bin/sh"}

    def say(self, words, out, status):
        text = out.decode(errors="replace").replace("\r", "")
        text = re.sub(r"[A-Za-z0-9+/]{43}(?=[ =\n)]|$)", "HASH", text)
        text = re.sub(r"AAAA[A-Za-z0-9+/=]{20,}", "KEY", text)
        text = re.sub(r"(?<=MD5)(:[0-9a-f]{2}){16}", ":HASH", text)
        text = re.sub(r"^\|.{17}\|$", "|ART|", text, flags=re.M)
        self.lines += ["$ " + " ".join(map(str, words)), *text.splitlines(), f"[{status}]"]

    def argv(self, words):
        return [self.programs.get(words[0], words[0]), *map(str, words[1:])]

    def run(self, *words, input=b"", **env):
        """A command without a terminal."""
        done = subprocess.run(self.argv(words), input=input, capture_output=True,
                              env={**self.env, **env}, start_new_session=True, timeout=60)
        self.say(words, done.stdout + done.stderr, done.returncode)
        return done.stdout

    def type(self, *words, keys=()):
        """A command on a terminal, with what is typed after each question."""
        pid, master = pty.fork()
        if pid == 0:
            argv = self.argv(words)
            os.execve(argv[0], argv, self.env)
        out, seen, keys, end = b"", 0, list(keys), time.time() + 30
        while time.time() < end:
            if select.select([master], [], [], 0.1)[0]:
                try:
                    out += os.read(master, 4096)
                except OSError:
                    break
            elif keys and keys[0][0].encode() in out[seen:]:
                seen = len(out)
                os.write(master, keys.pop(0)[1].encode())
        os.close(master)
        if time.time() >= end:
            os.kill(pid, signal.SIGKILL)
        self.say(words, out, os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]))


def sh(*words):
    subprocess.run([str(word) for word in words], check=True, capture_output=True)


FORMS = [("ed25519", (), ""), ("ecdsa", (), ""), ("ecdsa", ("-b", 384), ""), ("ecdsa", ("-b", 521), ""), ("rsa", ("-b", 2048), ""),
         ("rsa", ("-b", 1025), ""), ("ecdsa", ("-m", "PEM"), ""), ("ecdsa", ("-m", "PEM"), "open sesame"),
         ("rsa", ("-b", 2048, "-m", "PEM"), "open sesame"), ("rsa", ("-b", 2048, "-m", "PKCS8"), ""), ("rsa", ("-b", 2048, "-m", "PKCS8"), "open sesame"),
         *(("ed25519", ("-Z", cipher), "open sesame") for cipher in (
             "aes128-ctr", "aes192-ctr", "aes256-ctr", "aes128-cbc", "aes192-cbc", "aes256-cbc", "3des-cbc", "aes128-gcm@openssh.com",
             "aes256-gcm@openssh.com", "chacha20-poly1305@openssh.com"))]


def keys(lab):
    """Each form of a key, read by both programs, whichever made it."""
    for at, (kind, options, secret) in enumerate(FORMS):
        name = f"key{at}"
        lab.run("ssh-keygen", "-t", kind, *options, "-a", 2, "-N", secret, "-C", "a comment", "-f", name)
        want = " ".join(Path(name + ".pub").read_text().split()[:2])
        for program in {THEIRS["ssh-keygen"], OURS["ssh-keygen"]}:
            got = subprocess.run([program, "-y", "-P", secret, "-f", name], capture_output=True, env=lab.env, text=True)
            lab.lines.append(f"the same key: {want == ' '.join(got.stdout.split()[:2])}")
    lab.run("ssh-keygen", "-p", "-P", "open sesame", "-N", "another one", "-f", "key11")
    lab.run("ssh-keygen", "-c", "-P", "another one", "-C", "new", "-f", "key11")
    lab.type("ssh-keygen", "-f", "key0", keys=[("(y/n)?", "n\r")])
    lab.type("ssh-keygen", keys=[("ed25519):", "\r"), ("phrase):", "one1\r"), ("again:", "two2\r"), ("phrase):", "sesame\r"), ("again:", "sesame\r")])
    lab.run("ls", "-l", "--time-style=+", "key0", "key0.pub", SSH)


def agents(lab):
    """What an agent keeps, and on what terms."""
    for name, secret in (("one", "sesame"), ("two", "sesame"), ("three", "other"), ("four", ""), ("ca", "")):
        sh(THEIRS["ssh-keygen"], "-q", "-t", "ed25519", "-N", secret, "-C", name, "-f", name)
    sh(THEIRS["ssh-keygen"], "-q", "-t", "rsa", "-b", 2048, "-m", "PEM", "-N", "", "-C", "five", "-f", "five")
    sh(THEIRS["ssh-keygen"], "-q", "-s", "ca", "-I", "me", "-n", "una", "four.pub")
    ask = HOME / "ask"
    ask.write_text('#!/bin/sh\necho "$SSH_ASKPASS_PROMPT: $1" >> asked\ncat say\n')
    ask.chmod(0o755)
    env = {**lab.env, "SSH_ASKPASS": str(ask), "DISPLAY": ":0"}
    agent = subprocess.Popen([lab.programs["ssh-agent"], "-D", "-a", HOME / "socket"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    lab.env["SSH_AUTH_SOCK"] = str(HOME / "socket")
    while not Path("socket").exists():
        time.sleep(0.02)
    lab.run("stat", "-c", "%a %U", "socket")
    lab.type("ssh-add", "one", "two", "three", keys=[("one: ", "x\r"), ("one: ", "sesame\r"), ("three: ", "x\r"), ("three: ", "\r")])
    lab.run("ssh-add", "four", "five")
    for words in (("-l",), ("-L",), ("-l", "-E", "md5"), ("-T", "four.pub", "four-cert.pub", "five.pub", "one.pub"), ("-d", "four"), ("-T", "four.pub"),
                  ("-t", "1", "four"), ("-k", "five"), ("-d", "nosuch"), ("-t", "x", "four")):
        lab.run("ssh-add", *words)
    time.sleep(1.5)
    lab.run("ssh-add", "-l")
    lab.run("ssh-add", "-d", "-", input=Path("one.pub").read_bytes())
    lab.run("ssh-add", "-q", "-k", "-c", "four")
    for answer in ("yes\n", "no\n"):
        Path("say").write_text(answer)
        lab.run("ssh-add", "-T", "four.pub")
    lab.run("sed", "s/SHA256.*/HASH/", "asked")
    lab.type("ssh-add", "-x", keys=[("password: ", "abc\r"), ("Again: ", "abd\r")])
    lab.type("ssh-add", "-x", keys=[("password: ", "abc\r"), ("Again: ", "abc\r")])
    for words in (("-l",), ("four",), ("-T", "five.pub"), ("-D",)):
        lab.run("ssh-add", *words)
    lab.type("ssh-add", "-X", keys=[("password: ", "abd\r")])
    lab.type("ssh-add", "-X", keys=[("password: ", "abc\r")])
    lab.run("ssh-add", "-l")
    agent.send_signal(signal.SIGUSR1)
    time.sleep(0.2)
    lab.run("ssh-add", "-l")
    agent.terminate()
    lab.lines.append(f"the agent ended with {agent.wait()}, and its socket is there: {Path('socket').exists()}")
    lab.run("ssh-add", "-l")
    lab.run("ssh-agent", "sh", "-c", 'test -S "$SSH_AUTH_SOCK" && stat -c "%a" "${SSH_AUTH_SOCK%/*}"; exit 7')


def sessions(lab):
    """Logins with keys of a file and of an agent, to a server whose keys were made here too."""
    (HOME / "etc/ssh").mkdir(parents=True)
    lab.run("ssh-keygen", "-A", "-f", HOME)
    kinds = [("ed25519", ()), ("ecdsa", ("-b", 521)), ("rsa", ("-b", 2048))]
    for kind, options in kinds:
        lab.run("ssh-keygen", "-q", "-t", kind, *options, "-N", "", "-C", kind, "-f", kind)
    lab.run("ssh-keygen", "-q", "-t", "ed25519", "-N", "sesame", "-C", "sealed", "-f", "sealed")
    for name in ("ca", "certified", "early", "nobody", "distant"):
        lab.run("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", name, "-f", name)
    names = ("-n", "root,una")
    for name, *more in (("certified", *names, "-V", "-1h:+1h", "-O", "force-command=echo by certificate"), ("early", *names, "-V", "+1h:+2h"), ("nobody",),
                        ("distant", *names, "-O", "clear", "-O", "source-address=192.0.2.0/24")):
        lab.run("ssh-keygen", "-q", "-s", "ca", "-I", name, *more, name + ".pub")
    lab.run("ssh-keygen", "-s", "ca", "-I", "web", "-h", "-n", "web.example.com", "-z", "+7", "etc/ssh/ssh_host_ed25519_key.pub", "etc/ssh/ssh_host_rsa_key.pub")
    lab.run("ssh-keygen", "-L", "-f", "distant-cert.pub", TZ="UTC")
    allowed = Path("/home/una/.ssh/authorized_keys")
    allowed.write_text("".join(Path(name + ".pub").read_text() for name in ("ed25519", "ecdsa", "rsa", "sealed")))
    config = ["Port " + str(PORT), "ListenAddress 127.0.0.1", "UsePAM no", "PidFile none", "PasswordAuthentication no", "KbdInteractiveAuthentication no", "PrintMotd no",
              "PrintLastLog no", "PerSourcePenalties no", f"TrustedUserCAKeys {HOME}/ca.pub", "StrictModes yes"]
    config += [f"HostKey {HOME}/etc/ssh/ssh_host_{kind}_key" for kind, _ in kinds]
    config += [f"HostCertificate {HOME}/etc/ssh/ssh_host_ed25519_key-cert.pub"]
    Path("sshd_config").write_text("\n".join(config) + "\n")
    server = subprocess.Popen([lab.programs["sshd"], "-D", "-f", HOME / "sshd_config"], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(200):
            try:
                socket.create_connection(("127.0.0.1", PORT)).close()
                break
            except OSError:
                time.sleep(0.02)
        base = ("-F", "none", "-p", PORT, "-l", "una", "-o", "BatchMode=yes")
        for kind, _ in kinds:
            names = {"ecdsa": "ecdsa-sha2-nistp256", "rsa": "rsa-sha2-512"}
            algorithm = names.get(kind, "ssh-ed25519")
            options = ("-o", f"HostKeyAlgorithms={algorithm}", "-o", "StrictHostKeyChecking=accept-new", "-o", f"UserKnownHostsFile=known-{kind}")
            lab.run("ssh", *base, *options, "-i", kind, "127.0.0.1", "echo in with $USER")
        known = ("-o", "StrictHostKeyChecking=yes", "-o", "UserKnownHostsFile=known-ed25519", "-o", "HostKeyAlgorithms=ssh-ed25519")
        lab.run("ssh-keygen", "-H", "-f", "known-ed25519")
        lab.run("ssh", *base, *known, "-i", "rsa", "127.0.0.1", "echo in")
        script = "ssh-add -q ecdsa certified && ssh-add -l && for i in 1 2; do ssh " + " ".join(map(str, (*base, *known)))
        script += " -v 127.0.0.1 'echo in' 2>&1 | grep -E '^in|Accepted|denied'; ssh-add -q -D; ssh-add -q certified; done"
        for name in ("ssh", "ssh-add"):
            link = HOME / "bin" / name
            link.parent.mkdir(exist_ok=True)
            link.symlink_to(lab.programs[name])
        lab.run("ssh-agent", "sh", "-c", script, PATH=f"{HOME}/bin:/usr/local/bin:/usr/bin:/bin")
        Path("ask").write_text("#!/bin/sh\necho sesame\n")
        Path("ask").chmod(0o755)
        lab.run("ssh", *base[:-2], *known, "-i", "sealed", "127.0.0.1", "echo in", SSH_ASKPASS=str(HOME / "ask"), SSH_ASKPASS_REQUIRE="force")
        for name in ("certified", "early", "nobody", "distant"):
            lab.run("ssh", *base, *known, "-i", name, "127.0.0.1", "echo in")
        Path("known-ca").write_text("@cert-authority *.example.com " + Path("ca.pub").read_text())
        authority = ("-o", "UserKnownHostsFile=known-ca", "-o", "StrictHostKeyChecking=yes", "-i", "rsa")
        for name in ("web", "mail"):
            lab.run("ssh", *base, *authority, "-o", f"HostKeyAlias={name}.example.com", "127.0.0.1", "echo in")
        Path("ask").write_text('#!/bin/sh\ncase "$1" in Add*) echo "$1" >&2; echo yes ;; *) echo sesame ;; esac\n')
        script = "ssh " + " ".join(map(str, (*base[:-2], *known))) + " -i sealed -o AddKeysToAgent={} 127.0.0.1 'echo in' && ssh-add -l; ssh-add -q -D"
        for wish in ("yes", "ask", "1", "'confirm 1m'", "no"):
            lab.run("ssh-agent", "sh", "-c", script.format(wish).replace("&&", "&& sleep 1.1 &&" if wish == "1" else "&&"), PATH=f"{HOME}/bin:/usr/local/bin:/usr/bin:/bin",
                    SSH_ASKPASS=str(HOME / "ask"), SSH_ASKPASS_REQUIRE="force")
        lab.run("ssh-keygen", "-R", f"[127.0.0.1]:{PORT}", "-f", "known-ed25519")
        lab.run("ssh", *base, *known, "-i", "rsa", "127.0.0.1", "echo in")
    finally:
        server.terminate()
        server.wait()


def main():
    subprocess.run(["userdel", "-r", "una"], capture_output=True)
    sh("useradd", "-m", "-s", "/bin/sh", "-p", "*", "una")
    Path("/home/una/.ssh").mkdir(mode=0o700)
    Path("/home/una/.ssh/authorized_keys").touch()
    sh("chown", "-R", "una", "/home/una/.ssh")
    Path("/run/sshd").mkdir(exist_ok=True)
    differs = False
    for scene in (keys, agents, sessions):
        first = None
        for changed in ([], *([name] for name in OURS), list(OURS)):
            lab = Lab({**THEIRS, **{name: OURS[name] for name in changed}})
            scene(lab)
            first = first or lab.lines
            title = f"{scene.__name__} with {', '.join(changed) or 'none'} of ours"
            diff = list(difflib.unified_diff(first, lab.lines, "Debian", title, lineterm="", n=1))
            print("\n".join(diff) or f"{title}: the same, {len(lab.lines)} lines", flush=True)
            differs |= bool(diff)
    sys.exit(differs)


if __name__ == "__main__":
    OURS = {name: str(Path(sys.argv[1]) / name) for name in THEIRS}
    main()
