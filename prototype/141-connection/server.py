"""Spike server for #141: does the phone app's own long-lived connection hold?

Throwaway (prototype/). Stands in for the network dashboard's event stream:
  GET  /events?last=N  server-sent events: ": keepalive <ms>" every --keepalive
                       seconds while idle (the brief's keepalive), and a "test"
                       event every --interval seconds. Events after N are
                       replayed first, marked replay, as the app's catch-up.
  GET  /time           {"ms": <server clock>}, for the phone's clock offset.
  POST /log            the phone's log file, saved beside the server's log.
  GET  /app.apk        the spike app, for installing from the phone's browser.

Run (stdlib only):  py -3.11 -I server.py --host <address> --out <folder> --apk <apk>
Every line it logs is JSON with "t" in ms since the epoch.
"""

import argparse
import json
import os
import queue
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

LOCK = threading.Lock()
STREAMS = {}  # stream number -> queue
EVENTS = []  # every test event sent
LOG = None
ARGS = None
NEXT_STREAM = [0]


def now():
    return int(time.time() * 1000)


def log(ev, **kw):
    line = json.dumps({"t": now(), "ev": ev, **kw})
    with LOCK:
        LOG.write(line + "\n")
        LOG.flush()
    print(line, flush=True)


def broadcaster(n):
    while True:
        time.sleep(ARGS.interval)
        n += 1
        event = {"id": n, "sent_ms": now()}
        with LOCK:
            EVENTS.append(event)
            targets = list(STREAMS.items())
        for _, q in targets:
            q.put(event)
        log("sent", id=n, streams=[s for s, _ in targets])


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_GET(self):
        url = urlparse(self.path)
        if url.path == "/time":
            self.reply(200, "application/json", json.dumps({"ms": now()}).encode())
        elif url.path == "/app.apk" and ARGS.apk:
            with open(ARGS.apk, "rb") as f:
                body = f.read()
            log("apk_served", peer=self.client_address[0], bytes=len(body))
            self.reply(200, "application/vnd.android.package-archive", body)
        elif url.path == "/events":
            self.events(int(parse_qs(url.query).get("last", ["0"])[0]))
        else:
            self.reply(404, "text/plain", b"not found")

    def do_POST(self):
        if urlparse(self.path).path != "/log":
            return self.reply(404, "text/plain", b"not found")
        body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        name = os.path.join(ARGS.out, "phone-%d.jsonl" % now())
        with open(name, "wb") as f:
            f.write(body)
        log("log_received", file=os.path.basename(name), bytes=len(body))
        self.reply(200, "text/plain", b"saved")

    def reply(self, code, kind, body):
        self.send_response(code)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def events(self, last):
        q = queue.Queue()
        with LOCK:
            NEXT_STREAM[0] += 1
            number = NEXT_STREAM[0]
            missed = [e for e in EVENTS if e["id"] > last]
            STREAMS[number] = q
        log("stream_open", stream=number, peer=self.client_address[0], last=last, replay=len(missed))
        reason = "?"
        try:
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Cache-Control", "no-cache")
            self.end_headers()
            for e in missed:
                self.send_event(dict(e, replay=True))
            while True:
                try:
                    e = q.get(timeout=ARGS.keepalive)
                    self.send_event(dict(e, replay=False))
                except queue.Empty:
                    self.wfile.write(b": keepalive %d\n\n" % now())
                    self.wfile.flush()
        except Exception as e:  # the phone went away
            reason = "%s: %s" % (type(e).__name__, e)
        finally:
            with LOCK:
                STREAMS.pop(number, None)
            log("stream_closed", stream=number, reason=reason)

    def send_event(self, e):
        self.wfile.write(b"event: test\ndata: " + json.dumps(e).encode() + b"\n\n")
        self.wfile.flush()


def main():
    global LOG, ARGS
    p = argparse.ArgumentParser()
    p.add_argument("--host", default="127.0.0.1")
    p.add_argument("--port", type=int, default=8124)
    p.add_argument("--interval", type=float, default=900)
    p.add_argument("--keepalive", type=float, default=25)
    p.add_argument("--out", required=True)
    p.add_argument("--apk")
    ARGS = p.parse_args()
    os.makedirs(ARGS.out, exist_ok=True)
    path = os.path.join(ARGS.out, "server.jsonl")
    # After a restart, number on from the last event sent, so the phone's
    # "last" still means something.
    first = 0
    if os.path.exists(path):
        with open(path, encoding="utf-8") as f:
            for line in f:
                e = json.loads(line)
                if e.get("ev") == "sent":
                    first = max(first, e["id"])
    LOG = open(path, "a", encoding="utf-8")
    server = ThreadingHTTPServer((ARGS.host, ARGS.port), Handler)
    server.daemon_threads = True
    log("server_start", first=first, port=ARGS.port, interval=ARGS.interval, keepalive=ARGS.keepalive, pid=os.getpid())
    threading.Thread(target=broadcaster, args=(first,), daemon=True).start()
    server.serve_forever()


if __name__ == "__main__":
    main()
