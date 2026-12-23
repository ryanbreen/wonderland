"""The mitmproxy addon that stands in for every server (see README.md).

It answers each DNS query with its own address, so every host name leads here. With RECORD
set it forwards each request and records the exchange. Otherwise it replays
/recording.flows and never leaves its network. guest.sh brackets a run with requests to
CONTROL: /begin starts the recording from the top, and /end returns the requests made.
"""
import asyncio
import base64
import json
import os
import time
from collections import defaultdict

from mitmproxy import dns, http, io
from mitmproxy.addons.serverplayback import ServerPlayback

RECORD = bool(os.environ.get("RECORD"))
ALLOW_POST = bool(os.environ.get("ALLOW_POST"))
ADDRESS = os.environ["ADDRESS"]
CONTROL = "control.real-world.invalid"
GAP = 2.0  # seconds between two requests to one host
LIMIT = 20_000_000  # bytes for one script
REFUSALS = {401, 403, 429, 451, 503}


class Replay:
    def __init__(self):
        self.log, self.stopped, self.total = [], None, 0
        self.locks, self.last = defaultdict(asyncio.Lock), {}
        self.playback = ServerPlayback()  # mitmproxy's own matching, without its fallbacks
        self.flows = []
        if RECORD:
            self.file = open("/tmp/recording.flows", "wb")
            self.writer = io.FlowWriter(self.file)
        else:
            with open("/recording.flows", "rb") as f:
                self.flows = list(io.FlowReader(f).stream())
        # The servers that spoke HTTP/2 to a client that offered it, so that the replay does too.
        self.http2 = {f.request.pretty_host for f in self.flows if f.response.http_version == "HTTP/2.0"}

    def dns_request(self, flow):
        question = flow.request.question
        a = question is not None and question.type == dns.types.A
        flow.response = flow.request.succeed(
            [dns.ResourceRecord.A(question.name, dns.IPv4Address(ADDRESS))] if a else [])

    def tls_clienthello(self, data):
        if not RECORD:
            data.context.server.alpn = b"h2" if data.client_hello.sni in self.http2 else b"http/1.1"

    def stop(self, reason):
        self.stopped = self.stopped or reason

    async def request(self, flow):
        r = flow.request
        if r.pretty_host == CONTROL:
            if r.path == "/begin":
                self.log = []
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
            found = self.playback.next_flow(flow)
            entry["known"] = found is not None
            flow.response = found.response.copy() if found else http.Response.make(599, b"not in the recording\n")
            return
        if r.method not in ("GET", "HEAD", "OPTIONS") and not ALLOW_POST:
            self.stop(f"{r.method} {r.pretty_url} needs --allow-post")
        async with self.locks[r.host]:
            if not self.stopped:
                await asyncio.sleep(max(0, self.last.get(r.host, 0) + GAP - time.monotonic()))
                self.last[r.host] = time.monotonic()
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
            self.total += len(flow.response.raw_content or b"")
            if self.total > LIMIT:
                self.stop(f"more than {LIMIT} bytes")
            self.writer.add(flow)
            self.file.flush()

    def error(self, flow):
        # A client that hangs up once it has the answer, as in curl | head, is not a failure.
        if RECORD and not (flow.response and flow.response.timestamp_end):
            self.stop(f"{flow.request.pretty_url}: {flow.error}")


addons = [Replay()]
