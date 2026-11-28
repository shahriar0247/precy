"""Controller tests use doubles: no hooks, SSH process, or injected input."""
from unittest.mock import Mock, patch
import socket
import ssl
import sys
import threading
import time

import pytest

from precision_kvm.config import load_settings
from precision_kvm import session as session_module
from precision_kvm.session import HostSession, run_client, run_client_forever


def test_activation_carries_settings_and_return_preserves_position():
    session = HostSession(load_settings(), lambda value: None)
    link = session_module._PeerLink(Mock())
    link.buffer = Mock()
    session.links = [link]
    session.capture = Mock()
    assert session._emit({"type": "activate", "normalized_y": 0.3, "peer": "mac"}) is True
    event = link.buffer.put.call_args.args[0]
    assert event["gain"] == session.settings["gain"]
    assert link.name == "mac"
    session._control(link, {"type": "return", "normalized_y": 0.7, "normalized_x": 0.4})
    session.capture.return_local.assert_called_once_with(0.7, 0.4)


def test_watchdog_drops_silent_active_link():
    session = HostSession(load_settings(), lambda value: None)
    link = session_module._PeerLink(Mock())
    session.links = [link]
    session.active_link = link
    link.last_rx = time.monotonic() - 10  # silent while owning the grab
    watchdog = threading.Thread(target=session._watchdog, args=(link,),
                                daemon=True)
    watchdog.start()
    watchdog.join(4)
    assert not watchdog.is_alive()
    link.channel.close.assert_called_once()


def test_watchdog_leaves_quiet_but_inactive_links_alone():
    session = HostSession(load_settings(), lambda value: None)
    link = session_module._PeerLink(Mock())
    session.links = [link]          # connected, but not holding input
    link.last_rx = time.monotonic() - 10
    watchdog = threading.Thread(target=session._watchdog, args=(link,),
                                daemon=True)
    watchdog.start()
    time.sleep(1.4)                 # one full silence check passes harmlessly
    session.stopped.set()
    watchdog.join(3)
    link.channel.close.assert_not_called()


def test_link_addr_strips_ipv4_mapped_ipv6():
    channel = Mock()
    channel.sock.getpeername.return_value = ("::ffff:192.168.50.2", 55192)
    link = session_module._PeerLink(channel)
    assert link.addr == "192.168.50.2"


def test_multi_peer_routing_targets_named_link():
    session = HostSession(load_settings(), lambda value: None)
    mac = session_module._PeerLink(Mock(), "mac")
    mac.buffer = Mock()
    linux = session_module._PeerLink(Mock(), "linux")
    linux.buffer = Mock()
    session.links = [mac, linux]
    assert session._emit({"type": "activate", "peer": "linux"}) is True
    assert session.active_link is linux
    linux.buffer.put.assert_called_once()
    mac.buffer.put.assert_not_called()
    # streamed input goes only to the active link
    session._emit({"type": "move", "dx": 4, "dy": 2})
    assert linux.buffer.put.call_count == 2
    mac.buffer.put.assert_not_called()
    session._emit({"type": "deactivate"})
    assert session.active_link is None


def test_crossing_into_unclaimed_peer_does_not_steal_other_link():
    peers = {"mac": {"x": 0, "y": 0, "w": 100, "h": 100},
             "tv": {"x": 0, "y": 0, "w": 100, "h": 100}}
    session = HostSession(dict(load_settings(), peers=peers), lambda value: None)
    mac = session_module._PeerLink(Mock(), "mac")
    mac.buffer = Mock()
    session.links = [mac]
    # "tv" has no client; the link bound to the "mac" box must not take it
    assert session._emit({"type": "activate", "peer": "tv"}) is False
    assert mac.name == "mac"
    assert session.active_link is None


def test_unnamed_link_claims_first_peer():
    session = HostSession(load_settings(), lambda value: None)
    link = session_module._PeerLink(Mock())
    link.buffer = Mock()
    session.links = [link]
    assert session._emit({"type": "activate", "peer": "mac"}) is True
    assert link.name == "mac"
    assert "mac" in link.aliases
    session._control(link, {"type": "hello", "name": "studio-mac"})
    # The claim survives: hello adds an alias, never rewrites the bound name.
    assert link.name == "mac"
    assert link.aliases == {"mac", "studio-mac"}


