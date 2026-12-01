#!/usr/bin/env python3
"""Exercise the installed GUI through its public MCP entry point."""
import json
import subprocess
import sys
import os
import pathlib
import socket
import stat

binary = sys.argv[1]

def call(command, **arguments):
    request = {
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "app_control", "arguments": {"command": command, **arguments}},
    }
    output = subprocess.check_output([binary, "--mcp"], input=json.dumps(request) + "\n", text=True, timeout=15)
    envelope = json.loads(output)
    result = json.loads(envelope["result"]["content"][0]["text"])
    if "error" in result:
        raise RuntimeError(result["error"])
    return result

before = call("status")
if before["running"]:
    raise RuntimeError("Stop the session before this lifecycle test")
screens = before["screens"]
if sys.platform in ("linux", "darwin"):
    if os.environ.get("PRECY_CONFIG"):
        endpoint_path = pathlib.Path(os.environ["PRECY_CONFIG"]).with_name("control.json")
    elif sys.platform == "darwin":
        endpoint_path = pathlib.Path.home() / "Library/Application Support/app.Precy.Precy/control.json"
    else:
        endpoint_path = pathlib.Path(os.environ.get("XDG_CONFIG_HOME", str(pathlib.Path.home()/".config"))) / "precy/control.json"
    assert stat.S_IMODE(endpoint_path.stat().st_mode) == 0o600
    endpoint = json.loads(endpoint_path.read_text())
    with socket.create_connection(("127.0.0.1", endpoint["port"]), timeout=2) as connection:
        connection.sendall((json.dumps({"token":"invalid","command":"start","arguments":{"role":"client"}})+"\n").encode())
        assert connection.recv(1024) == b""
    assert not call("status")["running"]
try:
    assert call("permissions")["process"] == "gui"
    synthetic = {
        "name": "127.0.0.1", "port": 42427,
        "x": -1920, "y": 80, "w": 1920, "h": 1080,
    }
    assert call("set_layout", screens=[synthetic])["screens"] == [synthetic]
    synthetic["y"] = 140
    assert call("set_layout", screens=[synthetic])["screens"][0]["y"] == 140
    assert call("set_layout", screens=[])["screens"] == []
    for _ in range(3):
        assert call("start", role="client")["start_requested"]
        assert call("status")["running"]
        assert call("stop")["stopped"]
        assert not call("status")["running"]
    call("set_layout", screens=[synthetic])
    for _ in range(2):
        assert call("start", role="host")["start_requested"]
        assert call("stop")["stopped"]
        assert not call("status")["running"]
    print("PASS private IPC permissions, invalid-token rejection, GUI permission state, add/edit/remove layout, three client and two host start/stop cycles")
finally:
    call("stop")
    call("set_layout", screens=screens)
    call("set_role", role=before["role"])
