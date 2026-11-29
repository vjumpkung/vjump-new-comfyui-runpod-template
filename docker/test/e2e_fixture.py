"""Run a manager in the smoke image against isolated CPU-only fixtures."""

import json
import os
import signal
import ssl
import subprocess
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

FIXTURE_PORT = 18766
GIT_PORT = 18767
MODEL = b"Local E2E model fixture\n"
CANARY = "vjm-fixture-canary-token"


def git(*args, cwd):
    subprocess.run(["git", *args], cwd=cwd, check=True, stdout=subprocess.DEVNULL)


def init_repo(work):
    source = work / "source"
    source.mkdir()
    git("init", "--initial-branch=main", cwd=source)
    (source / "__init__.py").write_text("NODE_CLASS_MAPPINGS = {}\n")
    git("add", "__init__.py", cwd=source)
    git("-c", "user.name=Test", "-c", "user.email=test@example.invalid",
        "commit", "-m", "Fixture node", cwd=source)
    git("clone", "--quiet", "--bare", str(source), "sample-node.git", cwd=work)


def git_tls(work):
    cert = work / "git.pem"
    key = work / "git.key"
    subprocess.run([
        "openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
        "-keyout", str(key), "-out", str(cert), "-days", "1", "-subj", "/CN=127.0.0.1",
        "-addext", "subjectAltName=IP:127.0.0.1",
    ], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    # Only this disposable container and the exact fixture URL trust the fixture CA.
    git("config", "--system", f"http.https://127.0.0.1:{GIT_PORT}/.sslCAInfo",
        str(cert), cwd=work)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(cert, key)
    return context


class Handler(BaseHTTPRequestHandler):
    def do_HEAD(self):
        self.serve_fixture()

    def do_GET(self):
        self.serve_fixture()

    def do_POST(self):
        self.serve_fixture()

    def serve_fixture(self):
        path, _, query = self.path.partition("?")
        if path.startswith("/git/sample-node.git/"):
            self.serve_git(path, query)
            return
        if path == "/fixture.safetensors" and self.command in ("GET", "HEAD"):
            self.send_bytes(MODEL, "application/octet-stream")
            return
        if path == "/pack.json" and self.command == "GET":
            self.send_bytes(json.dumps([{
                "name": "Fixture model",
                "url": f"http://127.0.0.1:{FIXTURE_PORT}/fixture.safetensors",
                "type": "loras",
            }]).encode(), "application/json")
            return
        self.send_error(404)

    def send_bytes(self, body, content_type):
        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def serve_git(self, path, query):
        length = int(self.headers.get("Content-Length", "0"))
        env = {
            **os.environ,
            "GIT_PROJECT_ROOT": str(self.server.work),
            "GIT_HTTP_EXPORT_ALL": "1",
            "PATH_INFO": path.removeprefix("/git"),
            "QUERY_STRING": query,
            "REQUEST_METHOD": self.command,
            "CONTENT_TYPE": self.headers.get("Content-Type", ""),
            "CONTENT_LENGTH": str(length),
            "HTTP_GIT_PROTOCOL": self.headers.get("Git-Protocol", ""),
        }
        result = subprocess.run(
            ["git", "http-backend"], env=env, input=self.rfile.read(length),
            stdout=subprocess.PIPE, check=True,
        )
        headers, _, body = result.stdout.partition(b"\r\n\r\n")
        fields = dict(line.split(b": ", 1) for line in headers.split(b"\r\n"))
        self.send_response(int(fields.pop(b"Status", b"200").split()[0]))
        for key, value in fields.items():
            self.send_header(key.decode(), value.decode())
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, _format, *_args):
        pass


def run(work):
    init_repo(work)
    comfy = work / "comfy"
    outputs = work / "outputs"
    comfy.mkdir()
    outputs.mkdir()
    (outputs / "fixture.txt").write_text("Local E2E output fixture\n")
    catalog = work / "catalog.json"
    catalog.write_text(json.dumps({"Fixture": [{
        "name": "Local model pack",
        "url": f"http://127.0.0.1:{FIXTURE_PORT}/pack.json",
    }]}))
    manager_env = {
        **os.environ,
        "HOST": "0.0.0.0",
        "PORT": "8000",
        "MANAGER_INTERNAL_PORT": "8010",
        "MANAGER_AUTH_TOKEN": CANARY,
        "COMFYUI_PATH": str(comfy),
        "COMFY_READY_TIMEOUT_SECS": "15",
        "CMD": "python3 -u /opt/smoke/fake_comfy.py",
        "PROGRAM_LOG": str(work / "comfy.log"),
        "LOG_PATH": str(work / "manager.log"),
        "ENABLE_CF_TUNNEL": "0",
        "RESOURCE_PATH": str(work / "models"),
        "OUTPUT_PATH": str(outputs),
        "STATE_DIR": str(work / "state"),
        "MODEL_PACKS_URL": catalog.as_uri(),
    }
    with (
        ThreadingHTTPServer(("127.0.0.1", FIXTURE_PORT), Handler) as model_server,
        ThreadingHTTPServer(("127.0.0.1", GIT_PORT), Handler) as git_server,
    ):
        context = git_tls(work)
        git_server.socket = context.wrap_socket(git_server.socket, server_side=True)
        for fixture in (model_server, git_server):
            fixture.work = work
            threading.Thread(target=fixture.serve_forever, daemon=True).start()
        with subprocess.Popen(["vjump-manager", "serve"], env=manager_env) as manager:
            signal.signal(signal.SIGTERM, lambda *_: manager.terminate())
            return manager.wait()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="vjump-e2e-") as directory:
        raise SystemExit(run(Path(directory)))
