"""Exercise the public HTTP interface against fresh local mock and dashboard processes.

Build with cargo build --locked --bin llm-dashboard --example mock_llm,
then run python tests/api_smoke.py. Supply --dashboard and --mock for other builds.
"""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from http.cookiejar import CookieJar
import json
import os
from pathlib import Path
import secrets
import signal
import socket
import sqlite3
import subprocess
import tempfile
import time
from urllib.error import HTTPError, URLError
from urllib.parse import parse_qs, quote, urlencode, urlsplit
from urllib.request import build_opener, HTTPCookieProcessor, ProxyHandler, Request


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


class Client:
    def __init__(self, root):
        self.root = root
        self.cookies = CookieJar()
        self.http = build_opener(ProxyHandler({}), HTTPCookieProcessor(self.cookies))

    def request(self, path, method="GET", body=None, status=200, headers=None):
        request = Request(self.root + path, method=method, headers=headers or {})
        if body is not None:
            raw = isinstance(body, bytes)
            request.data = body if raw else json.dumps(body).encode()
            request.add_header("Content-Type", "application/octet-stream" if raw else "application/json")
        try:
            response = self.http.open(request, timeout=10)
        except HTTPError as error:
            response = error
        with response:
            data = response.read()
            kind = response.headers.get_content_type()
            if kind == "application/octet-stream" and response.status == status:
                return data
            raw = data.decode("utf-8-sig")
            assert response.status == status, (method, path, response.status, raw[:800])
            if kind == "application/json":
                return json.loads(raw)
            if kind == "text/event-stream":
                return [json.loads(line[5:]) for line in raw.splitlines() if line.startswith("data:")]
            return raw


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=5)


def launch(stack, folder, binary, bind_var, readiness, **settings):
    port = free_port()
    bind = f"127.0.0.1:{port}"
    env = {**os.environ, **settings, bind_var: bind, "NO_PROXY": "127.0.0.1,localhost"}
    log = stack.enter_context((folder / f"server-{port}.log").open("w+b"))
    proc = subprocess.Popen([str(binary)], cwd=folder, env=env, stdout=log, stderr=subprocess.STDOUT)
    stack.callback(stop, proc)
    client = Client("http://" + bind)
    client.process = proc
    deadline = time.monotonic() + 15
    while proc.poll() is None and time.monotonic() < deadline:
        try:
            client.request(readiness)
            return client
        except (URLError, TimeoutError):
            time.sleep(0.1)
    log.seek(0)
    raise RuntimeError(f"{binary.name} failed to start (exit {proc.poll()}): {log.read().decode(errors='replace')}")


def check_storage(folder, words):
    """Deleted or encrypted text must not remain in the database or its log."""
    for path in folder.glob("dashboard.db*"):
        data = path.read_bytes()
        for word in words:
            assert word.encode() not in data, (path.name, word)


def check_oauth(api):
    origin = {"Origin": api.root}
    config = {
        "client_id": "123-workspace-test.apps.googleusercontent.com",
        "client_secret": "only-for-offline-tests",
        "redirect_uri": api.root + "/oauth/google/callback",
    }
    api.request("/api/cloud/oauth/configure", "POST", config, headers=origin)
    status = api.request("/api/cloud/models")["auth"]["oauth"]
    assert status["configured"] and not status["connected"]
    assert config["client_secret"] not in json.dumps(status)
    api.request("/api/cloud/oauth/start", "POST", {"confirm": False}, status=400, headers=origin)
    start = api.request("/api/cloud/oauth/start", "POST", {"confirm": True}, headers=origin)
    target = urlsplit(start["url"])
    options = parse_qs(target.query)
    assert target.scheme == "https" and target.hostname == "accounts.google.com"
    assert options["code_challenge_method"] == ["S256"] and options["code_challenge"][0]
    assert options["redirect_uri"] == [config["redirect_uri"]]
    assert config["client_secret"] not in start["url"]
    # Google consent cancellation exercises the callback and single-use state offline.
    callback = config["redirect_uri"] + "?" + urlencode({
        "state": options["state"][0], "error": "access_denied",
    })
    for expected in ("denied", "expired"):
        with api.http.open(callback, timeout=5) as response:
            assert parse_qs(urlsplit(response.geturl()).query)["google_auth"] == [expected]
    api.request("/api/cloud/oauth/disconnect", "POST", {"confirm": True}, headers=origin)
    api.request("/api/cloud/projects/1234/setup", status=400)
    api.request("/api/cloud/projects/smoke-test/enable", "POST", {"confirm": False}, status=400)