def test_renamed_box_routes_to_single_unbound_client():
    peers = {"mac": {"x": 0, "y": 0, "w": 100, "h": 100}}
    session = HostSession(dict(load_settings(), peers=peers), lambda value: None)
    link = session_module._PeerLink(Mock(), "studio-mac")
    link.buffer = Mock()
    session.links = [link]
    # The hello hostname needn't equal the box name — a lone client claims
    # whichever box is crossed.
    assert session._emit({"type": "activate", "peer": "mac"}) is True
    assert session.active_link is link
    assert "mac" in link.aliases


def test_hello_after_claim_keeps_routing():
    peers = {"mac": {"x": 0, "y": 0, "w": 100, "h": 100}}
    session = HostSession(dict(load_settings(), peers=peers), lambda value: None)
    link = session_module._PeerLink(Mock())
    link.buffer = Mock()
    session.links = [link]
    assert session._emit({"type": "activate", "peer": "mac"}) is True
    session._emit({"type": "deactivate"})
    # A late hello must not strip the claimed box name from the link.
    session._control(link, {"type": "hello", "name": "studio-mac"})
    assert session._emit({"type": "activate", "peer": "mac"}) is True
    assert session.active_link is link


def test_two_clients_claim_only_the_unbound_link():
    peers = {"mac": {"x": 0, "y": 0, "w": 100, "h": 100},
             "linux": {"x": 0, "y": 0, "w": 100, "h": 100}}
    session = HostSession(dict(load_settings(), peers=peers), lambda value: None)
    mac = session_module._PeerLink(Mock(), "studio-mac")
    mac.buffer = Mock()
    linux = session_module._PeerLink(Mock(), "linux")
    linux.buffer = Mock()
    session.links = [mac, linux]
    assert session._emit({"type": "activate", "peer": "mac"}) is True
    assert session.active_link is mac
    linux.buffer.put.assert_not_called()


def test_emit_failure_closes_only_the_active_links_channel():
    session = HostSession(load_settings(), lambda value: None)
    session.capture = Mock()
    dead = session_module._PeerLink(Mock())
    dead.buffer = Mock()
    dead.buffer.put.side_effect = EOFError("gone")
    healthy = session_module._PeerLink(Mock(), "healthy")
    healthy.buffer = Mock()
    session.links = [dead, healthy]
    session.active_link = dead
    # Legacy fields point at the most recent link — a dead link's failure
    # must not close a different, healthy client's channel.
    session.channel = healthy.channel
    session.buffer = healthy.buffer
    assert session._emit({"type": "move", "dx": 1, "dy": 1}) is False
    session.capture.return_local.assert_called_once()
    dead.channel.close.assert_called_once()
    healthy.channel.close.assert_not_called()
    healthy.buffer.put.assert_not_called()


def test_no_active_target_drops_event_without_closing_anything():
    session = HostSession(load_settings(), lambda value: None)
    session.capture = Mock()
    session.channel, session.buffer = Mock(), Mock()
    assert session._emit({"type": "move", "dx": 1, "dy": 1}) is False
    session.buffer.put.assert_not_called()
    session.channel.close.assert_not_called()
    session.capture.return_local.assert_not_called()


@pytest.mark.skipif(sys.platform != "darwin", reason="Accessibility gate is macOS-only")
def test_client_denied_accessibility_never_connects_or_captures():
    with patch("precision_kvm.mac.MacInjector.accessibility_available", return_value=False), \
         patch("precision_kvm.transport.connect_tls") as connect:
        try:
            run_client({})
        except RuntimeError as exc:
            assert "Accessibility" in str(exc)
        else:
            raise AssertionError("Untrusted client should fail")
        connect.assert_not_called()


@pytest.mark.skipif(sys.platform != "darwin", reason="TCC prompt gating is macOS-only")
def test_accessibility_request_prompts_at_most_once_per_cooldown(tmp_path, monkeypatch):
    import precision_kvm.config as config_module
    import precision_kvm.mac as mac_module
    monkeypatch.setattr(config_module, "state_dir", lambda: tmp_path)
    monkeypatch.setattr(mac_module, "_ax_prompted_at", 0.0)
    calls = []

    def fake_available(prompt=False):
        calls.append(prompt)
        return False

    monkeypatch.setattr(mac_module.MacInjector, "accessibility_available",
                        staticmethod(fake_available))
    assert not mac_module.MacInjector.accessibility_request()
    assert not mac_module.MacInjector.accessibility_request()
    assert calls == [False, True, False]
    # Once the cooldown elapses the alert may be shown again.
    assert not mac_module.MacInjector.accessibility_request(reprompt_seconds=-1)
    assert calls[-1] is True


