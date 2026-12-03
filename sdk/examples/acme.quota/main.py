"""A local quota fixture using only the current clock and Python's standard library."""
import json
import sys
import time

for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message:
        continue
    reply = {"jsonrpc": "2.0", "id": message["id"]}
    method = message.get("method")
    if method == "initialize":
        reply["result"] = {"commands": ["read"]}
    elif method == "command/run" and message["params"]["command"] == "read":
        now = int(time.time())
        used = now % 3600
        reply["result"] = {"windows": [{"minutes": 60, "percent": used / 36, "resetsAt": now - used + 3600}]}
    elif method == "shutdown":
        reply["result"] = None
    else:
        reply["error"] = {"code": -32601, "message": "Method not found"}
    print(json.dumps(reply), flush=True)