def check_backup(api, other, folder, conv_path, provider_path, login):
    """Move a workspace to a dashboard with another secret key."""
    # A VM that was being deleted. The deletion must not be repeated from the backup.
    with sqlite3.connect(folder / "db" / "dashboard.db") as db:
        db.execute("""INSERT INTO vm_models(id,project,account,name,zone,machine,disk,model,secret,uid,status,action,created_at)
            VALUES('0123456789abcdef','smoke-test','dev@example.com','saved-vm','asia-southeast2-a','e2-standard-2',30,
            'demo/model','private-vm-key','42','deleting','delete',1)""")
    db.close()
    password = "only for this backup"
    call = api.request
    call("/api/backup", "POST", {"password": "too short"}, status=400)
    call("/api/backup", "POST", {"password": password}, status=403, headers={"Origin": "https://other.example"})
    # An open session is not enough to take the keys out.
    for wrong in ({}, {"login_password": ""}, {"login_password": "wrong"}):
        assert "error" in call("/api/backup", "POST", {"password": password, **wrong}, status=403)
    call("/api/providers")
    backup = call("/api/backup", "POST", {"password": password, "login_password": login})
    for private in (b"private-chat-title", b"test-private-key", b"private-vm-key"):
        assert private not in backup

    restore = lambda secret, file, **extra: other.request(
        "/api/backup/restore", "POST", json.dumps({"password": secret}).encode() + b"\n" + file, **extra)
    for secret, file in [("another password", backup), (password, backup[:-1]), (password, b"PK\3\4"), (password, b"")]:
        assert "error" in restore(secret, file, status=400)
    restore(password, backup, status=403, headers={"Sec-Fetch-Site": "cross-site"})
    first = restore(password, backup)
    assert first["conversations"] == 1 and first["providers"] == 2 and first["vms"] == 1, first
    assert first["kept"] == first["invalid"] == 0, first
    again = restore(password, backup)
    assert again["conversations"] == again["providers"] == again["vms"] == 0 and again["kept"] == 4, again
    assert other.request(conv_path) == call(conv_path)
    before, after = [next(p for p in client.request("/api/providers") if provider_path.endswith(p["id"])) for client in (api, other)]
    assert before == after and after["has_key"]
    # Outside Cloud Shell the dashboard does not list VMs, so read the record itself.
    with sqlite3.connect(folder / "other" / "dashboard.db") as db:
        vm = db.execute("SELECT name,action,status,secret FROM vm_models").fetchall()
    db.close()
    assert vm == [("saved-vm", "watch", "checking", "private-vm-key")], vm


def check_shutdown(start, mock, signals):
    """The part of an answer written so far survives when the dashboard is told to stop."""
    for sent in signals:
        folder = f"stopping-{int(sent)}"
        api = start(folder)
        api.request("/api/providers", "POST", {"id": "mock", "name": "Mock", "base_url": mock.root + "/v1", "models": ["mock-chat"]})
        chat_id = api.request("/api/conversations", "POST", {"title": "Stop", "messages": []})["id"]
        body = {"provider_id": "mock", "model": "mock-chat", "ref_id": chat_id, "params": {},
                "turn": {"keep": 0, "add": [{"role": "user", "content": "test " * 400}]}}
        request = Request(api.root + "/api/chat/stream", data=json.dumps(body).encode(), headers={"Content-Type": "application/json"})
        with api.http.open(request, timeout=5) as response:
            while b'"delta"' not in response.readline():
                pass
            api.process.send_signal(sent)
            assert api.process.wait(timeout=9) == 0, sent
        saved = start(folder).request("/api/conversations/" + chat_id)["messages"]
        assert len(saved) == 2 and saved[1]["error"], (sent, saved)


