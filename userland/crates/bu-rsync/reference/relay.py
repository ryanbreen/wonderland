#!/usr/bin/env python3
"""A remote shell for rsync's -e that writes down the conversation.

    rsync -e 'relay.py FILE' ... lab:DEST

rsync starts `relay.py FILE lab rsync --server ...`. This starts the server, passes the bytes
on in both directions, and writes them to FILE:

    a line "rsync recording 1", one line "arg WORD" for each argument of the server, with
    % and the bytes outside printable ASCII as %XX, an empty line, and then, for each piece,
    one byte (`>` client to server, `<` server to client), the time in microseconds and the
    length as little-endian 32-bit numbers, and the bytes.

RELAY_DROP=N ends the connection after N bytes from the server. RELAY_REPLACE=DIR:OFFSET:HEX
changes bytes on the way. RELAY_DRIP=DIR:N passes on N bytes at once in that direction, and the next ones when
nothing has come from either side for 20 ms. So what the other side says stands behind all that it had heard, and
ahead of what it had not. RELAY_ARGS=OLD:NEW changes the arguments of the server. RELAY_CONFIG=FILE is
the configuration of a daemon (rsync -e 'relay.py FILE' lab::MODULE/).
"""
import os
import select
import struct
import subprocess
import sys
import time


def quote(word):
    return "".join(chr(b) if 33 <= b < 127 and b != 37 else "%%%02X" % b for b in os.fsencode(word))


def main():
    out = open(sys.argv[1], "wb")
    words = sys.argv[2:]
    while words and words[0].startswith("-"):  # options such as -l USER
        words = words[2:] if words[0] == "-l" else words[1:]
    command = words[1:]
    old, _, new = os.environ.get("RELAY_ARGS", "").partition(":")
    if old:
        command = [word.replace(old, new) for word in command]
    if "RELAY_CONFIG" in os.environ and "--daemon" in command:
        command.insert(command.index("--daemon") + 1, "--config=" + os.environ["RELAY_CONFIG"])
    out.write(b"rsync recording 1\n")
    for word in command[1:]:
        out.write(b"arg " + quote(word).encode() + b"\n")
    out.write(b"\n")
    replace = []
    for spec in filter(None, os.environ.get("RELAY_REPLACE", "").split(",")):
        way, offset, data = spec.split(":")
        replace.append((way, int(offset), bytes.fromhex(data)))
    slow, _, step = os.environ.get("RELAY_DRIP", "").partition(":")
    held = bytearray()
    drop = int(os.environ.get("RELAY_DROP", "0"))
    server = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0)
    start = time.monotonic()
    ways = {0: (">", server.stdin.fileno()), server.stdout.fileno(): ("<", 1)}
    seen, wait = {">": 0, "<": 0}, {server.stdin.fileno(): bytearray(), 1: bytearray()}
    ended = set()  # what we read from, and is at its end
    broken = set()  # what we write to, and nobody reads
    for fd in (*ways, *wait):
        os.set_blocking(fd, False)
    def note(way, data):
        out.write(way.encode() + struct.pack("<II", int((time.monotonic() - start) * 1e6), len(data)))
        out.write(data)
        out.flush()

    while True:
        for source, (way, sink) in ways.items():
            if source in ended and not wait[sink] and sink not in broken and not (way == slow and held):
                broken.add(sink)
                server.stdin.close() if way == ">" else os.close(sink)
        if server.stdout.fileno() in ended and 1 in broken:
            break
        reads = [fd for fd, (_, sink) in ways.items() if fd not in ended and len(wait[sink]) < 1 << 20]
        writes = [fd for fd, data in wait.items() if data and fd not in broken]
        reads, writes, _ = select.select(reads, writes, [], 0.02 if held else None)
        if held and not reads and not writes:
            data = bytes(held[:int(step)])
            del held[:int(step)]
            note(slow, data)
            for way, sink in ways.values():
                if way == slow and sink not in broken:
                    wait[sink] += data
        for fd in writes:
            try:
                del wait[fd][:os.write(fd, wait[fd])]
            except BlockingIOError:
                pass
            except (BrokenPipeError, ConnectionResetError):
                broken.add(fd)
                wait[fd].clear()
        for fd in reads:
            way, sink = ways[fd]
            try:
                data = os.read(fd, 65536)
            except BlockingIOError:
                continue
            if not data:
                ended.add(fd)
                continue
            first = seen[way]
            seen[way] += len(data)
            for which, offset, new in replace:
                if which == way and first <= offset < seen[way]:
                    at = offset - first
                    data = data[:at] + new + data[at + len(new):]
            if way == slow:
                held += data
                continue
            note(way, data)
            if drop and way == "<" and seen[way] >= drop:
                server.kill()
                sys.exit(255)
            if sink not in broken:
                wait[sink] += data
    sys.exit(server.wait())


main()
