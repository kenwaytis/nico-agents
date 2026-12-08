#!/usr/bin/env python3
"""Finite soak test for nico-agents.

Mocks iLink (getupdates/sendmessage) and the DeepSeek chat endpoint, drives the
release binary through messages with document tool calls, lets scheduled Dreaming
run, then reports counts and resource use.
"""
import json
import os
import signal
import subprocess
import tempfile
import time
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

DURATION = float(os.environ.get("SOAK_SECS", "75"))
MESSAGES = int(os.environ.get("SOAK_MESSAGES", "24"))
OUTAGE_AT = int(os.environ.get("SOAK_OUTAGE_AT", "10"))

state = {
    "polls": 0,
    "sends": [],
    "dreams": 0,
    "awake": 0,
    "outage_until": 0.0,
    "sent_messages": 0,
    "tool_calls": 0,
    "lock": threading.Lock(),
}


def sse(chunks):
    body = "".join(chunks).encode()
    return body


def delta(content):
    return f"data: {json.dumps({'choices': [{'delta': {'content': content}}]})}\n\n"


def tool_delta(call_id, name, args):
    payload = {
        "choices": [
            {
                "delta": {
                    "tool_calls": [
                        {
                            "index": 0,
                            "id": call_id,
                            "function": {"name": name, "arguments": args},
                        }
                    ]
                }
            }
        ]
    }
    return f"data: {json.dumps(payload)}\n\n"


FINISH = f"data: {json.dumps({'choices': [{'delta': {}, 'finish_reason': 'stop'}]})}\n\n"
TOOL_FINISH = f"data: {json.dumps({'choices': [{'delta': {}, 'finish_reason': 'tool_calls'}]})}\n\n"
DONE = "data: [DONE]\n\n"


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def _send(self, status, content_type, body):
        self.send_response(status)
        self.send_header("content-type", content_type)
        self.send_header("content-length", str(len(body)))
        self.send_header("connection", "close")
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        length = int(self.headers.get("content-length", "0"))
        raw = self.rfile.read(length) if length else b""
        path = self.path.split("?")[0]
        if path == "/ilink/bot/getupdates":
            with state["lock"]:
                state["polls"] += 1
                polls = state["polls"]
                messages = []
                if polls <= MESSAGES:
                    idx = polls
                    messages = [
                        {
                            "message_type": 1,
                            "from_user_id": "owner",
                            "message_id": idx,
                            "context_token": f"ctx-{idx}",
                            "item_list": [
                                {"type": 1, "text_item": {"text": f"第 {idx} 条消息"}}
                            ],
                        }
                    ]
                    state["sent_messages"] += 1
                else:
                    empty = True
            if not messages:
                time.sleep(1.0)
            self._send(
                200,
                "application/json",
                json.dumps(
                    {"ret": 0, "msgs": messages, "get_updates_buf": f"cursor-{polls}"}
                ).encode(),
            )
            return
        if path == "/ilink/bot/sendmessage":
            with state["lock"]:
                state["sends"].append(json.loads(raw)["msg"]["item_list"][0]["text_item"]["text"])
            self._send(200, "application/json", b'{"ret":0}')
            return
        if path == "/chat/completions":
            body = json.loads(raw)
            system = body["messages"][0]["content"]
            dream = "# Dreaming run" in system
            if dream:
                with state["lock"]:
                    state["dreams"] += 1
                self._send(200, "text/event-stream", sse([delta("整理完成"), FINISH, DONE]))
                return
            with state["lock"]:
                outage = time.time() < state["outage_until"]
                state["awake"] += 1
            if outage:
                self._send(503, "application/json", b'{"error":"unavailable"}')
                return
            last = body["messages"][-1]
            user_text = ""
            for message in reversed(body["messages"]):
                if message["role"] == "user":
                    user_text = message.get("content") or ""
                    break
            if last["role"] == "user":
                with state["lock"]:
                    state["tool_calls"] += 1
                    n = state["tool_calls"]
                args = json.dumps(
                    {"path": f"memory/soak-{n}.md", "content": f"# soak {n}\n\n来自第 {n} 条消息的经历\n"},
                    ensure_ascii=False,
                )
                self._send(
                    200,
                    "text/event-stream",
                    sse([tool_delta(f"call-{n}", "write", args), TOOL_FINISH, DONE]),
                )
                return
            self._send(200, "text/event-stream", sse([delta(f"收到：{user_text}"), FINISH, DONE]))
            return
        self._send(404, "text/plain", b"not found")


def rss_kb(pid):
    try:
        with open(f"/proc/{pid}/status") as fh:
            for line in fh:
                if line.startswith("VmRSS:"):
                    return int(line.split()[1])
    except OSError:
        return 0
    return 0


def cpu_ticks(pid):
    try:
        with open(f"/proc/{pid}/stat") as fh:
            parts = fh.read().split()
        return int(parts[13]) + int(parts[14])
    except OSError:
        return 0