def check_api(api, mock, legacy, other, folder, password):
    call = api.request
    call("/api/providers", status=401)
    call("/api/cloud/models", status=401)
    call("/api/cloud/vms", status=401)
    call("/api/backup", "POST", {"password": password}, status=401)
    call("/api/backup/restore", "POST", b"{}", status=401)
    call("/api/cloud/native-vms", status=401)
    call("/api/cloud/vms/unknown/key", "POST", {}, status=401)
    call("/api/cloud/instances", status=401)
    call("/api/cloud/instances/metrics?project=smoke-test&zone=us-central1-a&name=vm", status=401)
    assert call("/api/auth/status")["enabled"]
    call("/api/auth/login", "POST", {"password": "invalid"}, status=401)
    call("/api/auth/login", "POST", {"password": "x" * 9000}, status=413)
    call("/api/auth/login", "POST", {"password": password})
    assert call("/api/auth/status")["authenticated"]
    with api.http.open(api.root, timeout=5) as response:
        policy = response.headers["Content-Security-Policy"]
        assert "frame-ancestors 'none'" in policy and "'sha256-" in policy
        assert response.headers["X-Content-Type-Options"] == "nosniff"
        assert "Strict-Transport-Security" not in response.headers
    with api.http.open(api.root + "/api/conversations", timeout=5) as response:
        assert response.headers["Cache-Control"] == "no-store" and "ETag" not in response.headers
    script = Request(api.root + "/js/app.js", headers={"Accept-Encoding": "gzip"})
    with api.http.open(script, timeout=5) as response:
        assert response.headers["Content-Encoding"] == "gzip" and response.headers["Cache-Control"] == "no-cache"
        assert response.headers["X-Content-Type-Options"] == "nosniff"

    cloud = call("/api/cloud/models")
    call("/api/cloud/instances?project=1234", status=400)
    monitor = "/api/cloud/instances/metrics?project=smoke-test&zone=us-central1-a&name=vm"
    call(monitor.replace("us-central1-a", "a/b"), status=400)
    call(monitor.replace("name=vm", "name=../vm"), status=400)
    call(monitor + "&hours=5", status=400)
    call("/api/cloud/monitoring/enable", "POST", {"project": "smoke-test", "confirm": False}, status=400)
    call("/api/cloud/instances", status=403, headers={"Origin": "https://other.example"})
    check_oauth(api)
    assert cloud["deployments"] == [] and "asia-southeast2" in cloud["regions"]
    assert any(m["id"] == "qwen2.5:0.5b" for m in cloud["presets"])
    # Exercise the public input guards without ever creating a Google resource.
    deployment = {"project": "smoke-test", "service": "test-model", "region": "asia-southeast2",
                  "model": "qwen2.5:0.5b", "confirm": False}
    call("/api/cloud/models", "POST", deployment, status=400)
    call("/api/cloud/models", "POST", {**deployment, "confirm": True, "model": "invalid"}, status=400)
    call("/api/cloud/models", "POST", deployment, status=403, headers={"Origin": "https://other.example"})
    # A proxy such as Cloud Shell Web Preview can rewrite Host, so the browser's Sec-Fetch-Site decides.
    proxied = {"Origin": "https://8080-cs-preview.cloudshell.dev", "Sec-Fetch-Site": "same-origin"}
    vm_catalog = call("/api/cloud/vms")
    assert not vm_catalog["deployments"] and len(vm_catalog["models"]) >= 4
    call("/api/cloud/vms/unknown/key", "POST", {}, status=404, headers=proxied)
    call("/api/cloud/vms/unknown/key", "POST", {}, status=403, headers={"Origin": "https://other.example"})
    native = call("/api/cloud/native-vms")
    assert not native["deployments"] and any(o["machine"] == "e2-micro" for o in native["options"])
    native_vm = {"project": "smoke-test", "name": "plain-vm", "zone": "asia-southeast2-a", "machine": "e2-micro",
                 "disk": 10, "image": native["images"][0]["id"], "confirm": True}
    offline = call("/api/cloud/native-vms", "POST", native_vm, status=400, headers=proxied)
    assert "Cloud Shell" in offline["error"]
    for change in ({"machine": "unknown"}, {"image": "unknown"}, {"disk": 9}, {"max_run": 5}, {"name": "--flags"}):
        invalid = call("/api/cloud/native-vms", "POST", {**native_vm, **change}, status=400, headers=proxied)
        assert invalid["error"] != offline["error"], change
    plan = call("/api/cloud/vm-plan", "POST", {"model": vm_catalog["models"][0]["id"]}, headers=proxied)
    assert plan["format"] == "GGUF" and any(o["gpu"] == "NVIDIA T4" for o in plan["options"])
    assert plan["context"] == 8192 and plan["contexts"] == [2048, 4096, 8192, 16384, 32768]
    preset = {"model": vm_catalog["models"][0]["id"]}
    assert call("/api/cloud/vm-plan", "POST", {**preset, "context": 32768}, headers=proxied)["ram"] > 0
    call("/api/cloud/vm-plan", "POST", {**preset, "context": 3000}, status=400, headers=proxied)
    alt = call("/api/cloud/vm-gguf", "POST", {"model": vm_catalog["models"][0]["id"]}, headers=proxied)
    assert alt["model"] == plan["model"] and any(not o["gpu"] for o in alt["options"])
    call("/api/cloud/vm-gguf", "POST", {"model": "https://example.org/team/model"}, status=400)
    call("/api/cloud/vm-gguf", "POST", {"model": "demo/test"}, status=403, headers={"Sec-Fetch-Site": "cross-site"})
    call("/api/cloud/vm-plan", "POST", {"model": "https://example.org/team/model"}, status=400)
    invalid_hub = {"token": "invalid-hub-key"}
    assert invalid_hub["token"] not in str(call("/api/cloud/hf-hub", "POST", invalid_hub, status=400, headers=proxied))
    call("/api/cloud/hf-hub", "POST", invalid_hub, status=403, headers={"Origin": "https://other.example"})
    call("/api/cloud/hf-hub", "DELETE", status=403, headers={"Origin": "https://other.example"})
    gpu = {"project": "smoke-test", "zone": "us-central1-a", "machine": "g2-standard-4"}
    call("/api/cloud/vm-check", "POST", gpu, status=400, headers=proxied)
    quota = "/api/cloud/gpu-quota/"
    call(quota + "status", "POST", gpu, status=400, headers=proxied)
    call(quota + "status", "POST", gpu, status=403, headers={**proxied, "Sec-Fetch-Site": "cross-site"})
    contact = {**gpu, "email": "test@example.com", "reason": "Test inference", "confirm": True}
    increase = {**contact, "scope": "regional", "target": 1}
    both = {**contact, "global": 2, "regional": 1}
    for action, payload, invalid_limits in [
        ("request", increase, [{"scope": "other"}, {"target": 0}, {"target": 2**31}]),
        ("request-both", both, [{scope: n} for scope in ("global", "regional") for n in (0, 2**31)]),
    ]:
        offline = call(quota + action, "POST", payload, status=400, headers=proxied)
        assert "Cloud Shell" in offline["error"]
        for invalid in (*invalid_limits, {"email": "invalid"}, {"reason": "  "}, {"reason": "x" * 1001},
                        {"machine": "e2-standard-4"}, {"zone": "invalid"}):
            result = call(quota + action, "POST", {**payload, **invalid}, status=400, headers=proxied)
            assert result["error"] != offline["error"], (action, invalid)
    vm_request = {"project": "smoke-test", "name": "llm-test", "zone": "asia-southeast2-a",
                  "model": vm_catalog["models"][0]["id"], "cpu": 2, "disk": 30, "confirm": False}
    call("/api/providers", "POST", {"id": "gcp-vm-reserved", "name": "Invalid"}, status=400)
    for path, body in [("/api/cloud/models", deployment), ("/api/cloud/projects/smoke-test/enable", {"confirm": False}),
                       (quota + "enable", {"project": gpu["project"], "confirm": False}),
                       (quota + "request", {**increase, "scope": "global", "confirm": False}),
                       (quota + "request-both", {**both, "confirm": False}),
                       ("/api/cloud/vm-check/enable", vm_request), ("/api/cloud/vms", vm_request),
                       ("/api/cloud/native-vms", {**native_vm, "confirm": False})]:
        response = call(path, "POST", body, status=400, headers=proxied)
        assert "Konfirmasikan" in response["error"]
        for site in ("same-site", "cross-site", "none"):
            call(path, "POST", body, status=403, headers={**proxied, "Sec-Fetch-Site": site})
    assert not any(p["id"] in ("demo-lokal", "ollama") for p in call("/api/providers"))

    provider = {
        "id": "local-test", "name": "Mock", "base_url": mock.root + "/v1",
        "api_key": "test-private-key", "extra_headers": {"X-Test-Token": "test-private-header"},
    }
    pid = call("/api/providers", "POST", provider)["id"]
    path = "/api/providers/" + pid
    updated = call(path, "PUT", {"name": "Local mock", "models": ["manual"]})
    assert updated["has_key"] and updated["name"] == "Local mock"
    public = json.dumps(call("/api/providers"))
    assert provider["api_key"] not in public and "test-private-header" not in public
    assert set(call(path + "/models")["models"]) == {"manual", "mock-chat", "mock-reasoner"}
    assert call(path + "/test", "POST")["ok"]
    call("/api/providers/huggingface", "DELETE", status=400)
    for host in ("169.254.169.254", "0xa9fea9fe", "[::ffff:169.254.169.254]"):
        call("/api/providers", "POST", {"name": "Metadata", "base_url": f"http://{host}/v1"}, status=400)
    call("/api/providers", "POST", {**provider, "id": "ollama"}, status=400)

    messages = [{"role": "user", "content": "Berapa hasil 17 × 23?"}]
    # Enabling a hosted provider is not enough to chat. It also needs its key.
    hub = "/api/providers/huggingface"
    waiting = call(hub, "PUT", {"enabled": True})
    assert waiting["enabled"] and not waiting["has_key"] and not waiting["ready"]
    rejected = call("/api/chat/stream", "POST", {
        "provider_id": "huggingface", "model": "demo/model", "messages": messages}, status=400)
    assert "API key" in rejected["error"]
    assert call(hub, "PUT", {"api_key": "hf_smoke_test"})["ready"]
    cleared = call(hub, "PUT", {"api_key": "", "enabled": False})
    assert not cleared["has_key"] and not cleared["ready"]
    # A stopped server is reported as offline. A server that answers is not.
    stopped = call("/api/providers", "POST", {"name": "Stopped", "base_url": f"http://127.0.0.1:{free_port()}/v1"})
    assert stopped["ready"] and call("/api/providers/" + stopped["id"] + "/models")["offline"]
    assert not call(path + "/models")["offline"]
    call("/api/providers/" + stopped["id"], "DELETE")

    conv = call("/api/conversations", "POST", {"title": "private-chat-title", "messages": messages})
    cid = conv["id"]
    conv_path = "/api/conversations/" + cid
    chat = {"provider_id": pid, "model": "mock-reasoner", "messages": messages, "ref_id": cid,
            "params": {"system": "private-system-prompt"}}
    managed = {**chat, "provider_id": "gcp-vm-unavailable"}
    call("/api/conversations", "POST", managed, status=400)
    call(conv_path, "PUT", managed, status=400)
    call("/api/chat/stream", "POST", managed, status=400)
    call("/api/conversations?vm=unavailable", status=404)
    call("/api/conversations?vm=unavailable", status=403, headers={"Sec-Fetch-Site": "cross-site"})
    call("/api/chat/stream?vm=unavailable", "POST", chat, status=404)
    events = call("/api/chat/stream", "POST", chat)
    assert events[0]["type"] == "start"
    deltas = [e for e in events if e["type"] == "delta"]
    done = events[-1]
    assert done["type"] == "done" and done["content"] == "391"
    assert "".join(e["content"] for e in deltas) == done["content"]
    assert done["reasoning"] and "".join(e["reasoning"] for e in deltas) == done["reasoning"]
    assert done["metrics"]["ttft_ms"] > 0 and not done["metrics"]["usage_estimated"]
    messages.append({"role": "assistant", "content": done["content"], "metrics": done["metrics"]})
    saved = call(conv_path, "PUT", {"messages": messages, "pinned": True})
    assert saved["pinned"] and saved["messages"] == call(conv_path)["messages"] == messages
    assert call("/api/conversations")[0]["id"] == cid
    renamed = call(conv_path, "PUT", {"title": "private-chat-title"})
    assert "messages" not in renamed and call(conv_path)["messages"] == messages

    # Search covers titles and message text.
    def search(text):
        return call("/api/conversations?q=" + quote(text))
    asked = messages[0]["content"]
    asked = asked if isinstance(asked, str) else next(p["text"] for p in asked if p["type"] == "text")
    assert [c["id"] for c in search(asked.split()[0].upper())] == [cid] and not search("tidak-ada-kata-ini")
    assert search("private-chat")[0]["excerpt"] is None
    # A tab that is behind cannot replace newer messages.
    stale = {"count": len(messages) - 1, "last": "old"}
    call(conv_path, "PUT", {"messages": messages[:1], "seen": stale}, status=409)
    call("/api/chat/stream", "POST", {"provider_id": pid, "model": "mock-reasoner", "ref_id": cid, "params": {},
         "turn": {"keep": 0, "seen": stale, "add": [{"role": "user", "content": "x"}]}}, status=409)
    assert call(conv_path)["messages"] == messages

    # The browser sends only the new question. The server adds the stored messages.
    turn = {"provider_id": pid, "model": "mock-reasoner", "ref_id": cid, "params": chat["params"],
            "turn": {"keep": 2, "add": [{"role": "user", "content": "Tom hewan?"}]}}
    call("/api/chat/stream", "POST", {**turn, "ref_id": "unknown"}, status=404)
    call("/api/chat/stream", "POST", {**turn, "turn": {"keep": 3, "add": []}}, status=409)
    call("/api/chat/stream", "POST", {**turn, "turn": {"keep": 2, "add": []}}, status=400)
    call("/api/chat/stream", "POST", {**turn, "turn": {"keep": 2, "add": [{"role": "user"}]}}, status=400)
    assert call("/api/chat/stream", "POST", turn)[-1]["content"] == "Ya"
    grown = call(conv_path)["messages"]
    assert grown[:2] == messages and [m["content"] for m in grown[2:]] == ["Tom hewan?", "Ya"]
    assert call("/api/chat/stream", "POST", {**turn, "turn": {"keep": 1}})[-1]["content"] == "391"
    assert len(call(conv_path)["messages"]) == 2
    messages = call(conv_path)["messages"]

    older = call("/api/providers", "POST", {"name": "Legacy", "base_url": legacy.root + "/v1"})
    old_id = older["id"]
    legacy_chat = {**chat, "provider_id": old_id, "model": "mock-chat"}
    legacy_done = call("/api/chat/stream", "POST", legacy_chat)[-1]
    assert legacy_done["type"] == "done" and legacy_done["metrics"]["usage_estimated"]
    assert not next(p for p in call("/api/providers") if p["id"] == old_id)["use_stream_usage"]
    error = call("/api/chat/stream", "POST", {**chat, "model": "nonexistent"})[-1]
    assert error["type"] == "error" and error["metrics"]["status"] == "error"
    long_chat = {**chat, "ref_id": "interrupted", "messages": [{"role": "user", "content": "test " * 400}]}
    request = Request(api.root + "/api/chat/stream", data=json.dumps(long_chat).encode(),
                      headers={"Content-Type": "application/json"})
    with api.http.open(request, timeout=5) as response:
        for line in response:
            if line.startswith(b"data:") and json.loads(line[5:])["type"] == "delta":
                break
        assert mock.request("/active") == 1
    deadline = time.monotonic() + 5
    while mock.request("/active"):
        assert time.monotonic() < deadline, "Closing SSE must cancel the upstream request"
        time.sleep(0.1)

    # A saved conversation keeps its answer when the page closes, unless the user stops it.
    question = [{"role": "user", "content": "test " * 60}]
    other_chats = [call("/api/conversations", "POST", {"title": "Closed page", "messages": question})["id"] for _ in range(2)]
    for index, chat_id in enumerate(other_chats):
        saved_path = "/api/conversations/" + chat_id
        body = {**chat, "ref_id": chat_id, "messages": question}
        request = Request(api.root + "/api/chat/stream", data=json.dumps(body).encode(),
                          headers={"Content-Type": "application/json"})
        with api.http.open(request, timeout=5) as response:
            for line in response:
                if line.startswith(b"data:") and json.loads(line[5:])["type"] == "delta":
                    break
        assert call(saved_path)["answering"]["reasoning"]
        call("/api/chat/stream", "POST", body, status=409)
        call(saved_path, "PUT", {"messages": question}, status=409)
        if index:
            assert call(saved_path + "/stop", "POST")["stopped"]
        deadline = time.monotonic() + 8
        while call(saved_path + "/answer")["answering"]:
            assert time.monotonic() < deadline, "The answer must end without a browser"
            time.sleep(0.1)
        saved = call(saved_path)
        assert "answering" not in saved and len(saved["messages"]) == 2, saved
        answer = saved["messages"][1]
        assert ("error" in answer) == bool(index) and (index or answer["content"].endswith("test "))
        call(saved_path, "DELETE")
    call("/api/conversations/unknown/stop", "POST", status=404)
    deadline = time.monotonic() + 5
    while mock.request("/active"):
        assert time.monotonic() < deadline, "Stopping must cancel the upstream request"
        time.sleep(0.1)
    version = call("/api/version")
    assert not version["update"] and version["current"] is None

    assert "cpu_percent" in call("/api/system")
    vm = call("/api/vm")
    assert vm["on_gce"] and vm["fake"] and vm["status"] == "RUNNING"
    idle = call("/api/vm/autostop", "PUT", {"enabled": True, "idle_minutes": 10})
    assert idle["enabled"] and idle["idle_minutes"] == 10
    assert call("/api/vm/keepalive", "POST")["seconds_until_stop"] > 595
    call("/api/vm/stop", "POST", {"confirm": "NO"}, status=400)
    assert call("/api/vm/stop", "POST", {"confirm": "STOP"})["fake"]
    assert call("/api/vm")["status"] == "STOPPING"

    check_backup(api, other, folder, conv_path, path, password)
    call(conv_path, "DELETE")
    call(conv_path, status=404)
    moved = call(path, "PUT", {"base_url": legacy.root + "/v1"})
    assert not moved["has_key"]
    call(path, "DELETE")
    call("/api/providers/" + old_id, "DELETE")
    assert not any(p["id"] in [pid, old_id] for p in call("/api/providers"))
    cookie = {"Cookie": "; ".join(f"{c.name}={c.value}" for c in api.cookies)}
    copied = Client(api.root)
    copied.request("/api/vm", headers=cookie)
    call("/api/auth/logout", "POST")
    copied.request("/api/vm", status=401, headers=cookie)
    assert not call("/api/auth/status")["authenticated"]
    call("/api/vm", status=401)
    def rejected_attempt(index):
        client = Client(api.root)
        # The directly exposed binary must use the socket peer for rate limits.
        request = Request(api.root + "/api/auth/login", data=b'{"password":"invalid"}',
                          headers={"Content-Type": "application/json", "X-Forwarded-For": f"192.0.2.{index + 1}"})
        try:
            with client.http.open(request, timeout=5):
                raise AssertionError("Incorrect password accepted")
        except HTTPError as error:
            with error:
                return error.code

    with ThreadPoolExecutor(max_workers=12) as pool:
        attempts = list(pool.map(rejected_attempt, range(20)))
    assert attempts.count(401) == 10 and attempts.count(429) == 10, attempts
    call("/api/auth/login", "POST", {"password": password}, status=429)


