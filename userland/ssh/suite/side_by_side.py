#!/usr/bin/env python3
"""Run one ssh through whole sessions, and print what a user of it sees.

    python3 side_by_side.py SSH [SSHD] [SCENE ...] > transcript

This runs by hand, as root, in a container that is used for nothing else, with Debian's
openssh-server, openssh-client, passwd, and rsync: it makes two accounts, their keys, a server on port
2222 of the loopback interface, and an agent, all of which are for the tests alone. Run it once
with /usr/bin/ssh and once with ours, and compare the two transcripts: they are to be the same.
SSHD is the server, which is Debian's unless it is given.

Fingerprints, ports that the system chooses, and names of temporary files are left out of a
transcript, because they differ from run to run.
"""
import os
import pty
import re
import select
import shutil
import signal
import socket
import struct
import subprocess
import sys
import termios
import threading
import time
import fcntl
from pathlib import Path

HOME = Path("/tmp/side")
PORT = 2222
KEYS = HOME / "keys"
SCENES = []


def scene(function):
    SCENES.append(function)
    return function


def sh(*words, **more):
    return subprocess.run([str(w) for w in words], check=True, capture_output=True, **more).stdout


class Lab:
    def __init__(self, ssh, sshd):
        self.ssh, self.sshd = ssh, sshd
        self.servers = []
        self.setup()

    def setup(self):
        shutil.rmtree(HOME, ignore_errors=True)
        KEYS.mkdir(parents=True)
        for user in ("una", "ben"):
            subprocess.run(["userdel", "-r", user], capture_output=True)
            sh("useradd", "-m", "-s", "/bin/bash", user)
        subprocess.run(["chpasswd"], input=b"una:una-pw\nben:ben-pw\n", check=True)
        for kind, bits in (("ed25519", 0), ("ecdsa", 256), ("rsa", 2048)):
            size = ["-b", bits] if bits else []
            sh("ssh-keygen", "-q", "-t", kind, *size, "-N", "", "-C", kind, "-f", KEYS / f"host_{kind}")
            sh("ssh-keygen", "-q", "-t", kind, *size, "-N", "", "-C", f"u-{kind}", "-f", KEYS / kind)
        sh("ssh-keygen", "-q", "-t", "ecdsa", "-b", 384, "-N", "", "-C", "p384", "-f", KEYS / "p384")
        sh("ssh-keygen", "-q", "-t", "ecdsa", "-b", 521, "-N", "", "-C", "p521", "-f", KEYS / "p521")
        sh("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "other", "-f", KEYS / "other")
        sh("ssh-keygen", "-q", "-t", "rsa", "-b", 2048, "-m", "PEM", "-N", "open sesame", "-C", "locked", "-f", KEYS / "locked")
        for kind, cipher in (("ed25519", "aes256-ctr"), ("rsa", "aes256-gcm@openssh.com")):
            sh("ssh-keygen", "-q", "-t", kind, "-Z", cipher, "-N", "open sesame", "-C", "sealed", "-f", KEYS / f"sealed_{kind}")
        sh("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "ca", "-f", KEYS / "ca")
        sh("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "certified", "-f", KEYS / "certified")
        sh("ssh-keygen", "-q", "-s", KEYS / "ca", "-I", "una", "-n", "una", KEYS / "certified.pub")
        sh("ssh-keygen", "-q", "-s", KEYS / "ca", "-h", "-I", "host", "-n", "certhost", KEYS / "host_ed25519.pub")
        lets = [(KEYS / f"{k}.pub").read_text() for k in ("ed25519", "ecdsa", "rsa", "p384", "p521", "locked", "sealed_ed25519", "sealed_rsa")]
        for user in ("una", "ben"):
            home = Path("/home") / user / ".ssh"
            home.mkdir(mode=0o700)
            (home / "authorized_keys").write_text("".join(lets))
            sh("chown", "-R", user, home)
        self.serve(PORT)
        self.fresh()

    def serve(self, port, *lines, keys=("ed25519", "ecdsa", "rsa")):
        """Start a server with more lines ahead of the usual ones."""
        Path("/run/sshd").mkdir(exist_ok=True)
        config = HOME / f"sshd_{port}"
        text = [*lines, f"Port {port}", "ListenAddress 127.0.0.1", "ListenAddress ::1", "UsePAM no",
                "PidFile none", "PasswordAuthentication yes", f"TrustedUserCAKeys {KEYS}/ca.pub",
                "AcceptEnv LANG X_*", "Subsystem sftp internal-sftp", "PerSourcePenalties no",
                "PrintMotd no", "PrintLastLog no", "MaxStartups 100", "LogLevel VERBOSE"]
        text += [f"HostKey {KEYS}/host_{kind}" for kind in keys]
        config.write_text("\n".join(text) + "\n")
        log = open(HOME / f"log_{port}", "wb")
        server = subprocess.Popen([self.sshd, "-D", "-e", "-f", str(config)], stderr=log, stdin=subprocess.DEVNULL, stdout=log)
        self.servers.append(server)
        for _ in range(200):
            try:
                socket.create_connection(("127.0.0.1", port)).close()
                return server
            except OSError:
                time.sleep(0.02)
        raise SystemExit(f"no server on {port}: " + (HOME / f"log_{port}").read_text())

    def fresh(self):
        """A user with an empty home. root's own would be read from the accounts, so it is there."""
        self.home = Path("/root/.ssh")
        shutil.rmtree(self.home, ignore_errors=True)
        self.home.mkdir(mode=0o700)
        self.known = self.home / "known_hosts"
        self.trust("127.0.0.1")

    def trust(self, *names, kind="ed25519", port=PORT, key=None):
        key = key or (KEYS / f"host_{kind}.pub").read_text().rsplit(" ", 1)[0]
        with open(self.known, "a") as out:
            for name in names:
                out.write(f"[{name}]:{port} {key}\n")

    def words(self, words):
        return [self.ssh, *[str(w) for w in words]]

    def show(self, words, status, out, err=None):
        print("$ ssh", " ".join(clean(str(w)) for w in words))
        for mark, text in (("", out), ("! ", err)):
            if text:
                for line in clean(text.decode(errors="backslashreplace")).split("\n"):
                    print("  " + mark + line.replace("\r", "\\r").replace("\x1b", "\\e"))
        print(f"  = {status}")

    def run(self, *words, input=b"", env=None, limit=30, quiet=False):
        env = {"PATH": os.environ["PATH"], "HOME": "/root", "USER": "root", **(env or {})}
        try:
            # Without a terminal at all, so that nothing can be asked.
            done = subprocess.run(self.words(words), input=input, env=env, capture_output=True, timeout=limit, start_new_session=True)
            status, out, err = done.returncode, done.stdout, done.stderr
        except subprocess.TimeoutExpired as late:
            status, out, err = "too late", late.stdout, late.stderr
        if not quiet:
            self.show(words, status, out, err)
        return status, out, err

    def share(self, *words, **more):
        """The same for an ssh that can leave another one in the background, which keeps what this
        one writes to: that is a file."""
        env = {"PATH": os.environ["PATH"], "HOME": "/root", "USER": "root", **more.pop("env", {})}
        with open(HOME / "out", "w+b") as out, open(HOME / "err", "w+b") as err:
            done = subprocess.run(self.words(words), stdout=out, stderr=err, env=env, start_new_session=True, **{"timeout": 30, "input": b"", **more})
            texts = [(HOME / name).read_bytes() for name in ("out", "err")]
        self.show(words, done.returncode, *texts)

    def type(self, *words, keys=(), size=(24, 80), env=None, limit=20, act=None, quiet=False):
        """Run it on a terminal of its own. `keys` has pairs: a text to wait for, and what to type
        then."""
        env = {"PATH": os.environ["PATH"], "HOME": "/root", "USER": "root", "TERM": "vt100", **(env or {})}
        pid, master = pty.fork()
        if pid == 0:
            os.execve(self.ssh, self.words(words), env)
        fcntl.ioctl(master, termios.TIOCSWINSZ, struct.pack("HHHH", *size, 0, 0))
        os.kill(pid, signal.SIGWINCH)
        text, seen, keys = b"", 0, list(keys)
        end = time.monotonic() + limit
        status = None
        while time.monotonic() < end:
            ready = select.select([master], [], [], 0.05)[0]
            if ready:
                try:
                    got = os.read(master, 65536)
                except OSError:
                    got = b""
                if not got:
                    break
                text += got
            while keys:
                want, what = keys[0]
                at = text.find(want.encode(), seen)
                if at < 0:
                    break
                seen = at + len(want)
                keys.pop(0)
                if callable(what):
                    what(pid, master)
                else:
                    time.sleep(0.05)
                    os.write(master, what.encode())
        else:
            status = "too late"
            os.kill(pid, signal.SIGKILL)
        code = os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1])
        os.close(master)
        if quiet:
            # The ends of a few lines differ, which a terminal does not show.
            print("$ ssh", " ".join(clean(str(w)) for w in words), "\n  =", status or code)
        else:
            self.show(words, status or code, text)
        return text

    def close(self):
        for server in self.servers:
            server.terminate()
            server.wait()


def clean(text):
    text = re.sub(r"SHA256:[A-Za-z0-9+/]{43}", "SHA256:X", text)
    text = re.sub(r"MD5(:[0-9a-f]{2}){16}", "MD5:X", text)
    text = re.sub(r"Allocated port \d+", "Allocated port N", text)
    text = re.sub(r"pid=\d+", "pid=N", text)
    text = re.sub(r"Port=\d+", "Port=N", text)
    return text


ME = ("-p", PORT, "-l", "una", "-i", KEYS / "ed25519")
TO = (*ME, "127.0.0.1")


@scene
def commands(lab):
    lab.run(*TO, "echo out; echo err >&2; exit 7")
    lab.run(*TO, "echo out > /dev/stdout; tee /dev/stderr", input=b"both\n")
    lab.run(*TO, "cat", input=b"in\0put\n")
    lab.run(*TO, "echo", "a  b", "c")
    lab.run(*TO, input=b"echo shell; exit 3\n")
    lab.run(*TO, "kill -TERM $$")
    lab.run(*TO, "kill -9 $$")
    lab.run("-q", *TO, "kill -9 $$")
    lab.run("-n", *TO, "cat; echo end", input=b"lost")
    lab.run(*TO, "exec >&- 2>&-; exit 4")
    lab.run("-i", KEYS / "ed25519", f"ssh://una@127.0.0.1:{PORT}", "id -un")
    lab.run("-i", KEYS / "ed25519", "-p", PORT, "una@127.0.0.1", "id -un")
    lab.run("-i", KEYS / "ed25519", "-p", PORT, "una@127.0.0.1", "-n", "id", "-un")
    lab.run("-s", *TO, "nothing")
    lab.run("-T", *TO, input=b"tty; echo $TERM\n")
    lab.run("-t", *TO, "tty")
    lab.run("-o", "SetEnv=X_A=1", "-o", "SendEnv=X_B X_C", *TO, "env | grep X_ | sort", env={"X_B": "2", "Y": "3"})
    lab.run("-o", "RemoteCommand=echo %h %p %r %%", *TO)
    lab.run("-C", *TO, "echo packed")
    status, out, _ = lab.run(*TO, "head -c 30000000 /dev/zero; exit 5", quiet=True)
    print(status, len(out))
    status, out, _ = lab.run(*TO, "wc -c", input=bytes(20_000_000), quiet=True)
    print(status, out)


@scene
def terminals(lab):
    lab.type(*TO, "echo no terminal; tty")
    lab.type("-t", *TO, "stty size; echo $TERM; tty | sed 's/[0-9]//g'; exit 6", size=(33, 101))

    def grow(pid, master):
        fcntl.ioctl(master, termios.TIOCSWINSZ, struct.pack("HHHH", 44, 111, 0, 0))
        os.kill(pid, signal.SIGWINCH)
        time.sleep(0.3)
        os.write(master, b"stty size\r")

    prompt = ("-t", *TO, "PS1='> ' exec bash --norc --noprofile")
    lab.type(*prompt, keys=[("> ", grow), ("44 111", "exit 9\r")])
    lab.type(*prompt, keys=[("> ", "sleep 100\r"), ("100", "\x03"), ("> ", "exit\r")])
    lab.type(*prompt, keys=[("> ", "\r"), ("> ", "~."), ])
    lab.type(*prompt, keys=[("> ", "\r"), ("> ", "~?"), ("> ", "exit\r")])
    lab.type(*prompt, keys=[("> ", "\r"), ("> ", "echo a~.b\r"), ("> ", "~~"), ("~", "\r"), ("> ", "exit\r")])
    lab.type(*prompt, keys=[("> ", "\r"), ("> ", "~#"), ("> ", "exit\r")])
    lab.type(*prompt, keys=[("> ", "\r"), ("> ", "~x"), ("~x", "\r"), ("> ", "exit\r")])
    lab.type("-e", "none", *prompt, keys=[("> ", "\r"), ("> ", "~."), ("~.", "\r"), ("> ", "exit\r")])
    lab.type("-e", "^a", *prompt, keys=[("> ", "\r"), ("> ", "\x01."), ])
    lab.type(*prompt, keys=[("> ", "\r"), ("> ", "~C"), ("> ", "exit\r")])
    lab.type("-o", "EnableEscapeCommandline=yes", *prompt, keys=[("> ", "\r"), ("> ", "~C"), ("ssh> ", "-h\r"), ("> ", "exit\r")])
    lab.type("-tt", *TO, "stty -a | tr ';' '\\n' | sort | grep -v speed")
    # The far side has a terminal, and this side has none.
    lab.run("-tt", *TO, "read x; echo got $x; stty -a", input=b"word\n")


@scene
def trust(lab):
    target = ("-p", PORT, "-l", "una", "-i", KEYS / "ed25519", "localhost", "echo in")

    def known():
        if not lab.known.exists():
            print("  > none")
            return
        for line in lab.known.read_text().splitlines():
            words = line.split()
            if words[0].startswith("|"):
                words[0] = "hashed"
            print("  >", " ".join(w[:40] for w in words))

    lab.known.unlink(missing_ok=True)
    lab.run(*target)
    lab.run("-o", "StrictHostKeyChecking=yes", *target)
    lab.run("-o", "BatchMode=yes", *target)
    lab.type(*target, keys=[("? ", "no\r")])
    lab.type(*target, keys=[("? ", "maybe\r"), (": ", "\r"), (": ", "yes\r")])
    known()
    lab.run(*target)
    lab.known.unlink(missing_ok=True)
    lab.type(*target, keys=[("? ", "SHA256:nonsense\r"), (": ", "no\r")])
    finger = sh("ssh-keygen", "-l", "-f", KEYS / "host_ed25519.pub").decode().split()[1]
    lab.type(*target, keys=[("? ", finger + "\r")])
    lab.known.unlink(missing_ok=True)
    lab.run("-o", "StrictHostKeyChecking=accept-new", *target)
    known()
    lab.known.unlink(missing_ok=True)
    lab.run("-o", "StrictHostKeyChecking=no", "-o", "HashKnownHosts=yes", *target)
    known()
    lab.run(*target)
    lab.known.unlink(missing_ok=True)
    lab.run("-q", "-o", "StrictHostKeyChecking=no", *target)
    # Another key.
    lab.known.unlink(missing_ok=True)
    lab.trust("localhost", key=(KEYS / "other.pub").read_text().rsplit(" ", 1)[0])
    lab.run(*target)
    lab.run("-o", "StrictHostKeyChecking=accept-new", *target)
    lab.run("-o", "StrictHostKeyChecking=no", *target)
    lab.run("-q", *target)
    lab.run("-o", "UserKnownHostsFile=none", "-o", f"GlobalKnownHostsFile={lab.known}", *target)
    known()
    # A key of another kind, which the server has too.
    lab.known.unlink(missing_ok=True)
    lab.trust("localhost", kind="ecdsa")
    lab.run(*target)
    known()
    lab.known.unlink(missing_ok=True)
    lab.trust("localhost", kind="ecdsa")
    lab.run("-o", "HostKeyAlgorithms=ssh-ed25519", *target)
    lab.run("-o", "HostKeyAlgorithms=ssh-ed25519", "-o", "StrictHostKeyChecking=no", *target)
    # Aliases, revoked keys, and authorities.
    lab.known.unlink(missing_ok=True)
    lab.trust("elsewhere")
    lab.run("-o", "HostKeyAlias=elsewhere", *target)
    lab.known.write_text("elsewhere " + (KEYS / "host_ed25519.pub").read_text())
    lab.run("-o", "HostKeyAlias=elsewhere", *target)
    lab.known.write_text("@revoked * " + (KEYS / "host_ed25519.pub").read_text())
    lab.run(*target)
    lab.run("-o", "StrictHostKeyChecking=no", *target)
    lab.known.write_text("")
    lab.run("-o", f"RevokedHostKeys={KEYS}/host_ed25519.pub", *target)
    lab.run("-o", "RevokedHostKeys=/none", *target)
    lab.run("-o", "NoHostAuthenticationForLocalhost=yes", *target)
    lab.known.write_text(f"@cert-authority *host {(KEYS / 'ca.pub').read_text()}")
    lab.serve(2301, f"HostCertificate {KEYS}/host_ed25519-cert.pub")
    lab.run("-o", "HostKeyAlias=certhost", "-p", 2301, *target[2:])
    lab.run("-o", "HostKeyAlias=otherhost", "-p", 2301, *target[2:])
    lab.run("-p", 2301, *target[2:])


@scene
def logins(lab):
    base = ("-p", PORT, "-l", "una", "127.0.0.1", "echo in")
    lab.run(*base)
    lab.run("-i", KEYS / "other", *base)
    lab.run("-i", KEYS / "absent", *base)
    for kind in ("ecdsa", "rsa", "p384", "p521", "certified"):
        lab.run("-i", KEYS / kind, *base)
    lab.type(*base, keys=[("password: ", "una-pw\r")])
    lab.type(*base, keys=[("password: ", "a\r"), ("password: ", "b\r"), ("password: ", "c\r")])
    lab.type("-o", "NumberOfPasswordPrompts=1", *base, keys=[("password: ", "a\r")])
    lab.type("-o", "PasswordAuthentication=no", *base)
    lab.type("-o", "PreferredAuthentications=publickey", *base)
    lab.type("-o", "BatchMode=yes", *base)
    lab.type("-i", KEYS / "locked", *base, keys=[("': ", "open sesame\r")])
    lab.type("-i", KEYS / "locked", *base, keys=[("': ", "x\r"), ("': ", "y\r"), ("': ", "z\r"), ("password: ", "una-pw\r")])
    lab.type("-i", KEYS / "locked", *base, keys=[("': ", "\r"), ("password: ", "una-pw\r")])
    lab.type(*base, keys=[("password: ", "\x03")])
    shutil.copy(KEYS / "ed25519", lab.home / "id_ed25519")
    lab.run(*base)
    os.chmod(lab.home / "id_ed25519", 0o644)
    lab.run(*base)
    lab.fresh()
    agent = sh("ssh-agent", "-s").decode()
    sock, pid = re.search("SSH_AUTH_SOCK=([^;]+)", agent)[1], int(re.search(r"PID=(\d+)", agent)[1])
    env = {"SSH_AUTH_SOCK": sock}
    lab.run(*base, env=env)
    for name in ("other", "ecdsa"):
        sh("ssh-add", KEYS / name, env={**os.environ, **env})
    lab.run(*base, env=env)
    lab.run("-o", "IdentitiesOnly=yes", *base, env=env)
    lab.run("-o", "IdentitiesOnly=yes", "-i", KEYS / "ecdsa.pub", *base, env=env)
    lab.run("-o", "IdentityAgent=none", *base, env=env)
    lab.run("-o", f"IdentityAgent={sock}", *base)
    lab.run("-A", *base[:-1], "ssh-add -l | cut -d' ' -f3", env=env)
    lab.run(*base[:-1], "ssh-add -l", env=env)
    os.kill(pid, signal.SIGTERM)
    ask = HOME / "askpass"
    ask.write_text("#!/bin/sh\necho \"$1\" >&2\necho una-pw\n")
    ask.chmod(0o755)
    lab.run(*base, env={"SSH_ASKPASS": str(ask), "DISPLAY": ":9"})
    lab.run(*base, env={"SSH_ASKPASS": str(ask), "SSH_ASKPASS_REQUIRE": "force"})
    lab.run(*base, env={"SSH_ASKPASS": str(ask), "SSH_ASKPASS_REQUIRE": "never", "DISPLAY": ":9"})
    lab.serve(2302, f"Banner {KEYS}/ed25519.pub")
    lab.trust("127.0.0.1", port=2302)
    lab.run("-q", "-i", KEYS / "ed25519", "-p", 2302, "una@127.0.0.1", "echo in")
    status, _, err = lab.run("-i", KEYS / "ed25519", "-p", 2302, "una@127.0.0.1", "echo in", quiet=True)
    print(status, err == (KEYS / "ed25519.pub").read_bytes().replace(b"\n", b"\r\n"))


@scene
def passphrases(lab):
    """Keys in OpenSSH's own format. Ours needs the program bcrypt-pbkdf in PATH for them."""
    base = ("-p", PORT, "-l", "una", "127.0.0.1", "echo in")
    alone = HOME / "alone"
    shutil.copy(KEYS / "sealed_ed25519", alone)
    foreign = HOME / "foreign"
    foreign.unlink(missing_ok=True)
    sh("ssh-keygen", "-q", "-t", "ed25519", "-N", "open sesame", "-C", "foreign", "-f", foreign)
    for name in (KEYS / "sealed_ed25519", KEYS / "sealed_rsa", alone):
        lab.type("-i", name, *base, keys=[("': ", "open sesame\r")])
    for typed in (("x", "open sesame"), ("x", "y", "z"), ("",), ("x", "")):
        keys = [*[("': ", one + "\r") for one in typed], ("password: ", "una-pw\r")]
        lab.type("-i", KEYS / "sealed_ed25519", *base, keys=keys)
    lab.type("-o", "NumberOfPasswordPrompts=1", "-i", alone, *base, keys=[("': ", "x\r"), ("password: ", "una-pw\r")])
    lab.type("-i", KEYS / "sealed_ed25519", "-i", KEYS / "sealed_rsa", *base, keys=[("': ", "x\r"), ("': ", "x\r"), ("': ", "x\r"), ("': ", "open sesame\r")])
    lab.type("-i", KEYS / "sealed_ed25519", *base, keys=[("': ", "\x04"), ("password: ", "una-pw\r")])
    lab.type("-i", KEYS / "sealed_ed25519", *base, keys=[("': ", "\x03")])
    # The server does not want this one, so that nobody has to open it.
    lab.type("-i", foreign, *base, keys=[("password: ", "una-pw\r")])
    lab.run("-o", "BatchMode=yes", "-i", KEYS / "sealed_ed25519", *base)
    lab.run("-i", KEYS / "sealed_ed25519", *base)
    ask = HOME / "askpass"
    ask.write_text("#!/bin/sh\necho \"$1\" >&2\necho open sesame\n")
    ask.chmod(0o755)
    lab.run("-i", KEYS / "sealed_ed25519", *base, env={"SSH_ASKPASS": str(ask), "SSH_ASKPASS_REQUIRE": "force"})
    lab.run("-i", KEYS / "sealed_ed25519", *base, env={"SSH_ASKPASS": "/bin/false", "SSH_ASKPASS_REQUIRE": "force"})
    lines = alone.read_text().split("\n")
    lines[4] = lines[4][:20] + ("B" if lines[4][20] == "A" else "A") + lines[4][21:]
    alone.write_text("\n".join(lines))
    lab.type("-o", "NumberOfPasswordPrompts=1", "-i", alone, *base, keys=[("': ", "open sesame\r"), ("password: ", "una-pw\r")])


@scene
def unreachable(lab):
    lab.run("-p", 9, "127.0.0.1", "true")
    lab.run("nowhere.invalid", "true")
    lab.run("-o", "ConnectionAttempts=2", "-p", 9, "127.0.0.1", "true")
    lab.run("-6", "127.0.0.1", "true")
    lab.run("-b", "203.0.113.9", *TO, "true")
    lab.run("-b", "127.0.0.2", *TO, "echo $SSH_CLIENT | cut -d' ' -f1")
    lab.run("-B", "lo", *TO, "echo $SSH_CLIENT | cut -d' ' -f1")
    lab.run("-B", "none0", *TO, "true")
    ear = socket.create_server(("127.0.0.1", 2303))

    def answer(what, close):
        def go():
            peer = ear.accept()[0]
            peer.sendall(what)
            if close:
                peer.shutdown(socket.SHUT_WR)
                peer.settimeout(5)
                try:
                    while peer.recv(4096):
                        pass
                except OSError:
                    pass
            else:
                time.sleep(4)
            peer.close()
        worker = threading.Thread(target=go)
        worker.start()
        return worker

    for what in (b"", b"HTTP/1.0 400 Bad\r\n\r\n", b"SSH-1.5-old\r\n"):
        worker = answer(what, True)
        lab.run("-p", 2303, "127.0.0.1", "true")
        worker.join()
    worker = answer(b"", False)
    start = time.monotonic()
    lab.run("-o", "ConnectTimeout=1", "-p", 2303, "127.0.0.1", "true")
    print("  in time", time.monotonic() - start < 3)
    worker.join()
    # A server that stops to answer.
    lab.run("-o", "ProxyCommand=false", "h", "true")
    lab.run("-o", "Ciphers=aes128-ctr", "-o", "MACs=hmac-sha2-256", *TO, "echo in")
    lab.serve(2304, "Ciphers aes256-gcm@openssh.com")
    lab.trust("127.0.0.1", port=2304)
    lab.run("-c", "aes128-ctr", "-p", 2304, "127.0.0.1", "true")


def get(port, host="127.0.0.1", say=b"", family=socket.AF_INET, first=None):
    peer = socket.socket(family)
    peer.settimeout(5)
    peer.connect(port if family == socket.AF_UNIX else (host, port))
    if first:
        first(peer)
    peer.sendall(say)
    peer.shutdown(socket.SHUT_WR)
    got = b""
    while True:
        more = peer.recv(65536)
        if not more:
            return got
        got += more


class Echo:
    """A place to reach: it says its name, and then what it got."""
    def __init__(self, port, name=b"echo:"):
        self.name = name
        self.ear = socket.create_server(("127.0.0.1", port))
        threading.Thread(target=self.go, daemon=True).start()

    def go(self):
        while True:
            try:
                peer = self.ear.accept()[0]
            except OSError:
                return
            got = b""
            while more := peer.recv(65536):
                got += more
            peer.sendall(self.name + got)
            peer.close()


@scene
def forwards(lab):
    Echo(2400)
    Echo(2401, bytes(3_900_000))

    def with_client(words, use):
        words = [*words, *TO]
        env = {"PATH": os.environ["PATH"], "HOME": "/root"}
        client = subprocess.Popen(lab.words(words), stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env, start_new_session=True)
        try:
            time.sleep(0.8)
            try:
                print("  got", use())
            except OSError as why:
                print("  got", type(why).__name__)
        finally:
            client.terminate()
            out, err = client.communicate()
        lab.show(words, client.returncode, out, err)

    big = os.urandom(3_000_000)
    with_client(["-N", "-L", "2410:127.0.0.1:2400"], lambda: get(2410, say=b"local"))
    with_client(["-N", "-L", "2410:127.0.0.1:2400"], lambda: get(2410, say=big) == b"echo:" + big)
    with_client(["-N", "-L", "2410:127.0.0.1:1"], lambda: get(2410, say=b"local"))
    with_client(["-N", "-L", f"{HOME}/s1:127.0.0.1:2400"], lambda: get(f"{HOME}/s1", say=b"path", family=socket.AF_UNIX))
    with_client(["-N", "-L", f"{HOME}/s1:127.0.0.1:2400"], lambda: 0)
    with_client(["-N", "-R", "2411:127.0.0.1:2400"], lambda: get(2411, say=b"remote"))
    with_client(["-N", "-R", "2411:127.0.0.1:2400"], lambda: get(2411, say=big) == b"echo:" + big)
    def late(port):
        """Read once the other side has sent all, and has gone."""
        with socket.create_connection(("127.0.0.1", port)) as peer:
            peer.shutdown(socket.SHUT_WR)
            time.sleep(1)
            return sum(iter(lambda: len(peer.recv(65536)), 0))

    with_client(["-N", "-R", "2411:127.0.0.1:2401"], lambda: late(2411))
    with_client(["-N", "-L", "2410:127.0.0.1:2401"], lambda: late(2410))
    with_client(["-N", "-R", "2222:127.0.0.1:2400"], lambda: 0)
    with_client(["-N", "-o", "ExitOnForwardFailure=yes", "-R", "2222:127.0.0.1:2400"], lambda: 0)
    with_client(["-N", "-L", "2400:127.0.0.1:2400"], lambda: 0)
    with_client(["-N", "-o", "ExitOnForwardFailure=yes", "-L", "2400:127.0.0.1:2400"], lambda: 0)
    with_client(["-N", "-R", "0:127.0.0.1:2400"], lambda: 0)

    def socks5(host, port):
        def first(peer):
            peer.sendall(b"\x05\x01\x00")
            assert peer.recv(2) == b"\x05\x00"
            peer.sendall(b"\x05\x01\x00\x03" + bytes([len(host)]) + host + struct.pack(">H", port))
            print("  socks5", peer.recv(10).hex())
        return first

    def socks4(peer):
        peer.sendall(b"\x04\x01" + struct.pack(">H", 2400) + bytes([127, 0, 0, 1]) + b"me\0")
        print("  socks4", peer.recv(8)[:2].hex())

    def socks4a(peer):
        peer.sendall(b"\x04\x01" + struct.pack(">H", 2400) + bytes([0, 0, 0, 1]) + b"me\0localhost\0")
        print("  socks4a", peer.recv(8)[:2].hex())

    with_client(["-N", "-D", "2412"], lambda: get(2412, say=b"s5", first=socks5(b"localhost", 2400)))
    with_client(["-N", "-D", "2412"], lambda: get(2412, say=b"s4", first=socks4))
    with_client(["-N", "-D", "2412"], lambda: get(2412, say=b"s4a", first=socks4a))
    with_client(["-N", "-R", "2413"], lambda: get(2413, say=b"r5", first=socks5(b"127.0.0.1", 2400)))
    with_client(["-N", "-o", "PermitRemoteOpen=127.0.0.1:1", "-R", "2413"], lambda: get(2413, say=b"r5", first=socks5(b"127.0.0.1", 2400)))
    lab.run("-W", "127.0.0.1:2400", *TO, input=b"through")
    lab.run("-W", "127.0.0.1:1", *TO, input=b"through")
    config = lab.home / "config"
    config.write_text(f"""Host jump end
  Port {PORT}
  User una
  Hostname 127.0.0.1
  IdentityFile {KEYS}/ed25519
Host end
  ProxyJump jump
Host far
  Hostname 127.0.0.1
  Port {PORT}
  User ben
  IdentityFile {KEYS}/ed25519
  ProxyCommand nc %h %p
""")
    lab.run("end", "echo $USER $SSH_CLIENT | cut -d' ' -f1,2")
    lab.run("far", "echo $USER; cat", input=b"proxied")
    lab.run("-J", "jump,jump", *TO, "echo hops")
    lab.run("-J", "nowhere.invalid", *TO, "echo hops")
    lab.run("-f", *TO, "sleep 0.3; echo later", input=b"")
    # It leaves the streams to the process that goes on, so nothing here waits for their end.
    words = lab.words(["-f", "-o", "ExitOnForwardFailure=yes", "-L", "2414:127.0.0.1:2400", *TO, "sleep 1"])
    print("  = ", subprocess.run(words, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode)
    print("  got", get(2414, say=b"fork"))


@scene
def shares(lab):
    """Several sessions on one connection."""
    Echo(2430)
    path = HOME / "shared"
    ask, asked = HOME / "confirm", HOME / "asked"
    ask.write_text(f'#!/bin/sh\necho "$SSH_ASKPASS_PROMPT: $1" >> {asked}\necho $ANSWER\n')
    ask.chmod(0o755)
    use = ("-S", path)

    def there():
        print("  socket", oct(path.stat().st_mode) if path.exists() else None)

    def order(what, *words):
        lab.share(*use, "-O", what, *words, *TO)

    def reach(port):
        try:
            print("  got", get(port, say=b"x"))
        except OSError as why:
            print("  got", type(why).__name__)

    def start(*words):
        return subprocess.Popen(lab.words(words), stdout=subprocess.PIPE, stderr=subprocess.PIPE, stdin=subprocess.DEVNULL)

    order("check")
    lab.share("-O", "check", *TO)
    lab.share(*use, "-O", "nothing", *TO)
    lab.share(*use, *TO, "echo alone")
    lab.share("-M", *use, "-f", "-N", *TO)
    there()
    order("check")
    lab.share(*use, *TO, "echo in; echo err >&2; exit 7")
    lab.share(*use, *TO, "cat", input=b"through")
    lab.share(*use, *TO, "kill -9 $$")
    lab.share(*use, "-n", *TO, "cat; echo end", input=b"lost")
    lab.share("-M", *use, *TO, "echo second")
    lab.type(*use, "-t", *TO, "stty size; echo $TERM; exit 6", size=(33, 101))
    lab.run(*use, "-tt", *TO, "read x; echo got $x; stty -a", input=b"word\n")
    prompt = ("-t", *TO, "PS1='> ' exec bash --norc --noprofile")
    lab.type(*use, *prompt, keys=[("> ", "sleep 100\r"), ("100", "\x03"), ("> ", "exit 1\r")])
    lab.type(*use, *prompt, keys=[("> ", "\r"), ("> ", "~."), ])
    for escape in "?CR&v\x1a":
        lab.type(*use, *prompt, keys=[("> ", "\r"), ("> ", "~" + escape), ("", "\r"), ("> ", "exit\r")])
    data = os.urandom(20_000_000)
    several = []
    for _ in range(3):
        one = threading.Thread(target=lambda: several.append(subprocess.run(lab.words([*use, *TO, "cat"]), input=data, stdout=subprocess.PIPE).stdout == data))
        one.start()
    gone = start(*use, *TO, "cat /dev/zero")
    time.sleep(0.5)
    gone.kill()
    gone.communicate()
    while threading.active_count() > 1 and len(several) < 3:
        time.sleep(0.1)
    print("  at once", several)
    full = [start(*use, *TO, "sleep 1.5") for _ in range(10)]
    time.sleep(0.8)
    lab.share(*use, *TO, "echo one too many")
    for one in full:
        one.communicate()

    local, remote = ("-L", "2431:127.0.0.1:2430"), ("-R", "2432:127.0.0.1:2430")
    for one, port in ((local, 2431), (remote, 2432)):
        for what in ("forward", "forward", "cancel", "cancel"):
            order(what, *one)
            reach(port)
    order("forward", "-R", "2222:127.0.0.1:2430")
    order("forward", "-D", "2433")
    order("cancel", "-D", "2433")
    lab.share(*use, *local, *TO, "echo with")
    reach(2431)
    lab.share(*use, *remote, "-N", *TO)
    reach(2432)
    lab.share(*use, "-W", "127.0.0.1:2430", *TO, input=b"straight")
    lab.share(*use, "-W", "127.0.0.1:1", *TO)
    order("stop")
    there()
    order("check")

    lab.share("-M", *use, "-f", "-N", *TO)
    one = start(*use, *TO, "echo go; sleep 5")
    time.sleep(0.5)
    order("exit")
    print("  other", one.communicate(), one.returncode)
    there()

    # What the settings of the second one say counts too.
    agent = sh("ssh-agent", "-s").decode()
    sock, pid = re.search("SSH_AUTH_SOCK=([^;]+)", agent)[1], int(re.search(r"PID=(\d+)", agent)[1])
    lab.share("-A", "-M", *use, "-f", "-N", *TO, env={"SSH_AUTH_SOCK": sock})
    for more in (("-a",), (), ("-A",)):
        lab.share(*use, *more, *TO, "echo agent${SSH_AUTH_SOCK:+ is there}")
    for one in (("-R", "2222:127.0.0.1:1"), ("-L", "2222:127.0.0.1:1")):
        for words in ((*TO, "echo ran"), ("-o", "ExitOnForwardFailure=yes", *TO, "echo ran"), ("-o", "ExitOnForwardFailure=yes", "-N", *TO)):
            lab.share(*use, *one, *words)
    order("exit")
    os.kill(pid, signal.SIGTERM)
    for signal_ in (None, signal.SIGTERM, signal.SIGKILL):
        master = start("-M", *use, *TO, "sleep 1")
        time.sleep(0.5)
        one = start(*use, *TO, "sleep 1.5; echo longer; exit 2")
        time.sleep(0.2)
        if signal_:
            master.send_signal(signal_)
        print("  other", one.communicate(), one.returncode, "master", master.communicate(), master.returncode)
        there()
    for mode in ("no", "yes", "auto"):
        lab.share("-o", f"ControlMaster={mode}", *use, *TO, "echo stale")
        there()

    auto = ("-o", "ControlMaster=auto", *use)
    stays = (*auto, "-o", "ControlPersist=2")
    lab.share(*stays, *TO, "echo one; exit 4")
    there()
    lab.share(*stays, *TO, "echo two")
    time.sleep(1.2)
    there()
    time.sleep(2.5)
    there()
    lab.type(*stays, "-t", *TO, "echo tty; exit 3")
    there()
    order("exit")
    for words in (("-N", "-f"), ("-N",), ("-f",)):
        lab.share(*auto, "-o", "ControlPersist=yes", *words, *TO, *(["true"] if "-N" not in words else []))
        order("check")
        order("exit")
    for answer in ("yes", "no", ""):
        asked.write_text("")
        lab.share("-M", "-M", *use, "-f", "-N", *TO, env={"SSH_ASKPASS": str(ask), "SSH_ASKPASS_REQUIRE": "force", "ANSWER": answer})
        lab.share(*use, *TO, "echo may")
        lab.share(*use, "-W", "127.0.0.1:2430", *TO, input=b"straight")
        order("forward", *local)
        order("exit")
        print("  asked", asked.read_text())
    lab.run("-S", HOME / ("x" * 120), *TO, "echo long")


@scene
def strangers(lab):
    """A connection that this ssh and Debian's share, with each of them as the master."""
    Echo(2430)
    path, own = HOME / "shared", lab.ssh
    data = os.urandom(20_000_000)
    for master, client in ((own, "/usr/bin/ssh"), ("/usr/bin/ssh", own)):
        lab.ssh = master
        lab.share("-M", "-S", path, "-f", "-N", *TO)
        lab.ssh = client
        use = ("-S", path)
        lab.share(*use, "-O", "check", *TO)
        lab.share(*use, *TO, "cat; echo err >&2; exit 7", input=b"in")
        lab.share(*use, *TO, "kill -9 $$")
        lab.type(*use, "-t", *TO, "stty size; echo $TERM; exit 6", size=(33, 101))
        lab.share(*use, "-O", "forward", "-L", "2431:127.0.0.1:2430", *TO)
        print("  got", get(2431, say=b"x"))
        lab.share(*use, "-O", "cancel", "-L", "2431:127.0.0.1:2430", *TO)
        lab.share(*use, "-W", "127.0.0.1:2430", *TO, input=b"x")
        print("  whole", lab.run(*use, *TO, "cat", input=data, quiet=True)[1] == data)
        lab.share(*use, "-O", "exit", *TO)
    lab.ssh = own


@scene
def tunnels(lab):
    """A network device at each end, which takes root, Linux, and /dev/net/tun."""
    if not Path("/dev/net/tun").exists():
        print("  no /dev/net/tun")
        return
    home = Path("/root/.ssh/authorized_keys")
    show = "echo $SSH_TUNNEL; ls /sys/class/net | grep -E 'tun|tap'"
    shutil.copy(KEYS / "ed25519.pub", home)
    here = ("-i", KEYS / "ed25519", "-l", "root", "127.0.0.1")
    for port, line in ((2440, "yes"), (2441, "no"), (2442, "ethernet")):
        lab.serve(port, f"PermitTunnel {line}", "PermitRootLogin yes")
        lab.trust("127.0.0.1", port=port)
        for words in (("-w", "3:4"), ("-o", "Tunnel=ethernet", "-w", "3:4"), ("-w", "3:3"), ("-w", "3:4", "-o", "ExitOnForwardFailure=yes")):
            lab.run("-p", port, *words, *here, show, limit=2)
    move = "ip link set tun4 netns far; ip -n far addr add 10.78.0.2/24 dev tun4; ip -n far link set tun4 up"
    sh("ip", "netns", "add", "far")
    use = ("-S", HOME / "shared")
    lab.share("-p", 2440, "-M", *use, "-f", "-w", "3:4", *here, move)
    sh("sh", "-c", "sleep 0.5; ip addr add 10.78.0.1/24 dev tun3; ip link set tun3 up")
    for size in (0, 1400, 60000):
        done = subprocess.run(["ping", "-c", "3", "-i", "0.1", "-s", str(size), "10.78.0.2"], capture_output=True, text=True)
        print("  ", re.findall(r"\d+ received", done.stdout))
    lab.share(*use, "-O", "exit", *here)
    sh("ip", "netns", "del", "far")


@scene
def statuses(lab):
    """How a program ended is the status of ssh, also when its output ends first, and on a shared
    connection."""
    path = HOME / "shared"
    use = ("-S", path)
    lab.share("-M", *use, "-f", "-N", *TO)
    silent = "echo out; exec >&- 2>&-; sleep 0.5; "
    for way in ((), use):
        for end in ("exit 7", "kill -TERM $$"):
            lab.share(*way, *TO, silent + end)
            lab.share(*way, "-n", *TO, silent + end)
            lab.type(*way, "-t", *TO, silent + end)
        # The program does not end with its input, or with its reader.
        lab.share(*way, *TO, "cat; sleep 0.5; exit 9", input=b"in")
        command = " ".join(f"'{word}'" for word in lab.words([*way, *TO, "yes 2>&-; sleep 0.5; exit 5"]))
        done = subprocess.run(["bash", "-c", command + " | head -n 1; echo ${PIPESTATUS[0]}"], capture_output=True, timeout=30)
        print("  read once", done.stdout, done.stderr)
        wrong = 0
        for turn in range(200 if way else 5):
            wants = [(turn * 8 + n) % 251 for n in range(8)]
            runs = [subprocess.Popen(lab.words([*way, *TO, f"echo {n}; exit {n}"]), stdin=subprocess.DEVNULL, stdout=subprocess.PIPE) for n in wants]
            wrong += sum((run.communicate()[0], run.returncode) != (b"%d\n" % n, n) for n, run in zip(wants, runs))
        print("  eight at once, wrong:", wrong)

    # What copies files goes through the same connection.
    tree = HOME / "tree"
    shutil.rmtree(tree, ignore_errors=True)
    for n in range(40):
        file = tree / str(n % 4) / str(n)
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_bytes(os.urandom(n * 5000))
    own = ("-S", lab.ssh, "-o", f"ControlPath={path}", "-o", "ProxyCommand=false")
    there = "una@127.0.0.1:"
    way = " ".join(str(word) for word in (lab.ssh, *use, "-o", "ProxyCommand=false", "-p", PORT))
    for name, words, text in (("scp", ("scp", "-qr", *own, "-P", PORT, tree, there + "scp"), b""),
                              ("scp -O", ("scp", "-Oqr", *own, "-P", PORT, tree, there + "scp-O"), b""),
                              ("sftp", ("sftp", "-q", *own, "-P", PORT, "-b", "-", "una@127.0.0.1"), f"put -r {tree} sftp\n".encode()),
                              ("rsync", ("rsync", "-a", "-e", way, f"{tree}/", there + "rsync"), b""),
                              ("scp of nothing", ("scp", "-q", *own, "-P", PORT, there + "absent", HOME), b""),
                              ("sftp of nothing", ("sftp", "-q", *own, "-P", PORT, "-b", "-", "una@127.0.0.1"), b"get absent\n"),
                              ("rsync of nothing", ("rsync", "-a", "-e", way, there + "absent", HOME), b"")):
        done = subprocess.run([str(word) for word in words], input=text, capture_output=True, timeout=60)
        copy = Path("/home/una", name.replace(" ", ""))
        same = copy.exists() and subprocess.run(["diff", "-r", tree, copy]).returncode == 0
        print(f"  {name}: {done.returncode}", "the same" if same else "nothing" if not copy.exists() else "another")
    lab.share(*use, "-O", "exit", *TO)

    # A server that closes a silent session says no status.
    server = lab.serve(2223, "ChannelTimeout session:*=1")
    lab.trust("127.0.0.1", port=2223)
    to = ("-p", 2223, "-l", "una", "-i", KEYS / "ed25519", "127.0.0.1")
    lab.share("-M", *use, "-f", "-N", *to)
    for way in ((), use):
        lab.share(*way, *to, "echo out; sleep 4; exit 3")
        lab.type(*way, "-t", *to, "echo out; sleep 4; exit 3")
    lab.share(*use, "-O", "exit", *to)
    # The connection is gone in the middle.
    lab.share("-M", *use, "-f", "-N", *to)
    one = subprocess.Popen(lab.words([*use, *to, "echo out; sleep 1; exit 3"]), stdin=subprocess.DEVNULL, stdout=subprocess.PIPE)
    text = one.stdout.readline()
    for child in Path(f"/proc/{server.pid}/task/{server.pid}/children").read_text().split():
        os.kill(int(child), signal.SIGKILL)
    print("  cut", text, one.communicate()[0], one.returncode)


# Says hello to the display of the session as a program would, with a cookie that is right or not,
# and prints what comes back.
TALK = '''import os, socket, struct, subprocess, sys
how = sys.argv[1]
number = int(os.environ["DISPLAY"].split(":")[1].split(".")[0])
line = subprocess.run(["xauth", "list", f"unix:{number}"], capture_output=True, text=True).stdout.split()
name, cookie = line[1].encode(), bytes.fromhex(line[2])
order, first = (">", b"B") if how == "big" else ("<", b"l")
if how == "wrong":
    cookie = bytes(16)
if how == "short":
    cookie = cookie[:8]
if how == "none":
    name = cookie = b""
if how == "first":
    first = b"q"
pad = lambda text: text + bytes(-len(text) % 4)
hello = first + b"\\0" + struct.pack(order + "HHHHH", 11, 0, len(name), len(cookie), 0) + pad(name) + pad(cookie) + b"then"
peer = socket.create_connection(("localhost", 6000 + number))
peer.settimeout(5)
for one in ([hello] if how != "bytes" else [bytes([b]) for b in hello]):
    peer.sendall(one)
got = b""
try:
    while more := peer.recv(999):
        got += more
except ConnectionResetError:
    pass
print(how, got)
'''


class Watcher:
    """Stands for a display, and says which first bytes came to it."""
    def __init__(self, number, real):
        self.path = Path(f"/tmp/.X11-unix/X{number}")
        self.path.parent.mkdir(exist_ok=True)
        self.path.unlink(missing_ok=True)
        self.real, self.ear = real, socket.socket(socket.AF_UNIX)
        self.ear.bind(str(self.path))
        self.ear.listen()
        threading.Thread(target=self.go, daemon=True).start()

    def go(self):
        while True:
            peer = self.ear.accept()[0]
            got = b""
            while len(got) < 52 and (more := peer.recv(4096)):
                got += more
            try:
                peer.sendall(b"real cookie" if self.real in got else b"another cookie")
            except BrokenPipeError:
                pass  # Its cookie was wrong, and ssh has closed the connection.
            peer.close()


@scene
def displays(lab):
    """Programs of X there, with a display here. It needs Debian's xvfb, xauth, and x11-utils."""
    (HOME / "talk.py").write_text(TALK)
    talk = f"python3 {HOME}/talk.py "
    cookies = HOME / "cookies"
    cookies.unlink(missing_ok=True)

    def add(name, file, cookie):
        subprocess.run(["xauth", "-q", "-f", file], input=f"add {name} . {cookie}\n".encode(), check=True, capture_output=True)

    lab.serve(2306, "X11Forwarding yes")
    lab.serve(2307, "X11Forwarding yes", "X11DisplayOffset 30", "X11UseLocalhost no")
    lab.serve(2308, "X11Forwarding yes", "DisableForwarding yes")
    lab.serve(2309, "X11Forwarding yes", "XAuthLocation /nowhere")
    lab.serve(2310, "X11Forwarding yes", "ForceCommand echo $DISPLAY; xauth list | wc -l")
    lab.serve(2311, "Match User ben", "X11Forwarding yes", "Match all")
    for port in range(2306, 2312):
        lab.trust("127.0.0.1", port=port)

    def to(port, key="ed25519", user="una"):
        return ("-p", port, "-l", user, "-i", KEYS / key, "127.0.0.1")

    real = bytes(range(16))
    Watcher(6, real)
    env = {"DISPLAY": ":6", "XAUTHORITY": str(cookies)}
    lab.run("-Y", *to(2306), talk + "right", env=env)
    add(":6", cookies, real.hex())
    for how in ("right", "big", "bytes", "wrong", "short", "none", "first"):
        lab.run("-Y", *to(2306), talk + how, env=env)
    show = "echo $DISPLAY | sed s/^$(hostname)/HOST/; xauth list | wc -l"
    lab.run("-Y", *to(2306), show)
    lab.run("-Y", *to(2306), show, env={**env, "DISPLAY": "a b:6"})
    for gone in (":7", "localhost:7"):
        lab.run("-Y", *to(2306), talk + "right", env={**env, "DISPLAY": gone})
    for port in (2307, 2308, 2309, 2310, 2311, PORT):
        lab.run("-Y", *to(port), show, env=env)
    lab.run("-Y", *to(2311, user="ben"), show, env=env)
    lab.run("-Y", "-o", "ExitOnForwardFailure=yes", *to(PORT), show, env=env)
    lab.run("-Y", "-x", *to(2306), show, env=env)
    lab.run("-o", "ForwardX11=yes", "-o", "ForwardX11Trusted=yes", *to(2306), show, env=env)
    lab.run("-Y", "-tt", *to(2306), show, env=env)
    lets = Path("/home/una/.ssh/authorized_keys")
    before = lets.read_text()
    for limit in ("no-X11-forwarding", "restrict", "restrict,x11-forwarding", "no-port-forwarding"):
        lets.write_text(limit + " " + (KEYS / "ed25519.pub").read_text())
        print("--", limit)
        lab.run("-Y", *to(2306), show, env=env)
    lets.write_text(before)
    rc = lets.parent / "rc"
    rc.write_text("read name cookie; echo rc: $DISPLAY $name ${#cookie}\n")
    lab.run("-Y", *to(2306), show, env=env)
    rc.unlink()
    # Sessions that share a connection have one display each, and all are that of the first.
    path = HOME / "x11-way"
    lab.share("-f", "-N", "-M", "-S", path, "-Y", *to(2306), env=env)
    lab.run("-S", path, "-Y", *to(2306), talk + "right; echo $DISPLAY", env={**env, "DISPLAY": ":7"})
    lab.run("-S", path, *to(2306), "echo none: $DISPLAY", env=env)
    lab.run("-S", path, "-O", "exit", *to(2306))
    # A display that is one, and programs that use it.
    server = HOME / "server"
    server.unlink(missing_ok=True)
    add(":5", server, os.urandom(16).hex())
    shutil.copy(server, cookies)
    Path("/tmp/.X11-unix/X5").unlink(missing_ok=True)
    x = subprocess.Popen(["Xvfb", ":5", "-screen", "0", "640x480x24", "-noreset", "-auth", server], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        while not Path("/tmp/.X11-unix/X5").exists():
            time.sleep(0.05)
        env["DISPLAY"] = ":5"
        look = "xdpyinfo | grep -E '^(vendor string|version)|dimensions'"
        lab.run("-Y", *to(2306), look, env=env)
        lab.run("-X", "-o", "ForwardX11Trusted=no", *to(2306), look, env=env)
        lab.run("-X", "-o", "ForwardX11Trusted=no", "-o", "ForwardX11Timeout=2", *to(2306), f"{look}; sleep 3; xdpyinfo", env=env)
    finally:
        x.terminate()
        x.wait()


@scene
def mishaps(lab):
    """What takes long, ends early, or is not there."""
    Echo(2420)
    base = ("-p", PORT, "-l", "una", "127.0.0.1")

    def slow(pid, master):
        time.sleep(2)
        os.write(master, b"una-pw\r")

    lab.type("-o", "ConnectTimeout=1", *base, "echo in", keys=[("password: ", slow)])
    for kind in ("session:command", "session:*", "global", "session"):
        start = time.monotonic()
        lab.run("-o", f"ChannelTimeout={kind}=1", *TO, "sleep 4; echo done")
        print("  early", time.monotonic() - start < 3)
    for words in (("-n",), ("-o", "StdinNull=yes"), ("-f",)):
        lab.run(*words, "-W", "127.0.0.1:2420", *TO, input=b"through")

    def known():
        return [line.split()[1] for line in lab.known.read_text().splitlines()]

    ask = ("-i", KEYS / "ed25519", "-o", "UpdateHostKeys=ask", *base)
    for more, command in ((("-o", "BatchMode=yes"), ()), ((), ("sleep 0.3",)), ((), ())):
        for answer in ("no\r", "\x03", "yes\r"):
            lab.fresh()
            lab.type(*more, *ask, *command, keys=[("Accept", answer), ("$ ", "exit\r")][bool(more or command):], limit=3, quiet=True)
            print("  known", known())
    lab.known.unlink()
    lab.type(*ask, keys=[("fingerprint])? ", "yes\r"), ("Accept", "yes\r"), ("$ ", "exit\r")], quiet=True)
    print("  known", known())

    # The server says nothing any more, in the middle of an exchange of keys.
    def frozen(then):
        def go(pid, master):
            words = {path.parent: path.read_bytes() for path in Path("/proc").glob("[0-9]*/cmdline")}
            servers = [int(path.name) for path, line in words.items() if line.startswith(b"sshd-session")]
            for server in servers:
                os.kill(server, signal.SIGSTOP)
            for key in (b"~", b"R"):
                os.write(master, key)
                time.sleep(0.3)
            then(pid, master)
            stopped.extend(servers)
        return go

    def leave(pid, master):
        for key in (b"~", b"."):
            os.write(master, key)
            time.sleep(0.3)

    prompt = ("-t", *TO, "PS1='> ' exec bash --norc --noprofile")
    for then in (leave, *[lambda pid, master, one=one: os.kill(pid, one) for one in (signal.SIGTERM, signal.SIGHUP)]):
        stopped = []
        lab.type(*prompt, keys=[("> ", "\r"), ("> ", frozen(then))], limit=5, quiet=True)
        for server in stopped:
            os.kill(server, signal.SIGCONT)

    # Whoever speaks SOCKS learns that there is no connection.
    for option in ("-D", "-R"):
        client = subprocess.Popen(lab.words(["-N", option, 2415, *TO]), stdin=subprocess.DEVNULL, stderr=subprocess.PIPE)
        time.sleep(0.8)
        for port in (1, 2420):
            peer = socket.create_connection(("127.0.0.1", 2415))
            peer.sendall(b"\x05\x01\x00")
            greeting = peer.recv(2)
            peer.sendall(b"\x05\x01\x00\x01" + bytes([127, 0, 0, 1]) + struct.pack(">H", port))
            print(" ", option, greeting.hex(), peer.recv(10).hex())
            peer.close()
        client.terminate()
        print(" ", clean(client.communicate()[1].decode()))


@scene
def rhythm(lab):
    """What someone on the way sees while one key is typed."""
    ear = socket.create_server(("127.0.0.1", 0))
    seen = []

    def relay():
        near = ear.accept()[0]
        far = socket.create_connection(("127.0.0.1", PORT))
        while True:
            for one in select.select([near, far], [], [])[0]:
                data = one.recv(65536)
                if not data:
                    near.close()
                    far.close()
                    return
                seen.append((one is near, len(data)))
                (far if one is near else near).sendall(data)

    def press(pid, master):
        time.sleep(0.5)
        seen.clear()
        os.write(master, b"a")
        time.sleep(4)
        for near, name in ((True, "to"), (False, "from")):
            sizes = [size for side, size in seen if side == near]
            many = len(sizes) if len(sizes) < 8 else "many"
            print(f"  {many} {name} the server, lengths {sorted(set(sizes))}")
        os.write(master, b"\x04\x04")

    # The first cipher of the usual lists is not the same.
    use = ("-t", "-c", "aes256-gcm@openssh.com", "-o", "HostKeyAlias=[127.0.0.1]:2222", "-l", "una", "-i", KEYS / "ed25519")
    for value in ("yes", "interval:80", "no"):
        there = threading.Thread(target=relay)
        there.start()
        lab.type("-o", f"ObscureKeystrokeTiming={value}", *use, "-o", f"Port={ear.getsockname()[1]}", "127.0.0.1", "echo ready; cat", keys=[("ready", press)], quiet=True)
        there.join()

@scene
def algorithms(lab):
    """Everything that both sides have."""
    lists = {name: sh(lab.ssh, "-Q", name).decode().split() for name in ("kex", "cipher", "mac")}
    theirs = {name: sh("ssh", "-Q", name).decode().split() for name in lists}
    lab.serve(2305, *[f"{name} {','.join(theirs[key])}" for name, key in
                      (("KexAlgorithms", "kex"), ("Ciphers", "cipher"), ("MACs", "mac"))])
    lab.trust("127.0.0.1", port=2305)
    here = ("-p", 2305, "-i", KEYS / "ed25519", "una@127.0.0.1")
    size = 3_000_000
    for name, option in (("kex", "KexAlgorithms"), ("cipher", "Ciphers"), ("mac", "MACs")):
        for one in lists[name]:
            more = ["-c", "aes128-ctr"] if name == "mac" else []
            status, out, err = lab.run("-o", f"{option}={one}", "-o", "RekeyLimit=1M", *more, *here, "cat", input=bytes(size), quiet=True, limit=60)
            print(one, status, len(out), err.decode())


def main():
    ssh = sys.argv[1]
    rest = sys.argv[2:]
    sshd = rest.pop(0) if rest and rest[0].startswith("/") else "/usr/sbin/sshd"
    lab = Lab(ssh, sshd)
    try:
        for one in SCENES:
            if one.__name__ in rest or not rest:
                print(f"== {one.__name__}", flush=True)
                lab.fresh()
                one(lab)
                sys.stdout.flush()
    finally:
        lab.close()


if __name__ == "__main__":
    main()
