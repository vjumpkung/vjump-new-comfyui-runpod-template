"""Serve a local resource list and payload for the container boot smoke test."""

import json
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

work = Path(sys.argv[1])
payload = b"PH3 boot download fixture\n"


class Handler(BaseHTTPRequestHandler):
    def do_HEAD(self):
        self.respond()

    def do_GET(self):
        self.respond()

    def respond(self):
        if self.path == "/models.json":
            if self.command == "GET":
                with (work / "boot-import-requests").open("a") as requests:
                    requests.write("import\n")
            body = json.dumps(
                [{"name": "Boot fixture", "url": base + "/boot-fixture.safetensors", "type": "loras"}]
            ).encode()
            content_type = "application/json"
        elif self.path == "/boot-fixture.safetensors":
            body = payload
            content_type = "application/octet-stream"
        else:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if self.command == "GET":
            self.wfile.write(body)

    def log_message(self, format, *args):
        pass


with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
    base = f"http://127.0.0.1:{server.server_port}"
    (work / "fixture-url").write_text(base)
    server.serve_forever()
