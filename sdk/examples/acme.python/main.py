"""A standalone plugin needs only JSON-RPC on standard input and output."""
import json
import sys

for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message:
        continue
    method = message.get("method")
    reply = {"jsonrpc": "2.0", "id": message["id"]}
    if method == "initialize":
        reply["result"] = {"commands": ["ping"]}
    elif method == "command/run" and message["params"]["command"] == "ping":
        reply["result"] = "pong"
    elif method == "shutdown":
        reply["result"] = None
    else:
        reply["error"] = {"code": -32601, "message": "unknownMethod"}
    print(json.dumps(reply), flush=True)
    if method == "shutdown":
        break
