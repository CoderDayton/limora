"""Deterministic stdio LSP fixture; no language-server installation required."""
import json
import sys

def read():
    size = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line in (b"\r\n", b"\n"):
            break
        key, value = line.decode().split(":", 1)
        if key.lower() == "content-length":
            size = int(value)
    return json.loads(sys.stdin.buffer.read(size))

def send(value):
    body = json.dumps(value, ensure_ascii=False).encode()
    sys.stdout.buffer.write(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
    sys.stdout.buffer.flush()

while (message := read()) is not None:
    method = message.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": message["id"], "result": {"capabilities": {"positionEncoding": "utf-16", "textDocumentSync": 2, "documentFormattingProvider": True, "workspace": {"workspaceFolders": {"supported": True}}}}})
    elif method == "textDocument/didOpen":
        document = message["params"]["textDocument"]
        send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": document["uri"], "version": document["version"], "diagnostics": [{"range": {"start": {"line": 0,"character": 0}, "end": {"line": 0,"character": 1}}, "severity": 2, "message": "warning 😃"}]}})
    elif method == "textDocument/formatting":
        tab = message["params"]["options"]["tabSize"]
        send({"jsonrpc": "2.0", "id": message["id"], "result": [{"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "newText": " " * tab}]})
    elif method == "echo":
        send({"jsonrpc": "2.0", "id": message["id"], "result": message["params"]})
    elif method == "hang":
        pass
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": message["id"], "result": None})
    elif method == "exit":
        break
