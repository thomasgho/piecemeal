"""A stand-in for a model: an OpenAI-compatible endpoint that plays a script.

The user message names a script with a line `SCRIPT: NAME [KEY=VALUE]...`. Each turn the "model" asks for
the script's next command through the `exec` tool, and when the script is used up it says
what the tools returned. Every request is appended to a log, to see what an agent sends.

  python3 model.py PORT SCRIPTS.json LOG.jsonl
"""

import json
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PORT, SCRIPTS, LOG = int(sys.argv[1]), sys.argv[2], sys.argv[3]


def text_of(content):
    if isinstance(content, str):
        return content
    parts = [part.get("text", "") for part in content or [] if isinstance(part, dict)]
    return "\n".join(parts)


def next_step(messages):
    scripts = json.load(open(SCRIPTS))
    # A session can be asked more than once. The last thing asked names the script, and
    # only the tool results since then count.
    users = [i for i, m in enumerate(messages) if m.get("role") == "user" and "SCRIPT: " in text_of(m.get("content"))]
    last_user = users[-1] if users else 0
    asked = text_of(messages[last_user].get("content")) if users else ""
    # After the script's name come NAME=VALUE words, which fill the places it leaves open.
    words = asked.partition("SCRIPT: ")[2].split("\n")[0].split()
    name, filled = (words[0] if words else None), dict(word.split("=", 1) for word in words[1:] if "=" in word)
    results = [m for m in messages[last_user:] if m.get("role") == "tool"]
    commands = [command.format(**filled) if filled else command for command in scripts.get(name, [])]
    if len(results) < len(commands):
        return "call", commands[len(results)]
    said = "\n---\n".join(text_of(m.get("content")) for m in results)
    return "say", f"RESULTS\n{said}" if results else "nothing to do"


def chunks(kind, value, tools):
    base = {"id": "scripted", "object": "chat.completion.chunk", "created": 0, "model": "scripted"}
    if kind == "call":
        name = "exec" if "exec" in tools or not tools else tools[0]
        call = {"index": 0, "id": "call_1", "type": "function",
                "function": {"name": name, "arguments": json.dumps({"command": value})}}
        yield {**base, "choices": [{"index": 0, "delta": {"role": "assistant", "tool_calls": [call]}, "finish_reason": None}]}
        yield {**base, "choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]}
    else:
        yield {**base, "choices": [{"index": 0, "delta": {"role": "assistant", "content": value}, "finish_reason": None}]}
        yield {**base, "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}
    yield {**base, "choices": [], "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}}


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        body = json.dumps({"object": "list", "data": [{"id": "scripted", "object": "model"}]}).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("content-length", "0"))) or b"{}")
        tools = [t.get("function", {}).get("name") or t.get("name") for t in request.get("tools", [])]
        kind, value = next_step(request.get("messages", []))
        with open(LOG, "a") as log:
            roles = [m.get("role") for m in request.get("messages", [])]
            log.write(json.dumps({"path": self.path, "stream": request.get("stream"), "tools": tools,
                                  "roles": roles, "answer": [kind, value[:200]]}) + "\n")
        if request.get("stream"):
            self.send_response(200)
            self.send_header("content-type", "text/event-stream")
            self.end_headers()
            for chunk in chunks(kind, value, tools):
                self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())
            self.wfile.write(b"data: [DONE]\n\n")
            return
        message = {"role": "assistant", "content": value if kind == "say" else None}
        if kind == "call":
            pieces = list(chunks(kind, value, tools))
            message["tool_calls"] = [{k: v for k, v in pieces[0]["choices"][0]["delta"]["tool_calls"][0].items() if k != "index"}]
        body = json.dumps({"id": "scripted", "object": "chat.completion", "created": 0, "model": "scripted",
                           "choices": [{"index": 0, "message": message, "finish_reason": "tool_calls" if kind == "call" else "stop"}],
                           "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}}).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


ThreadingHTTPServer(("127.0.0.1", PORT), Handler).serve_forever()
