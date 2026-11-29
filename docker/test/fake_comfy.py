#!/usr/bin/env python3
"""A CPU-only ComfyUI readiness endpoint for lifecycle tests."""

import json
import os
import signal
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path != "/system_stats":
            self.send_error(404)
            return

        if ready_file and not Path(ready_file).is_file():
            self.send_error(503, "Waiting for the smoke test to release readiness")
            return

        body = json.dumps({"system": {}, "devices": [], "pid": os.getpid()}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, _format, *_args):
        pass


def crash(_signum, _frame):
    print("fake ComfyUI crashing", flush=True)
    raise SystemExit(42)


if __name__ == "__main__":
    ready_file = os.environ.get("FAKE_COMFY_READY_FILE")
    signal.signal(signal.SIGUSR1, crash)
    with HTTPServer(("127.0.0.1", int(os.environ.get("COMFY_PORT", "8188"))), Handler) as server:
        print("fake ComfyUI booting\rfake ComfyUI listening", flush=True)
        server.serve_forever()
