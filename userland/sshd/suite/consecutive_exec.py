#!/usr/bin/env python3
"""Run two commands over one SSH connection, one after the other, and check what the client saw.

    python3 consecutive_exec.py DESTINATION [SSH OPTION ...]

This runs by hand on any host with OpenSSH's ssh, against a server that is up. The account needs a
key that ssh can use without a question.

A master (ssh -M) makes the connection, and each command is a client of its control socket. Such a
client would connect by itself if the master were gone, so its ProxyCommand is one that fails. The
master's log has the messages of the connection (RFC 4254, sections 5.1, 5.3, and 6.10), which have
to come in order for each command: the server confirms the channel (91), sends the exit status, and
closes the channel (97). The client closes it too, at any time after the confirmation.
"""
import re
import subprocess
import sys
import tempfile
import time
from pathlib import Path

SECONDS = 60
CONFIRMED = "receive packet: type 91"
STATUS = "rtype exit-status"
CLOSED = "receive packet: type 97"
CLOSES = "send packet: type 97"


class Failed(Exception):
    pass


class Connection:
    def __init__(self, folder: Path, destination: str, options: list[str]):
        self.end = time.monotonic() + SECONDS
        self.log = folder / "log"
        self.log.touch()
        self.destination = destination
        # ssh takes the first value that it gets for an option, so these come before the caller's.
        self.common = ["-T", "-S", str(folder / "s"), "-o", "BatchMode=yes"]
        self.options = options
        self.master = subprocess.Popen(
            self.ssh("-M", "-N", "-vvv", "-E", str(self.log), "-o", "ControlPersist=no"),
            stdin=subprocess.DEVNULL,
        )

    def ssh(self, *own: str) -> list[str]:
        return ["ssh", *own, *self.common, *self.options, self.destination]

    def left(self) -> float:
        left = self.end - time.monotonic()
        if left <= 0:
            raise Failed(f"no end after {SECONDS} seconds")
        return left

    def ask(self, what: str) -> bool:
        """Send the master a request of ssh -O."""
        answer = subprocess.run(
            self.ssh("-O", what), stdin=subprocess.DEVNULL, capture_output=True, timeout=self.left()
        )
        return answer.returncode == 0

    def wait_until_up(self) -> None:
        while not self.ask("check"):
            if self.master.poll() is not None:
                raise Failed("ssh made no connection")
            time.sleep(min(0.1, self.left()))

    def run(self, number: int) -> None:
        before = len(self.log.read_bytes())
        text = f"command {number} of one connection"
        client = self.ssh("-o", "ControlMaster=no", "-o", "ProxyCommand=false") + [f"echo '{text}'"]
        answer = subprocess.run(client, stdin=subprocess.DEVNULL, capture_output=True, timeout=self.left())
        if answer.returncode != 0:
            raise Failed(f"command {number}: status {answer.returncode}: {answer.stderr!r}")
        if answer.stdout != f"{text}\n".encode():
            raise Failed(f"command {number}: printed {answer.stdout!r}")
        # The client can end before the master has written its last lines.
        while (missing := self.missing(before)) is not None:
            if self.master.poll() is not None:
                raise Failed(f"command {number}: the connection ended before '{missing}'")
            time.sleep(min(0.05, self.left()))
        print(f"command {number}: its text, status 0, and its channel confirmed and closed", flush=True)

    def missing(self, before: int) -> str | None:
        """The first message that a command still lacks in the log after this offset."""
        log = self.log.read_bytes()[before:].decode(errors="replace")
        confirmed = log.find(CONFIRMED)
        if confirmed < 0:
            return CONFIRMED
        status = log.find(STATUS, confirmed)
        if status < 0:
            return STATUS
        # The client may close as soon as it has the server's end of file, before the exit status.
        for message, start in ((CLOSED, status), (CLOSES, confirmed)):
            if not re.search(rf"{message}\b", log[start:]):
                return message
        return None

    def close(self) -> None:
        """End the connection, whatever state it is in."""
        if self.master.poll() is None:
            self.master.terminate()
            try:
                self.master.wait(5)
            except subprocess.TimeoutExpired:
                self.master.kill()
                self.master.wait()


def main(arguments: list[str]) -> int:
    if not arguments or arguments[0].startswith("-"):
        print("usage: consecutive_exec.py DESTINATION [SSH OPTION ...]", file=sys.stderr)
        return 2
    # The name of a Unix socket has about 100 bytes, and the temporary folder of macOS takes half.
    with tempfile.TemporaryDirectory(prefix="ssh") as folder:
        connection = Connection(Path(folder), arguments[0], arguments[1:])
        try:
            connection.wait_until_up()
            for number in (1, 2):
                connection.run(number)
            if not connection.ask("exit"):
                raise Failed("the connection was gone at the end")
            connection.master.wait(connection.left())
            return 0
        except (Failed, subprocess.TimeoutExpired) as why:
            print(connection.log.read_text(errors="replace"), file=sys.stderr)
            print(f"consecutive_exec.py: {why}", file=sys.stderr)
            return 1
        finally:
            connection.close()


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
