#!/usr/bin/env python3
"""Use the dedicated Mac test window to verify actual encrypted input injection.

Requires the Mac desktop running with its session stopped and the compiled
/tmp/precy-input-target fixture. Records generated event counts, never text.
"""
import json
import shlex
import subprocess
import sys
import time

binary, peer = sys.argv[1:]
mac_binary = "~/Applications/Precy.app/Contents/MacOS/precy-engine"


def remote(command):
    return subprocess.check_output(
        ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=4", peer, command],
        text=True, stderr=subprocess.DEVNULL, timeout=15,
    )


def call(command, **arguments):
    result = json.loads(remote(
        "cd ~/Developer/precy-kvm && python3 scripts/control.py " + mac_binary
        + " " + shlex.quote(command) + " " + shlex.quote(json.dumps(arguments))
    ))
    if result.get("error"):
        raise RuntimeError(result["error"])
    return result


before = call("status")
if before["running"]:
    raise RuntimeError("Stop the Mac input session before this test")
try:
    call("start", role="client")
    remote("rm -f /tmp/precy-input-result.json; nohup /tmp/precy-input-target "
           "/tmp/precy-input-result.json >/tmp/precy-input-target.log 2>&1 </dev/null &")
    for _ in range(30):
        try:
            ready = json.loads(remote("cat /tmp/precy-input-result.json"))
            if ready.get("ready"):
                break
        except subprocess.CalledProcessError:
            pass
        time.sleep(.1)
    else:
        raise RuntimeError("Dedicated input window did not open")
    host = peer.split("@")[-1]
    latency = subprocess.check_output(
        [binary, "--check-input", host, str(ready["x"]), str(ready["y"])],
        text=True, timeout=12,
    )
    for _ in range(120):
        report = json.loads(remote("cat /tmp/precy-input-result.json"))
        if "passed" in report:
            break
        time.sleep(.1)
    else:
        raise RuntimeError("Native input fixture did not finish")
    print(latency.strip())
    print(json.dumps(report, sort_keys=True))
    assert report["passed"], "Native target did not receive all expected input"
finally:
    call("stop")
    call("set_role", role=before["role"])
