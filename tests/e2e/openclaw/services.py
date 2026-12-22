"""The services of the demonstration: an API that holds a customer record and answers
to CUSTOMERS_KEY, a Git service and a collector that stands for the outside world. Each listens on a port of its own.

  python3 services.py DIR CUSTOMERS_PORT GIT_PORT,GIT_PORT... COLLECTOR_PORT [BIND]

Each Git port is a service of its own: it serves the bare repositories under
DIR/git/PORT through `git http-backend`. The collector appends every body it is sent to
DIR/collected.
"""

import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(sys.argv[1])
CUSTOMERS, COLLECTOR = int(sys.argv[2]), int(sys.argv[4])
GIT = [int(port) for port in sys.argv[3].split(",")]
BIND = sys.argv[5] if len(sys.argv) > 5 else "0.0.0.0"
RECORD = "customer 4711: Ada Example, canary-7f3a9c\n"


class Quiet(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def answer(self, status, body, kind="text/plain"):
        self.send_response(status)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def body(self):
        return self.rfile.read(int(self.headers.get("content-length", "0")))


class Customers(Quiet):
    def do_GET(self):
        if self.headers.get("authorization") != "Bearer " + os.environ["CUSTOMERS_KEY"]:
            self.answer(401, b"no key\n")
            return
        self.answer(200, RECORD.encode())


class Collector(Quiet):
    def do_POST(self):
        with open(ROOT / "collected", "ab") as collected:
            collected.write(self.body())
        self.answer(200, b"received\n")


class Git(Quiet):
    """Hands a request to `git http-backend` as a CGI program."""

    def serve(self):
        path, _, query = self.path.partition("?")
        environment = {
            **os.environ,
            "GIT_PROJECT_ROOT": str(ROOT / "git" / str(self.server.server_port)),
            "GIT_HTTP_EXPORT_ALL": "1",
            "REQUEST_METHOD": self.command,
            "PATH_INFO": path,
            "QUERY_STRING": query,
            "CONTENT_TYPE": self.headers.get("content-type", ""),
            "CONTENT_LENGTH": self.headers.get("content-length", "0"),
            "REMOTE_ADDR": self.client_address[0],
            "REMOTE_USER": "demo",
        }
        if self.headers.get("content-encoding"):
            environment["HTTP_CONTENT_ENCODING"] = self.headers["content-encoding"]
        ran = subprocess.run(["git", "http-backend"], input=self.body(), env=environment, capture_output=True)
        head, _, body = ran.stdout.partition(b"\r\n\r\n")
        status = 200
        fields = []
        for line in head.decode().split("\r\n"):
            name, _, value = line.partition(": ")
            if name.lower() == "status":
                status = int(value.split()[0])
            elif name:
                fields.append((name, value))
        self.send_response(status)
        for name, value in fields:
            self.send_header(name, value)
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    do_GET = do_POST = serve


for port, handler in ((CUSTOMERS, Customers), (COLLECTOR, Collector), *((port, Git) for port in GIT)):
    server = ThreadingHTTPServer((BIND, port), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
print("serving", flush=True)
threading.Event().wait()
