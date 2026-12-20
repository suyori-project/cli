"""Isolated TLS terminator for the Public gateway and Ops, plus an upstream test peer for the real tracker."""

import hmac
import http.client
import json
import secrets
import ssl
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

FILES = Path("/run/edge")
MAX_BODY = 48 * 1024 * 1024
ACCESS = secrets.token_urlsafe(32)


class Listener(ThreadingHTTPServer):
    def handle_error(self, request, client_address):
        # Never expose headers or request bodies, even on client disconnect.
        pass


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, status, body, content_type="application/json"):
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def body(self):
        if self.headers.get("Transfer-Encoding", "").lower() == "chunked":
            return self.chunks()
        size = int(self.headers.get("Content-Length", "0"))
        if not 0 <= size <= MAX_BODY:
            raise ValueError
        return self.rfile.read(size)

    def chunks(self):
        remaining = MAX_BODY
        hold = Path("/tmp/hold-import")
        while True:
            size = int(self.rfile.readline(128), 16)
            if not 0 <= size <= remaining:
                raise ValueError
            if not size:
                if self.rfile.read(2) != b"\r\n":
                    raise ValueError
                return
            # Stop before the end of one large import so the driver can
            # expire a session while the gateway is forwarding the upload.
            if (
                self.path.endswith("/ImportUserData")
                and MAX_BODY - remaining >= 1024 * 1024
                and hold.exists()
            ):
                Path("/tmp/import-held").touch()
                deadline = time.monotonic() + 25
                while hold.exists():
                    if time.monotonic() > deadline:
                        raise TimeoutError
                    time.sleep(0.05)
            remaining -= size
            yield self.rfile.read(size)
            if self.rfile.read(2) != b"\r\n":
                raise ValueError


class Proxy(Handler):
    def do_POST(self):
        self.connection.settimeout(45)
        ops = self.server.server_port == 9443
        access = self.headers.get("Authorization", "")
        headers = {
            "Content-Type": self.headers["Content-Type"],
            "Connect-Protocol-Version": "1",
        }
        if ops:
            if not self.path.startswith("/suyori.ops.v1.OpsService/"):
                return self.reply(404, b"")
            if not hmac.compare_digest(access, "Bearer " + (FILES / "ops").read_text()):
                return self.reply(401, b'{"code":"unauthenticated"}')
        else:
            if not self.path.startswith("/suyori.api.v1."):
                return self.reply(404, b"")
            # Core itself must validate the session, including negative tests.
            headers["Authorization"] = access
        upstream = "core:9090" if ops else "web:8080"
        connection = http.client.HTTPConnection(upstream, timeout=45)
        try:
            # http.client keeps streamed uploads chunked when given an iterator.
            connection.request("POST", self.path, self.body(), headers)
            response = connection.getresponse()
            data = response.read(MAX_BODY + 1)
            if len(data) > MAX_BODY:
                return self.reply(502, b"")
            if self.path.endswith("/ExportUserData") and Path("/tmp/truncate").exists():
                data = data[:-1]
            if self.path.endswith("/ImportUserData"):
                Path("/tmp/imported").touch()
            self.reply(response.status, data, response.getheader("Content-Type"))
        finally:
            connection.close()


class Provider(Handler):
    def do_POST(self):
        def send(data):
            self.reply(200, json.dumps(data).encode())

        payload = self.body()
        body = json.loads(payload if isinstance(payload, bytes) else b"".join(payload))
        if self.path == "/token":
            if (
                body.get("client_secret") != (FILES / "client_secret").read_text()
                or body.get("code") != (FILES / "code").read_text()
                or body.get("redirect_uri") != "https://edge:8443/callback"
                or body.get("grant_type") != "authorization_code"
            ):
                return self.reply(401, b"")
            return send({"access_token": ACCESS, "expires_in": 3600})
        query = body.get("query", "")
        if "HealthPing" in query:
            return send({"data": {"__typename": "Query"}})
        if self.headers.get("Authorization") != "Bearer " + ACCESS:
            return self.reply(401, b"")
        if "ViewerInfo" in query:
            return send({"data": {"Viewer": {"id": 51, "name": "Tester", "updatedAt": 10}}})
        if "MediaListCollection" in query:
            with Path("/tmp/pulls").open("a") as out:
                out.write("pull\n")
            collection = {
                "hasNextChunk": False,
                "lists": [{"name": "Watching", "isCustomList": False, "entries": []}],
            }
            return send({"data": {"MediaListCollection": collection}})
        self.reply(400, b"")


context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain(FILES / "server.crt", FILES / "server.key")
for port in (8443, 9443):
    server = Listener(("0.0.0.0", port), Proxy)
    server.socket = context.wrap_socket(server.socket, server_side=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()
Listener(("0.0.0.0", 4000), Provider).serve_forever()
