"""The mitmproxy addon that stands in for every server (see README.md).

It answers a DNS query for a host that exists with its own address, so every such name leads
here. With RECORD set it forwards each request and records the exchange. Otherwise it replays
/recording.flows, or answers from the table /fixture/fixture.tsv, and never leaves its network. guest.sh brackets a run with requests to
CONTROL: /begin starts the recording from the top, and /end returns the requests made.
"""
import asyncio
import base64
import ftplib
import json
import os
import posixpath
import time
from collections import defaultdict

from mitmproxy import connection, dns, http, io
from mitmproxy.addons.serverplayback import ServerPlayback

RECORD = bool(os.environ.get("RECORD"))
ALLOW_POST = bool(os.environ.get("ALLOW_POST"))
ADDRESS = os.environ["ADDRESS"]
HIDDEN = os.environ.get("HIDDEN", "").encode()  # our public address, which some servers send back
CONTROL = "control.real-world.invalid"
GAP = 2.0  # seconds between two requests to one host
LIMIT = 20_000_000  # bytes for one script
REFUSALS = {401, 403, 429, 451, 503}


def fixture():
    """The flows of /fixture/fixture.tsv, whose lines hold a method, an address, a status, a type, the file with the
    body, and any headers, with a tab between them, and - for no type or body. The answers of lines with the same
    method and address come in their order, and the last one stays."""
    for line in open("/fixture/fixture.tsv", encoding="utf-8"):
        if line.strip() and not line.startswith("#"):
            method, url, status, kind, body, *headers = line.rstrip("\n").split("\t")
            flow = http.HTTPFlow(connection.Client(peername=("client", 0), sockname=("proxy", 0)), connection.Server(address=None))
            flow.request = http.Request.make(method, url)
            fields = [tuple(header.split(": ", 1)) for header in headers] + ([("content-type", kind)] if kind != "-" else [])
            content = b"" if body == "-" else open(f"/fixture/{body}", "rb").read()
            flow.response = http.Response.make(int(status), content, tuple((k.encode(), v.encode()) for k, v in fields))
            flow.response.http_version = "HTTP/2.0" if url.startswith("https:") else "HTTP/1.1"
            yield flow


