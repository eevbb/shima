"""A fake OpenAI-compatible provider for tests.

Streams a fixed markdown reply word by word; asked to "think it over", it
reasons first; asked for a "regex test", it streams a block for a display
regex to hide ("regex slide N": the block closes N ms
after the reply starts). A connection test it answers in one piece, and a request
for a summary with SUMMARY. Usage:
    python mock_provider.py PORT [DELAY_SECONDS]
"""
import json
import re
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

REPLY = (
    '*She looks up from the map.* "You made it," she says. "I was starting to worry."\n\n'
    "The road ahead splits in two:\n\n"
    "1. The **mountain pass**, short but cold.\n"
    "2. The ~~old~~ river road, long and <mark>safe</mark>.\n\n"
    '"Which one?" she asks, tapping the map. ' + "She waits. " * 40
)
SUMMARY = "They met on the road, argued about the way, and chose the mountain pass."
THOUGHTS = "Two roads. The pass is quicker, but it's cold up there and night is coming. " * 3


class Handler(BaseHTTPRequestHandler):
    def log_message(self, fmt, *args):
        pass

    def do_GET(self):
        if self.path == "/last":
            # The last chat request, for checks of what a reply was written from.
            body = LAST[0]
            self.send_response(200)
            self.send_header("content-type", "application/json")
            self.send_header("content-length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if self.path == "/model-lists":
            # How many times the model list was asked for.
            body = str(LISTED[0]).encode()
            self.send_response(200)
            self.send_header("content-length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        LISTED[0] += 1
        # A long list, the real ones in the middle, to see the picker open
        # around the picked one.
        models = [f"filler-{i:02}" for i in range(40)] + ["mock-large", "mock-small", "other-model"] + [f"zfill-{i:02}" for i in range(40)]
        body = json.dumps({"data": [{"id": m} for m in models]}).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("content-length", 0)))
        if b"Summarize this part of a story" in body:
            # Not kept as the last request: that's a reply's, for the checks.
            self.send_response(200)
            self.send_header("content-type", "text/event-stream")
            self.end_headers()
            chunk = {"choices": [{"delta": {"content": SUMMARY}, "finish_reason": "stop"}]}
            self.wfile.write(f"data: {json.dumps(chunk)}\n\ndata: [DONE]\n\n".encode())
            return
        LAST[0] = body
        if b"connection test" in LAST[0]:
            body = json.dumps({"choices": [{"message": {"role": "assistant", "content": "Hello there!"},
                                            "finish_reason": "stop"}],
                               "usage": {"prompt_tokens": 20, "completion_tokens": 3}}).encode()
            self.send_response(200)
            self.send_header("content-type", "application/json")
            self.send_header("content-length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        try:
            if b"think it over" in LAST[0]:
                for word in THOUGHTS.split(" "):
                    chunk = {"choices": [{"delta": {"reasoning_content": word + " "}}]}
                    self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())
                    self.wfile.flush()
                    time.sleep(DELAY)
            words = REPLY.split(" ")
            if b"regex test" in LAST[0]:
                # A block a display regex hides once it's closed: the reply
                # grows, then shrinks all at once, then grows again.
                words = (["Before", "the", "block."] + ["[hide]"]
                         + [f"Hidden line {i}.\n\n" for i in range(40)] + ["[/hide]"]
                         + ["After", "the", "block."] * 40)
            slide = re.findall(rb"regex (?:slide (\d+)|test)", LAST[0])[-1:]
            if slide and slide[0]:
                # The same, all while the list still slides to the reply.
                wait = int(slide[0]) / 1000 / 8
                for i in range(8):
                    text = ("Before the block. [hide]" if i == 0 else "") + f"Hidden line {i}.\n\n" * 5
                    self.wfile.write(f"data: {json.dumps({'choices': [{'delta': {'content': text}}]})}\n\n".encode())
                    self.wfile.flush()
                    time.sleep(wait)
                words = ["[/hide]"] + ["After", "the", "block."] * 10
            for word in words:
                chunk = {"choices": [{"delta": {"content": word + " "}}]}
                self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())
                self.wfile.flush()
                time.sleep(DELAY)
            self.wfile.write(b'data: {"choices":[{"delta":{},"finish_reason":"stop"}]}\n\ndata: [DONE]\n\n')
        except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
            pass


LAST = [b"{}"]
LISTED = [0]
DELAY = float(sys.argv[2]) if len(sys.argv) > 2 else 0.02
ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
