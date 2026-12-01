#!/usr/bin/env python3
"""Explicit native-window input check against the running local Client app."""
import json
import pathlib
import subprocess
import sys
import tempfile
import time

binary=sys.argv[1]
def call(command,**arguments):
    request={"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
        "name":"app_control","arguments":{"command":command,**arguments}}}
    output=subprocess.check_output([binary,"--mcp"],input=json.dumps(request)+"\n",text=True,timeout=15)
    result=json.loads(json.loads(output)["result"]["content"][0]["text"])
    if result.get("error"):raise RuntimeError(result["error"])
    return result

before=call("status")
if before["running"]:raise RuntimeError("Stop the current input session before this explicit test")
fixture=None
try:
    call("start",role="client")
    deadline=time.monotonic()+90
    while time.monotonic()<deadline:
        state=call("status")
        if state.get("can_inject"):break
        if not state["running"]:raise RuntimeError(state.get("notice") or "Client stopped")
        time.sleep(.2)
    else:raise RuntimeError("Input permission was not granted within 90 seconds")
    with tempfile.TemporaryDirectory(prefix="precy-input-target-") as folder:
        path=pathlib.Path(folder)/"result.json"
        fixture=subprocess.Popen([binary,"--input-test-target",str(path)])
        for _ in range(100):
            if path.exists():
                result=json.loads(path.read_text())
                if result.get("ready"):break
            if fixture.poll() is not None:raise RuntimeError("Native test target closed before becoming ready")
            time.sleep(.05)
        else:raise RuntimeError("Native target did not become ready")
        output=subprocess.check_output([binary,"--check-input","127.0.0.1",str(result["x"]),str(result["y"])],text=True,timeout=20)
        fixture.wait(timeout=20)
        result=json.loads(path.read_text())
        if not result.get("passed"):raise RuntimeError(str(result))
        print("PASS real native target click, drag, scroll, Shift-click, key-up and disconnect release")
        print(output.strip())
finally:
    if fixture is not None and fixture.poll() is None:
        fixture.terminate();fixture.wait(timeout=5)
    call("stop")
    call("set_role",role=before["role"])
