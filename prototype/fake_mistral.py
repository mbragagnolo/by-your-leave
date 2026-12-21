"""A stand-in for Mistral's chat API: records every request, answers with a
fixed reply. Throwaway spike for #116.

    python fake_mistral.py PORT LOGFILE [REPLY]
"""
import json
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PORT = int(sys.argv[1])
LOG = sys.argv[2]
REPLY = sys.argv[3] if len(sys.argv) > 3 else "PONG"
MODE = {"status": 200}


def log(entry):
    with open(LOG, "a", encoding="utf-8") as f:
        f.write(json.dumps(entry) + "\n")


class H(BaseHTTPRequestHandler):
    def _body(self):
        n = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(n) if n else b""
        try:
            return json.loads(raw)
        except Exception:
            return raw.decode("utf-8", "replace")

    def do_GET(self):
        log({"method": "GET", "path": self.path, "headers": dict(self.headers)})
        if self.path.rstrip("/").endswith("/models"):
            out = {"object": "list", "data": [{"id": "fake-model", "object": "model"}]}
        else:
            out = {}
        self._json(200, out)

    def do_POST(self):
        body = self._body()
        log({"method": "POST", "path": self.path, "headers": dict(self.headers), "body": body})
        status = int(open(LOG + ".status").read()) if _exists(LOG + ".status") else 200
        if status != 200:
            msg = open(LOG + ".msg").read() if _exists(LOG + ".msg") else "error"
            self._json(status, {"object": "error", "message": msg, "type": "error", "code": str(status)})
            return
        stream = isinstance(body, dict) and body.get("stream")
        import os
        tc_file = LOG + ".toolcall"
        if os.path.exists(tc_file) and not os.path.exists(tc_file + ".done"):
            open(tc_file + ".done", "w").close()
            calls = json.loads(open(tc_file).read())
            tcs = [{"index": i, "id": f"call{i}", "type": "function", "function": {"name": n, "arguments": json.dumps(a)}} for i, (n, a) in enumerate(calls)]
            base = {"id": "cmpl-t", "object": "chat.completion.chunk", "created": int(time.time()), "model": "fake-model-2612"}
            if stream:
                self.send_response(200); self.send_header("Content-Type", "text/event-stream"); self.end_headers()
                for c in [{**base, "choices": [{"index": 0, "delta": {"role": "assistant", "content": "", "tool_calls": tcs}, "finish_reason": None}]},
                          {**base, "choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}], "usage": {"prompt_tokens": 100, "completion_tokens": 20, "total_tokens": 120}}]:
                    self.wfile.write(f"data: {json.dumps(c)}\n\n".encode())
                self.wfile.write(b"data: [DONE]\n\n")
            else:
                self._json(200, {**base, "object": "chat.completion", "choices": [{"index": 0, "message": {"role": "assistant", "content": "", "tool_calls": [{k: v for k, v in t.items() if k != "index"} for t in tcs]}, "finish_reason": "tool_calls"}], "usage": {"prompt_tokens": 100, "completion_tokens": 20, "total_tokens": 120}})
            return
        usage = {"prompt_tokens": 123, "completion_tokens": 7, "total_tokens": 130}
        if stream:
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            base = {"id": "cmpl-1", "object": "chat.completion.chunk", "created": int(time.time()), "model": "fake-model-2612"}
            chunks = [
                {**base, "choices": [{"index": 0, "delta": {"role": "assistant", "content": ""}, "finish_reason": None}]},
                {**base, "choices": [{"index": 0, "delta": {"content": REPLY}, "finish_reason": None}]},
                {**base, "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": usage},
            ]
            for c in chunks:
                self.wfile.write(f"data: {json.dumps(c)}\n\n".encode())
            self.wfile.write(b"data: [DONE]\n\n")
        else:
            self._json(200, {
                "id": "cmpl-1", "object": "chat.completion", "created": int(time.time()), "model": "fake-model-2612",
                "choices": [{"index": 0, "message": {"role": "assistant", "content": REPLY}, "finish_reason": "stop"}],
                "usage": usage,
            })

    def _json(self, status, obj):
        data = json.dumps(obj).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *a):
        pass


def _exists(p):
    import os
    return os.path.exists(p)


ThreadingHTTPServer(("127.0.0.1", PORT), H).serve_forever()
