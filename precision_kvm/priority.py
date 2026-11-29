"""Best-effort scheduling boost for latency-critical threads.

Each OS has its own unprivileged mechanism:

- darwin: pthread QoS USER_INTERACTIVE — Apple's API designed exactly for
  input-handling threads; no privileges needed.
- win32: SetThreadPriority TIME_CRITICAL per thread, HIGH_PRIORITY_CLASS
  once per process — both allowed unprivileged.
- linux: sched_setscheduler(SCHED_FIFO) when RLIMIT_RTPRIO allows (tuned
  desktops like CachyOS grant it to users), falling back to rtkit's
  MakeThreadRealtimeWithPID over the system bus, then to nothing.

Boosts are per-thread, not per-process: only the wire/input paths are
elevated, so a realtime thread that misbehaves can only starve the app's
own lower-tier threads — and a CPU-saturated box still delivers input
immediately when a packet lands.
"""
from __future__ import annotations

import ctypes
import os
import subprocess
import sys
import threading

import logging


# ---------------------------------------------------------------------------
# Policy — which thread roles deserve which tier.
#
# Roles wired in the codebase:
#   "input" — the thread that applies remote input (client Receiver) and the
#             threads that produce/ship it (host evdev capture, host peer
#             writer). This is the no-lag path.
#   "wire"  — channel reader/sender threads (return path, heartbeats).
#   "video" — screen capture loop and decoder. Throughput-bound, not
#             latency-critical.
#
# Tiers:
#   "realtime" — preempts everything (SCHED_FIFO / TIME_CRITICAL /
#                USER_INTERACTIVE QoS)
#   "high"     — elevated but non-preemptive (USER_INITIATED / HIGHEST /
#                rtkit high-priority nice)
#   "normal"   — untouched
#
# TODO(user): map each role to a tier. Trade-off to weigh: "realtime" input
# threads only wake when a packet lands, so they cost nothing at idle — but
# boosting "video" to realtime can starve ordinary desktop threads (and even
# your own encoder's ffmpeg child) exactly during the 100%-CPU storms this
# feature exists for.
def _tier_for(role: str) -> str:
    raise NotImplementedError("user: decide role -> tier policy")


# ---------------------------------------------------------------------------
# Platform plumbing

def _darwin_boost(tier: str) -> bool:
    qos = {"realtime": 0x21, "high": 0x19}.get(tier)  # USER_INTERACTIVE / USER_INITIATED
    if qos is None:
        return False
    try:
        lib = ctypes.CDLL("/usr/lib/libSystem.B.dylib")
        return lib.pthread_set_qos_class_self_np(qos, 0) == 0
    except (AttributeError, OSError):
        return False


def _windows_boost(tier: str) -> bool:
    pri = {"realtime": 15, "high": 2}.get(tier)  # TIME_CRITICAL / HIGHEST
    if pri is None:
        return False
    try:
        k32 = ctypes.windll.kernel32
        return bool(k32.SetThreadPriority(k32.GetCurrentThread(), pri))
    except (AttributeError, OSError):
        return False


def _rtprio_limit() -> int:
    try:
        import resource
        return resource.getrlimit(resource.RLIMIT_RTPRIO)[0]
    except (ImportError, OSError, ValueError):
        return 0


def _linux_boost(tier: str) -> bool:
    if tier == "normal":
        return False
    tid = threading.get_native_id()
    limit = _rtprio_limit()
    if limit > 0:
        prio = 20 if tier == "realtime" else 5
        try:
            os.sched_setscheduler(tid, os.SCHED_FIFO, os.sched_param(
                min(prio, limit)))
            return True
        except OSError:
            pass
    try:  # rtkit grants RT to unprivileged processes over the system bus
        prio = str(15 if tier == "realtime" else 5)
        subprocess.run(
            ["busctl", "--system", "call", "org.freedesktop.RealtimeKit1",
             "/org/freedesktop/RealtimeKit1", "org.freedesktop.RealtimeKit1",
             "MakeThreadRealtimeWithPID", "ttu", str(tid), str(os.getpid()),
             prio],
            capture_output=True, timeout=3, check=True)
        return True
    except (OSError, subprocess.CalledProcessError, subprocess.TimeoutExpired):
        return False


def _boost_thread(tier: str) -> bool:
    if tier == "normal":
        return False
    if sys.platform == "darwin":
        return _darwin_boost(tier)
    if sys.platform == "win32":
        return _windows_boost(tier)
    return _linux_boost(tier)


def boost(role: str) -> bool:
    """Raise THIS thread's scheduling priority according to `role`'s tier.
    Call once at the top of the thread's run function."""
    try:
        tier = _tier_for(role)
    except NotImplementedError:
        tier = "realtime" if role == "input" else "normal"
    ok = _boost_thread(tier)
    if ok:
        logging.debug("priority: role=%s tier=%s applied on tid=%s",
                      role, tier, threading.get_native_id())
    return ok


def boost_process() -> bool:
    """One-time process-wide lift: Windows HIGH_PRIORITY_CLASS, or a
    negative nice on Linux/Darwin where the rlimit allows. Cheap baseline —
    every thread in the process (incl. spawned ffmpeg) inherits the edge."""
    if sys.platform == "win32":
        try:
            k32 = ctypes.windll.kernel32
            return bool(k32.SetPriorityClass(k32.GetCurrentProcess(), 0x80))
        except (AttributeError, OSError):
            return False
    try:
        import resource
        floor = 20 - resource.getrlimit(resource.RLIMIT_NICE)[0]
        if floor < 0:
            # os.nice() takes an INCREMENT — aim for nice −10 but never ask
            # past the rlimit floor, and skip if already at/below target.
            target = max(floor, -10)
            current = os.nice(0)
            if target < current:
                os.nice(target - current)
                return True
    except (ImportError, OSError):
        pass
    return False


__all__ = ["boost", "boost_process"]