def main():
    root = tempfile.mkdtemp(prefix="nico-soak-")
    data = os.path.join(root, "data")
    creds = os.path.join(data, "nico-agents/credentials")
    state_dir = os.path.join(root, "state")
    workspace = os.path.join(root, "workspace")
    for path in (creds, state_dir, workspace):
        os.makedirs(path, exist_ok=True)

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    port = server.server_address[1]
    base = f"http://127.0.0.1:{port}"
    threading.Thread(target=server.serve_forever, daemon=True).start()

    with open(os.path.join(creds, "ilink.json"), "w") as fh:
        json.dump({"bot_token": "t", "baseurl": base, "ilink_bot_id": "b", "ilink_user_id": "owner"}, fh)
    with open(os.path.join(creds, "ilink-state.json"), "w") as fh:
        json.dump({"cursor": "", "seen": [], "pending": None}, fh)
    with open(os.path.join(creds, "deepseek.key"), "w") as fh:
        fh.write("test-key")
    sessions = os.path.join(workspace, "sessions")
    os.makedirs(sessions, exist_ok=True)
    with open(os.path.join(sessions, "earlier.jsonl"), "w") as fh:
        for index in range(6):
            fh.write(
                json.dumps(
                    [
                        {"role": "user", "content": f"早先的经历 {index}", "_at": 1767225600000 + index},
                        {"role": "assistant", "content": "记住了"},
                    ],
                    ensure_ascii=False,
                )
                + "\n"
            )
    config = os.path.join(root, "config.toml")
    with open(config, "w") as fh:
        fh.write(
            f'provider = "deepseek"\nmodel = "test-model"\ntimeout_secs = 15\n'
            f'home = "{state_dir}"\nworkspace = "{workspace}"\n'
            f'sessions = "{workspace}/sessions"\ndeepseek_base = "{base}"\n'
            f"[dream]\nenabled = true\ninterval_secs = 60\nidle_secs = 0\n"
            f"max_model_calls = 4\nmax_tool_calls = 8\ntimeout_secs = 60\nexperience_bytes = 32768\n"
        )

    repo = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    binary = os.environ.get("NICO_BIN", os.path.join(repo, "target/release/nico-agents"))
    if not os.access(binary, os.X_OK):
        raise SystemExit(f"build the release binary first: cargo build --release ({binary})")
    binary = os.path.abspath(binary)
    env = dict(
        os.environ,
        XDG_DATA_HOME=data,
        NICO_CONFIG=config,
        HOME=root,
    )
    started = time.time()
    proc = subprocess.Popen(
        [binary, "serve"], env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT
    )
    time.sleep(3)
    idle_rss = rss_kb(proc.pid)
    idle_cpu = cpu_ticks(proc.pid)

    outage_done = False
    peak_rss = idle_rss
    last_rss = idle_rss
    while time.time() - started < DURATION:
        time.sleep(1)
        current = rss_kb(proc.pid)
        peak_rss = max(peak_rss, current)
        last_rss = current
        if not outage_done and state["sent_messages"] >= OUTAGE_AT:
            outage_done = True
            with state["lock"]:
                state["outage_until"] = time.time() + 4
        if proc.poll() is not None:
            break

    load_cpu = cpu_ticks(proc.pid)
    elapsed = time.time() - started
    proc.send_signal(signal.SIGTERM)
    stop_started = time.time()
    try:
        proc.wait(timeout=15)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait()
    stop_elapsed = time.time() - stop_started
    output = proc.stdout.read().decode(errors="replace")
    server.shutdown()

    sessions = os.path.join(workspace, "sessions")
    records = sorted(f for f in os.listdir(sessions)) if os.path.isdir(sessions) else []
    memory_docs = sorted(os.listdir(os.path.join(workspace, "memory"))) if os.path.isdir(os.path.join(workspace, "memory")) else []
    dream_dir = os.path.join(state_dir, "dreams")
    runs = sorted(os.listdir(dream_dir)) if os.path.isdir(dream_dir) else []
    size = os.path.getsize(binary)

    runs_listing = []
    for name in runs:
        path = os.path.join(dream_dir, name)
        runs_listing.append((name, os.path.getsize(path)))
    print(json.dumps({
        "elapsed_s": round(elapsed, 1),
        "sent_messages": state["sent_messages"],
        "replies": len(state["sends"]),
        "replies_unique": len(set(state["sends"])),
        "polls": state["polls"],
        "awake_model_calls": state["awake"],
        "dream_model_calls": state["dreams"],
        "workspace_docs": memory_docs,
        "session_records": records,
        "dream_runs": runs_listing,
        "idle_rss_kb": idle_rss,
        "peak_rss_kb": peak_rss,
        "final_rss_kb": last_rss,
        "cpu_seconds": round((load_cpu - idle_cpu) / os.sysconf("SC_CLK_TCK"), 2),
        "binary_bytes": size,
        "sigterm_exit_s": round(stop_elapsed, 2),
        "exit_code": proc.returncode,
        "log": output.splitlines(),
    }, indent=2, ensure_ascii=False))


if __name__ == "__main__":
    main()
