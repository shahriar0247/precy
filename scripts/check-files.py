#!/usr/bin/env python3
"""Send a generated fixture through two running apps, verify it, clean it up."""
import hashlib
import json
import pathlib
import secrets
import shlex
import subprocess
import sys
import tempfile
import time

binary, peer, ssh_target = sys.argv[1:]

def call(command, **arguments):
    request = {"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
        "name":"app_control","arguments":{"command":command, **arguments}}}
    output = subprocess.check_output([binary, "--mcp"], input=json.dumps(request)+"\n", text=True, timeout=15)
    result = json.loads(json.loads(output)["result"]["content"][0]["text"])
    if "error" in result and result["error"]:
        raise RuntimeError(result["error"])
    return result

name = "precy-check-" + secrets.token_hex(8) + ".bin"
with tempfile.TemporaryDirectory(prefix="precy-file-check-") as temp:
    fixture = pathlib.Path(temp) / name
    payload = secrets.token_bytes(1024 * 1024)
    fixture.write_bytes(payload)
    expected = hashlib.sha256(payload).hexdigest()
    job = call("send_file", path=str(fixture), host=peer)["id"]
    for _ in range(150):
        transfer = next(item for item in call("files")["transfers"] if item["id"] == job)
        if transfer["state"] == "complete":
            break
        if transfer["state"] == "interrupted":
            raise RuntimeError(transfer["error"])
        time.sleep(.2)
    else:
        raise RuntimeError("Transfer did not finish within 30 seconds")
    remote = (
        "from pathlib import Path; import hashlib; "
        f"p=Path.home()/'Downloads'/'Precy'/{name!r}; "
        f"assert hashlib.sha256(p.read_bytes()).hexdigest()=={expected!r}; "
        "p.unlink(); print('PASS remote SHA-256, received file removed')"
    )
    subprocess.run(["ssh", "-o", "BatchMode=yes", ssh_target, "python3 -c "+shlex.quote(remote)], check=True, timeout=15)
print("PASS encrypted transfer through live app control")