def test_emit_rejected_when_not_connected():
    session = HostSession(load_settings(), lambda value: None)
    assert session._emit({"type": "activate"}) is False


def test_ssh_target_validation_cannot_start_options_or_commands():
    session = HostSession(dict(load_settings(), ssh_target="-oProxyCommand=bad"), lambda value: None)
    with patch("precision_kvm.session.subprocess.Popen") as launch:
        session.connect_mac()
        launch.assert_not_called()


def test_bad_tls_handshake_keeps_host_running_without_sharing():
    # Hooks install at session start so local mac_mode works offline; a failed
    # handshake must never mark a peer connected.
    messages = []
    session = HostSession(load_settings(), messages.append)
    listener = Mock()
    calls = 0

    def accept():
        nonlocal calls
        calls += 1
        if calls == 1:
            raise ssl.SSLError("malformed handshake")
        session.stopped.set()
        raise socket.timeout()

    created = []

    class FakeCapture:
        def __init__(self, *args, **kwargs):
            self.peer_connected = False
            created.append(self)
        start = Mock()
        stop = Mock()
        release = Mock()
        return_local = Mock()

    listener.accept.side_effect = accept
    capture_path = ("precision_kvm.mac_capture.MacCapture" if sys.platform == "darwin"
                    else "precision_kvm.linux_capture.LinuxCapture" if sys.platform == "linux"
                    else "precision_kvm.windows.WindowsCapture")
    with patch("precision_kvm.session.identity", return_value=("cert", "key", "t" * 32, "pin")), \
         patch("precision_kvm.session.TLSListener", return_value=listener), \
         patch(capture_path, FakeCapture):
        session._run()
    assert calls == 2
    assert len(created) == 1 and created[0].start.called
    assert created[0].peer_connected is False
    assert any("Connection rejected" in message for message in messages)
    listener.close.assert_called()


def test_stop_before_ssh_launch_prevents_process_creation():
    session = HostSession(dict(load_settings(), ssh_target="user@example.local"), lambda value: None)
    session.ready.set()
    session.stopped.set()
    with patch("precision_kvm.session.subprocess.Popen") as launch:
        session.connect_mac()
        launch.assert_not_called()


def test_reconnect_retries_every_second_and_stops_cleanly():
    stop = Mock()
    stop.is_set.return_value = False
    stop.wait.side_effect = [False, True]
    with patch("precision_kvm.session.run_client", side_effect=ConnectionRefusedError) as connect, \
         patch("precision_kvm.session.time.monotonic", side_effect=[9, 10, 10.2, 11, 11.4]):
        run_client_forever({}, stop, lambda message: None)
    assert connect.call_count == 2
    assert abs(stop.wait.call_args_list[0].args[0] - 0.8) < 0.001
    assert abs(stop.wait.call_args_list[1].args[0] - 0.6) < 0.001
    assert connect.call_args.kwargs["stop_event"] is stop
    assert connect.call_args.kwargs["connect_timeout"] == 0.8


def test_non_network_client_errors_retry_with_backoff():
    stop = session_module.threading.Event()
    attempts = []

    def fake_run(config, **kwargs):
        attempts.append(kwargs)
        if len(attempts) == 3:
            stop.set()
        raise RuntimeError("Accessibility required")

    messages = []
    with patch("precision_kvm.session.run_client", side_effect=fake_run):
        run_client_forever({}, stop, messages.append)
    assert len(attempts) == 3
    assert any("Client error (RuntimeError" in m for m in messages)
    # Only the first attempt may raise the TCC prompt; retries must not spam it.
    assert attempts[0]["prompt_accessibility"] is True
    assert all(a["prompt_accessibility"] is False for a in attempts[1:])


