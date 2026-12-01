#!/usr/bin/env python3
"""Call a typed command on the installed app through its MCP interface."""
import json
import subprocess
import sys

binary, command = sys.argv[1:3]
arguments = json.loads(sys.argv[3]) if len(sys.argv) > 3 else {}
request = {
    "jsonrpc":"2.0", "id":1, "method":"tools/call",
    "params":{"name":"app_control","arguments":{"command":command, **arguments}},
}
response = subprocess.check_output([binary, "--mcp"], input=json.dumps(request)+"\n", text=True, timeout=20)
result = json.loads(json.loads(response)["result"]["content"][0]["text"])
print(json.dumps(result, indent=2))
if result.get("error"):
    sys.exit(1)