class Replay:
    def __init__(self):
        self.log, self.stopped, self.total = [], None, 0
        self.fixture, self.last_answers = not RECORD and os.path.exists("/fixture"), {}
        self.locks, self.last = defaultdict(asyncio.Lock), {}
        self.asked = None  # the last name looked up: an FTP client does not say which host it wants
        self.playback = ServerPlayback()  # mitmproxy's own matching, without its fallbacks
        self.flows = []
        if RECORD:
            self.file = open("/tmp/recording.flows", "wb")
            self.writer = io.FlowWriter(self.file)
        elif self.fixture:
            self.flows = list(fixture())
        else:
            with open("/recording.flows", "rb") as f:
                self.flows = list(io.FlowReader(f).stream())
        # The servers that spoke HTTP/2 to a client that offered it, so that the replay does too.
        self.http2 = {f.request.pretty_host for f in self.flows if f.response.http_version == "HTTP/2.0"}
        self.hosts = {CONTROL, *(f.request.pretty_host for f in self.flows)}
        self.files = {(f.request.host, f.request.path): f.response.content for f in self.flows if f.request.port == 21}

    async def running(self):
        self.server = await asyncio.start_server(self.ftp, "0.0.0.0", 21)

    async def dns_request(self, flow):
        question = flow.request.question
        name = question.name.rstrip(".")
        if RECORD and name not in self.hosts:
            try:
                await asyncio.get_running_loop().getaddrinfo(name, 443)
                self.hosts.add(name)
            except OSError:
                pass
        if name not in self.hosts:
            flow.response = flow.request.fail(dns.response_codes.NXDOMAIN)
            return
        self.asked = name
        a = question.type == dns.types.A
        flow.response = flow.request.succeed(
            [dns.ResourceRecord.A(question.name, dns.IPv4Address(ADDRESS))] if a else [])

    def tls_clienthello(self, data):
        if not RECORD:
            data.context.server.alpn = b"h2" if data.client_hello.sni in self.http2 else b"http/1.1"

    def stop(self, reason):
        self.stopped = self.stopped or reason

    async def turn(self, host):
        """Wait until HOST may be asked again."""
        async with self.locks[host]:
            if not self.stopped:
                await asyncio.sleep(max(0, self.last.get(host, 0) + GAP - time.monotonic()))
                self.last[host] = time.monotonic()

    def count(self, size):
        self.total += size
        if self.total > LIMIT:
            self.stop(f"more than {LIMIT} bytes")

    def keep(self, flow):
        """Record FLOW, with a documentation address (RFC 5737) in place of ours."""
        if HIDDEN:
            r = flow.response
            r.headers.fields = tuple((k, v.replace(HIDDEN, b"192.0.2.1")) for k, v in r.headers.fields)
            if HIDDEN in (r.content or b""):
                r.content = r.content.replace(HIDDEN, b"192.0.2.1")
        self.writer.add(flow)
        self.file.flush()

    async def ftp_file(self, host, path):
        """A file from an FTP server, or None. The recording holds it as an exchange on port 21."""
        if RECORD and (host, path) not in self.files:
            def fetch():
                parts = []
                with ftplib.FTP(host, timeout=60) as ftp:
                    ftp.login()
                    ftp.retrbinary(f"RETR {path}", parts.append)
                return b"".join(parts)

            await self.turn(host)
            if self.stopped:
                return None
            try:
                self.files[host, path] = await asyncio.to_thread(fetch)
            except ftplib.all_errors as error:
                self.stop(f"ftp://{host}{path}: {error}")
                return None
            self.count(len(self.files[host, path]))
            flow = http.HTTPFlow(connection.Client(peername=("client", 0), sockname=("proxy", 21)),
                                 connection.Server(address=(host, 21)))
            flow.request = http.Request.make("RETR", f"http://{host}:21{path}")
            flow.response = http.Response.make(200, self.files[host, path])
            self.keep(flow)
        return self.files.get((host, path))

    async def ftp(self, reader, writer):
        """One FTP session: as much of RFC 959 and RFC 2428 as an anonymous download needs."""
        host, folder, data, passive = self.asked, "/", None, None
        reply = "220 ready"
        while reply:
            writer.write(reply.encode() + b"\r\n")
            await writer.drain()
            line = (await reader.readline()).decode("utf-8", "replace").rstrip("\r\n")
            command, _, argument = line.partition(" ")
            if not command:
                break
            entry = {"line": f"{command} ftp://{host}/ {argument}", "headers": [], "body": "", "known": True}
            self.log.append(entry)
            path = posixpath.normpath(posixpath.join(folder, argument))
            reply = {"USER": "331 any password", "PASS": "230 logged in", "SYST": "215 UNIX Type: L8",
                     "TYPE": "200 done", "PWD": f'257 "{folder}"', "QUIT": "221 goodbye"}.get(command, "502 not here")
            if command == "CWD":
                folder, reply = path, "250 done"
            elif command in ("PASV", "EPSV"):
                data = asyncio.get_running_loop().create_future()
                passive = await asyncio.start_server(lambda _, w, d=data: d.set_result(w), ADDRESS, 0)
                port = passive.sockets[0].getsockname()[1]
                where = ",".join([*ADDRESS.split("."), str(port >> 8), str(port & 255)])
                reply = f"229 passive (|||{port}|)" if command == "EPSV" else f"227 passive ({where})"
            elif command in ("SIZE", "RETR"):
                content = await self.ftp_file(host, path)
                entry["known"] = content is not None
                if content is None or (command == "RETR" and data is None):
                    reply = "550 no such file"
                elif command == "SIZE":
                    reply = f"213 {len(content)}"
                else:
                    writer.write(f"150 {len(content)} bytes follow\r\n".encode())
                    channel = await data
                    channel.write(content)
                    await channel.drain()
                    channel.close()
                    passive.close()
                    data, reply = None, "226 sent"
            if command == "QUIT":
                writer.write(reply.encode() + b"\r\n")
                break
        writer.close()

    async def request(self, flow):
        r = flow.request
        if r.pretty_host == CONTROL:
            if r.path == "/begin":
                self.log, self.last_answers = [], {}
                self.playback.load_flows(self.flows)
            body = json.dumps({"stopped": self.stopped, "requests": self.log})
            flow.response = http.Response.make(200, body, {"Connection": "close"})
            return
        entry = {
            "line": f"{r.method} {r.scheme}://{r.pretty_host}{r.path} {r.http_version}",
            "headers": [[base64.b64encode(k).decode(), base64.b64encode(v).decode()] for k, v in r.headers.fields],
            "body": base64.b64encode(r.raw_content or b"").decode(), "known": True}
        self.log.append(entry)
        r.host, r.port = r.pretty_host, 443 if r.scheme == "https" else 80
        if not RECORD:
            found = self.playback.next_flow(flow) or self.last_answers.get((r.method, r.url))
            if self.fixture:
                self.last_answers[r.method, r.url] = found
            entry["known"] = found is not None
            flow.response = found.response.copy() if found else http.Response.make(599, b"not in the recording\n")
            # HTTP/2 needs neither header to end a body. A server that speaks HTTP/1.1 sends one of them.
            if r.http_version == "HTTP/1.1" and found and found.response.http_version == "HTTP/2.0":
                bodiless = r.method == "HEAD" or flow.response.status_code in (204, 304)
                if not bodiless and not {"content-length", "transfer-encoding"} & {k.lower() for k in flow.response.headers}:
                    flow.response.headers["transfer-encoding"] = "chunked"
            return
        if r.method not in ("GET", "HEAD", "OPTIONS") and not ALLOW_POST:
            self.stop(f"{r.method} {r.pretty_url} needs --allow-post")
        await self.turn(r.host)
        if self.stopped:
            entry["known"] = False
            flow.kill()

    def responseheaders(self, flow):
        if RECORD and flow.request.pretty_host != CONTROL:
            if flow.response.status_code in REFUSALS:
                self.stop(f"{flow.request.pretty_host} answered {flow.response.status_code}")
            if self.total + int(flow.response.headers.get("content-length", 0)) > LIMIT:
                self.stop(f"more than {LIMIT} bytes")
                flow.kill()

    def response(self, flow):
        if RECORD and flow.request.pretty_host != CONTROL:
            self.count(len(flow.response.raw_content or b""))
            self.keep(flow)

    def error(self, flow):
        # A client that hangs up once it has the answer, as in curl | head, is not a failure.
        if RECORD and not (flow.response and flow.response.timestamp_end):
            self.stop(f"{flow.request.pretty_url}: {flow.error}")


addons = [Replay()]