def test_non_network_backoff_grows_then_resets_after_healthy_run():
    stop = session_module.threading.Event()
    clock = [0.0]

    def monotonic():
        return clock[0]

    calls = [0]

    def fake_run(config, **kwargs):
        calls[0] += 1
        if calls[0] >= 4:
            clock[0] += 20      # a healthy run: stayed connected >=10 s
        if calls[0] >= 5:
            stop.set()
        raise RuntimeError("boom")

    waits = []
    original_wait = stop.wait

    def spy_wait(seconds):
        waits.append(seconds)
        return original_wait(min(seconds, 0.001))

    stop.wait = spy_wait
    with patch("precision_kvm.session.run_client", side_effect=fake_run), \
         patch("precision_kvm.session.time.monotonic", monotonic):
        run_client_forever({}, stop, lambda message: None)
    # 1s, 2s, 4s backoff; a >=10 s run resets, so the retry after it is
    # immediate (the delay is fully covered by the connected time).
    assert waits[0] < waits[1] < waits[2]
    assert waits[3] == 0
    assert waits[4] <= 1.0 + 0.001


class _FakeChannel:
    """Minimal FramedSocket stand-in feeding a scripted message list."""
    def __init__(self, messages):
        self._messages = iter(messages)
        self.sent = []
        self.closed = False
        self.max_frame = 64 * 1024

    def send(self, message):
        self.sent.append(message)

    def recv(self):
        try:
            return next(self._messages)
        except StopIteration:
            raise EOFError("Peer disconnected")

    def close(self):
        self.closed = True


class _FakeInjector:
    def __init__(self, on_return=None, **kwargs):
        self.handled = []
        self.errors = {}
        self.released = False

    def handle(self, event):
        error = self.errors.get(event.get("type"))
        self.handled.append(event)
        if error:
            raise error

    def release_all(self):
        self.released = True

    def close(self):
        pass


def test_invalid_input_event_is_logged_once_and_loop_continues():
    injector = _FakeInjector()
    injector.errors["bad"] = ValueError("out of range")
    messages = []
    batches = [
        {"type": "events", "seq": 0,
         "events": [{"type": "key", "vk": 1, "down": True}, {"type": "bad"}]},
        {"type": "events", "seq": 1, "events": [{"type": "bad"}]},
        {"type": "events", "seq": 2,
         "events": [{"type": "key", "vk": 1, "down": False}]},
    ]
    import precision_kvm.linux_inject
    with patch.object(sys, "platform", "linux"), \
         patch.object(precision_kvm.linux_inject, "LinuxInjector",
                      lambda **kwargs: injector), \
         patch("precision_kvm.session.connect") as connect, \
         patch("precision_kvm.session.authenticate", return_value=None):
        connect.return_value = _FakeChannel(batches)
        with pytest.raises(EOFError):
            run_client({"host": "h", "port": 1, "token": "t" * 32,
                        "tls": False}, status=messages.append)
    handled = [e["type"] for e in injector.handled]
    assert handled == ["key", "bad", "bad", "key"]
    assert sum("Ignored invalid input event" in m for m in messages) == 1


def test_injector_runtime_error_propagates_to_retry():
    injector = _FakeInjector()
    injector.errors["key"] = RuntimeError("CG refused the event")
    batches = [{"type": "events", "seq": 0,
                "events": [{"type": "key", "vk": 1, "down": True}]}]
    import precision_kvm.linux_inject
    with patch.object(sys, "platform", "linux"), \
         patch.object(precision_kvm.linux_inject, "LinuxInjector",
                      lambda **kwargs: injector), \
         patch("precision_kvm.session.connect") as connect, \
         patch("precision_kvm.session.authenticate", return_value=None):
        connect.return_value = _FakeChannel(batches)
        with pytest.raises(RuntimeError, match="CG refused"):
            run_client({"host": "h", "port": 1, "token": "t" * 32,
                        "tls": False}, status=lambda message: None)


def test_client_ready_announces_name_before_hello():
    injector = _FakeInjector()
    batches = [{"type": "events", "seq": 0, "events": []}]
    import precision_kvm.linux_inject
    with patch.object(precision_kvm.linux_inject, "LinuxInjector",
                      lambda **kwargs: injector), \
         patch("precision_kvm.session.connect") as connect, \
         patch("precision_kvm.session.authenticate", return_value=None):
        connect.return_value = _FakeChannel(batches)
        with pytest.raises(EOFError):
            run_client({"host": "h", "port": 1, "token": "t" * 32,
                        "tls": False, "name": "studio-mac"},
                       status=lambda message: None)
    ready = connect.return_value.sent[0]
    assert ready["type"] == "client_ready" and ready["name"] == "studio-mac"


