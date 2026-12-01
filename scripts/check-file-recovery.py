#!/usr/bin/env python3
"""Live cancellation/resume of a generated 128 MiB fixture; never user files."""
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
        "name":"app_control","arguments":{"command":command,**arguments}}}
    output = subprocess.check_output([binary,"--mcp"],input=json.dumps(request)+"\n",text=True,timeout=15)
    result = json.loads(json.loads(output)["result"]["content"][0]["text"])
    if result.get("error"):
        raise RuntimeError(result["error"])
    return result

def remote(source):
    return subprocess.check_output(["ssh","-o","BatchMode=yes",ssh_target,"python3 -c "+shlex.quote(source)],text=True,timeout=20)

def transfer(job):
    return next(item for item in call("files")["transfers"] if item["id"]==job)

name="precy-recovery-"+secrets.token_hex(16)+".bin"
with tempfile.TemporaryDirectory(prefix="precy-recovery-") as folder:
    path=pathlib.Path(folder)/name
    block=secrets.token_bytes(65536)
    digest=hashlib.sha256()
    with path.open("wb") as output:
        for _ in range(2048):
            output.write(block);digest.update(block)
    expected=digest.hexdigest()
    cleanup=f"from pathlib import Path; root=Path.home()/'Downloads'/'Precy'; final=root/{name!r}; partial=root/('.precy-part-'+{expected!r}); "
    job=None
    try:
        job=call("send_file",path=str(path),host=peer)["id"]
        deadline=time.monotonic()+30
        while time.monotonic()<deadline:
            state=transfer(job)
            if state["state"]=="interrupted":
                raise RuntimeError(state.get("error"))
            if state["bytes"]>=4*1024*1024:
                assert state["bytes"]<state["total"],"Fixture finished before interruption"
                break
            time.sleep(.02)
        else:
            raise RuntimeError("No transfer progress before cancellation deadline")
        call("cancel_file",id=job)
        for _ in range(100):
            state=transfer(job)
            if state["state"]=="interrupted":break
            time.sleep(.05)
        assert state["state"]=="interrupted",state
        partial_size=int(remote(cleanup+"assert not final.exists(); size=partial.stat().st_size; assert 0<size<134217728; print(size)"))
        job=call("send_file",path=str(path),host=peer)["id"]
        deadline=time.monotonic()+120
        while time.monotonic()<deadline:
            state=transfer(job)
            if state["state"]=="complete":break
            if state["state"]=="interrupted":raise RuntimeError(state.get("error"))
            time.sleep(.1)
        assert state["state"]=="complete",state
        remote(cleanup+f"import hashlib; assert hashlib.sha256(final.read_bytes()).hexdigest()=={expected!r}; assert not partial.exists(); final.unlink()")
        print(f"PASS live cancellation after {partial_size} bytes, unpublished partial, resumed 128 MiB transfer and remote SHA-256")
    finally:
        if job:
            try:call("cancel_file",id=job)
            except Exception:pass
        remote(cleanup+"final.unlink(missing_ok=True); partial.unlink(missing_ok=True)")