def main():
    root = Path(__file__).resolve().parents[1]
    build = Path(os.environ.get("CARGO_TARGET_DIR", root / "target")) / "debug"
    ext = ".exe" if os.name == "nt" else ""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dashboard", type=Path, default=build / ("llm-dashboard" + ext))
    parser.add_argument("--mock", type=Path, default=build / "examples" / ("mock_llm" + ext))
    args = parser.parse_args()
    for path in (args.mock, args.dashboard):
        if not path.is_file():
            parser.error(f"Missing {path}. Build the example and dashboard first.")
    with tempfile.TemporaryDirectory(prefix="llm-api-") as temp, ExitStack() as stack:
        folder = Path(temp)
        mock = launch(stack, folder, args.mock.resolve(), "MOCK_BIND", "/v1/models", MOCK_REJECT_STREAM_OPTIONS="0")
        legacy = launch(stack, folder, args.mock.resolve(), "MOCK_BIND", "/v1/models", MOCK_REJECT_STREAM_OPTIONS="1")
        password = secrets.token_urlsafe(24)
        shared = dict(CLOUD_SHELL="false", LLM_CLOUDSHELL_PROJECT="", COOKIE_SECURE="0", TRUST_PROXY="0",
                      GOOGLE_OAUTH_CLIENT_ID="", GOOGLE_OAUTH_CLIENT_SECRET="", GOOGLE_OAUTH_REDIRECT_URI="",
                      HF_TOKEN="", OPENAI_API_KEY="", OLLAMA_BASE_URL="", VLLM_BASE_URL="", GCP_FAKE="1", GCP_ENABLE_POWER="1")
        api = launch(stack, folder, args.dashboard.resolve(), "BIND", "/api/health", APP_PASSWORD=password,
                     DATA_DIR=str(folder / "db"), SECRET_KEY=secrets.token_hex(32), **shared)
        # Without a password, on a local address.
        other = launch(stack, folder, args.dashboard.resolve(), "BIND", "/api/health", APP_PASSWORD="",
                       DATA_DIR=str(folder / "other"), SECRET_KEY=secrets.token_hex(32), **shared)
        check_api(api, mock, legacy, other, folder, password)
        if os.name != "nt":
            check_shutdown(lambda name: launch(stack, folder, args.dashboard.resolve(), "BIND", "/api/health", APP_PASSWORD="",
                                          DATA_DIR=str(folder / name), SECRET_KEY="5" * 64, **shared),
                           mock, (signal.SIGTERM, signal.SIGHUP))
        check_storage(folder / "db", ["test-private-key", "test-private-header", "hf_smoke_test", "private-system-prompt",
                                      "private-chat-title"])
        check_storage(folder / "other", ["test-private-key", "test-private-header"])
        for weak in ("", "elevenchars"):
            exposed = subprocess.run([str(args.dashboard.resolve())], cwd=folder, capture_output=True, timeout=15,
                                     env={**os.environ, "BIND": f"0.0.0.0:{free_port()}", "APP_PASSWORD": weak,
                                          "PUBLISHED_ON": "", "DATA_DIR": str(folder / "exposed")})
            assert exposed.returncode == 1 and b"APP_PASSWORD" in exposed.stderr, exposed.stderr
    print("Passed API integration smoke test")


if __name__ == "__main__":
    main()