def test_prevent_app_nap_holds_and_releases_activity():
    ended = []
    token = object()

    class _ProcessInfo:
        def beginActivityWithOptions_reason_(self, options, reason):
            assert "low-latency" in reason
            return token

        def endActivity_(self, held):
            ended.append(held)

    import types
    import precision_kvm.mac as mac_module
    fake = types.SimpleNamespace(
        NSProcessInfo=types.SimpleNamespace(
            processInfo=lambda: _ProcessInfo()))
    with patch.dict(sys.modules, {"Foundation": fake}):
        nap = mac_module.prevent_app_nap(lambda message: None)
        assert nap is not None
        nap.end()
    assert ended == [token]


def test_prevent_app_nap_failure_is_not_fatal():
    messages = []
    with patch.dict(sys.modules, {"Foundation": None}):
        import precision_kvm.mac as mac_module
        assert mac_module.prevent_app_nap(messages.append) is None
    assert any("App Nap" in m for m in messages)


def _advertised(hosts, port=24819):
    return {"name": "host", "host": hosts[0], "hosts": hosts, "port": port, "tls": True}


def test_resolve_host_keeps_configured_host_over_reachable_advertised():
    config = {"host": "192.168.50.1", "port": 24819}
    with patch("precision_kvm.discovery.browse",
               return_value=[_advertised(["192.168.50.1", "192.168.2.145"])]), \
         patch("precision_kvm.session._reachable", return_value=True):
        session_module._resolve_host(config, lambda message: None)
    assert config["host"] == "192.168.50.1"
    assert config["port"] == 24819


def test_resolve_host_falls_back_to_reachable_advertised_address():
    config = {"host": "10.0.0.5", "port": 24819}
    with patch("precision_kvm.discovery.browse",
               return_value=[_advertised(["192.168.50.1", "192.168.2.145"])]), \
         patch("precision_kvm.session._reachable",
               side_effect=lambda host, port, timeout=0.6: host == "192.168.2.145"):
        session_module._resolve_host(config, lambda message: None)
    assert config["host"] == "192.168.2.145"
    assert config["port"] == 24819


def test_resolve_host_falls_back_to_configured_when_advertised_unreachable():
    config = {"host": "192.168.2.145", "port": 24819}
    with patch("precision_kvm.discovery.browse",
               return_value=[_advertised(["192.168.50.1"])]), \
         patch("precision_kvm.session._reachable",
               side_effect=lambda host, port, timeout=0.6: host == "192.168.2.145"):
        session_module._resolve_host(config, lambda message: None)
    assert config["host"] == "192.168.2.145"


def test_resolve_host_keeps_configured_when_nothing_reachable():
    config = {"host": "192.168.2.145", "port": 24819}
    with patch("precision_kvm.discovery.browse",
               return_value=[_advertised(["192.168.50.1"])]), \
         patch("precision_kvm.session._reachable", return_value=False):
        session_module._resolve_host(config, lambda message: None)
    assert config["host"] == "192.168.2.145"


def test_side_channel_clients_start_after_host_resolution_and_share_config():
    """A stale configured port must be corrected before the clipboard/screen
    clients snapshot it, and later re-resolves must reach their retry loops."""
    seen = {}
    stop_event = session_module.threading.Event()

    class SpyClient:
        def __init__(self, config, status=lambda message: None, **kwargs):
            seen["clipboard_port"] = config["port"]
            seen["clipboard_config"] = config
            self.thread = Mock()

        def start(self):
            pass

        def stop(self):
            pass

        def sync_now(self):
            pass

    def fake_run_client(config, **kwargs):
        # Simulate discovery correcting the port after the first failure.
        config["port"] = 24819
        stop_event.set()
        raise OSError("refused")

    with patch("precision_kvm.discovery.browse", return_value=[]), \
         patch.object(session_module, "ClipboardClient", SpyClient), \
         patch.object(session_module, "run_client", fake_run_client), \
         patch.object(session_module.threading, "Thread", Mock()):
        run_client_forever({"host": "192.168.50.1", "port": 24818, "auto": True,
                            "clipboard_enabled": True, "clipboard_max_mb": 8,
                            "screenshare": False},
                           stop_event=stop_event, status=lambda message: None)
    assert seen["clipboard_port"] == 24818
    # The client holds the live dict: a later re-resolve reaches it.
    assert seen["clipboard_config"]["port"] == 24819
