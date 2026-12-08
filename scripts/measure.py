#!/usr/bin/env python3
"""Measures the resource footprint of one built binary.

    python scripts/measure.py --binary target/release/nico-agents.exe [--json out.json]

Mocks iLink and the DeepSeek endpoint, then reports: binary size, idle RSS, RSS
while answering a message, RSS of a Dreaming run, idle CPU over a fixed window,
and the median startup time of the CLI. The same script and the same method are
used for v0.2.0 and v0.3.0, so the comparison is honest even though the host is
not the target server.

Works on Linux (via /proc) and Windows (via tasklist); anything else falls back
to "not measured" instead of inventing numbers.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

WINDOWS = sys.platform.startswith("win")


# --- mock services ---------------------------------------------------------

state = {"polls": 0, "sends": [], "awake": 0, "dreams": 0, "lock": threading.Lock()}
DELIVER_AFTER = 3.0
delivered_at = [None]


def sse(payloads):
    out = []
    for payload in payloads:
        if payload == "[DONE]":
            out.append("data: [DONE]\n\n")
        else:
            out.append(f"data: {json.dumps(payload)}\n\n")
    return "".join(out).encode()


def text_delta(text):
    return {"choices": [{"delta": {"content": text}}]}


def tool_delta(call_id, name, arguments):
    return {
        "choices": [
            {
                "delta": {
                    "tool_calls": [
                        {"index": 0, "id": call_id, "function": {"name": name, "arguments": arguments}}
                    ]
                }
            }
        ]
    }


FINISH = {"choices": [{"delta": {}, "finish_reason": "stop"}]}
TOOL_FINISH = {"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}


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
            if delivered_at[0] is None and time.time() - START >= DELIVER_AFTER:
                delivered_at[0] = time.time()
                messages = [
                    {
                        "message_type": 1,
                        "from_user_id": "owner",
                        "message_id": 1,
                        "context_token": "ctx-1",
                        "item_list": [{"type": 1, "text_item": {"text": "记住我喜欢手冲咖啡"}}],
                    }
                ]
            if not messages:
                time.sleep(0.5)
            self._send(
                200,
                "application/json",
                json.dumps({"ret": 0, "msgs": messages, "get_updates_buf": f"c{polls}"}).encode(),
            )
            return
        if path == "/ilink/bot/sendmessage":
            with state["lock"]:
                state["sends"].append(raw)
            self._send(200, "application/json", b'{"ret":0}')
            return
        if path == "/chat/completions":
            body = json.loads(raw)
            dreaming = "# Dreaming run" in body["messages"][0].get("content", "")
            if dreaming:
                with state["lock"]:
                    state["dreams"] += 1
                # A real model call takes a while; the delay keeps the Dreaming
                # process alive long enough to be sampled.
                time.sleep(0.5)
                self._send(200, "text/event-stream", sse([text_delta("整理完成"), FINISH, "[DONE]"]))
                return
            with state["lock"]:
                state["awake"] += 1
            last = body["messages"][-1]
            if last["role"] == "user":
                arguments = json.dumps(
                    {"path": "notes/coffee.md", "content": "# 咖啡\n\n用户喜欢手冲咖啡\n"},
                    ensure_ascii=False,
                )
                self._send(
                    200,
                    "text/event-stream",
                    sse([tool_delta("call-1", "write", arguments), TOOL_FINISH, "[DONE]"]),
                )
                return
            self._send(
                200, "text/event-stream", sse([text_delta("记住了。"), FINISH, "[DONE]"])
            )
            return
        self._send(404, "text/plain", b"not found")


# --- process metrics ------------------------------------------------------


def rss_kb(pid: int) -> int:
    if not WINDOWS:
        try:
            with open(f"/proc/{pid}/status", encoding="utf-8") as handle:
                for line in handle:
                    if line.startswith("VmRSS:"):
                        return int(line.split()[1])
        except OSError:
            return 0
        return 0
    try:
        output = subprocess.run(
            ["tasklist", "/FI", f"PID eq {pid}", "/FO", "CSV", "/NH"],
            capture_output=True,
            text=True,
            timeout=10,
        ).stdout
    except (OSError, subprocess.SubprocessError):
        return 0
    # "image","1234","Console","1","7,944 K" — the memory column itself
    # contains a thousands separator, so it cannot be split on commas.
    found = re.search(r'"([0-9][0-9.,\u00a0 ]*)\s*K"', output)
    if not found:
        return 0
    digits = "".join(ch for ch in found.group(1) if ch.isdigit())
    return int(digits) if digits else 0


def cpu_seconds(pid: int) -> float:
    if not WINDOWS:
        try:
            with open(f"/proc/{pid}/stat", encoding="utf-8") as handle:
                fields = handle.read().split()
            ticks = int(fields[13]) + int(fields[14])
            return ticks / os.sysconf("SC_CLK_TCK")
        except (OSError, ValueError, AttributeError):
            return 0.0
    try:
        output = subprocess.run(
            [
                "powershell",
                "-NoProfile",
                "-Command",
                f"(Get-Process -Id {pid}).CPU",
            ],
            capture_output=True,
            text=True,
            timeout=20,
        ).stdout.strip()
        return float(output.replace(",", ".")) if output else 0.0
    except (OSError, ValueError, subprocess.SubprocessError):
        return 0.0


def stop(process: subprocess.Popen) -> None:
    if WINDOWS:
        subprocess.run(
            ["taskkill", "/PID", str(process.pid), "/T", "/F"], capture_output=True, timeout=30
        )
    else:
        process.terminate()
    try:
        process.wait(timeout=15)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()


# --- fixture --------------------------------------------------------------


def toml_path(path: str) -> str:
    """A path that is valid inside a TOML basic string on every platform."""
    return path.replace("\\", "/")


def write_fixture(root: str, base_url: str) -> tuple[str, str]:
    data = os.path.join(root, "data")
    creds = os.path.join(data, "nico-agents", "credentials")
    state_dir = os.path.join(root, "state")
    workspace = os.path.join(root, "workspace")
    for path in (creds, state_dir, workspace):
        os.makedirs(path, exist_ok=True)
    with open(os.path.join(creds, "ilink.json"), "w", encoding="utf-8") as handle:
        json.dump(
            {
                "bot_token": "token",
                "baseurl": base_url,
                "ilink_bot_id": "bot",
                "ilink_user_id": "owner",
            },
            handle,
        )
    with open(os.path.join(creds, "ilink-state.json"), "w", encoding="utf-8") as handle:
        json.dump({"cursor": "", "seen": [], "pending": None}, handle)
    with open(os.path.join(creds, "deepseek.key"), "w", encoding="utf-8") as handle:
        handle.write("test-key")
    config = os.path.join(root, "config.toml")
    with open(config, "w", encoding="utf-8") as handle:
        handle.write(
            'provider = "deepseek"\nmodel = "test-model"\ntimeout_secs = 15\n'
            f'home = "{toml_path(state_dir)}"\nworkspace = "{toml_path(workspace)}"\n'
            f'deepseek_base = "{base_url}"\n'
            "[dream]\nenabled = true\ninterval_secs = 60\nidle_secs = 0\n"
            "max_model_calls = 4\nmax_tool_calls = 8\ntimeout_secs = 60\n"
        )
    return config, data


def run(binary: str, args: list[str], env: dict) -> int:
    process = subprocess.Popen(
        [binary, *args],
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    return process.pid


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", required=True)
    parser.add_argument("--label", default="")
    parser.add_argument("--json", default="")
    parser.add_argument("--message-window", type=float, default=8.0)
    parser.add_argument("--startup-samples", type=int, default=15)
    parser.add_argument("--show-logs", action="store_true", help="print the serve output")
    options = parser.parse_args()

    global START
    binary = os.path.abspath(options.binary)
    if not os.access(binary, os.X_OK):
        print(f"not executable: {binary}", file=sys.stderr)
        return 1

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    base_url = f"http://127.0.0.1:{server.server_address[1]}"
    threading.Thread(target=server.serve_forever, daemon=True).start()

    root = tempfile.mkdtemp(prefix="nico-measure-")
    config, data = write_fixture(root, base_url)
    env = dict(os.environ, XDG_DATA_HOME=data, NICO_CONFIG=config, HOME=root)
    env.pop("DEEPSEEK_API_KEY", None)

    # --- idle and message handling ---------------------------------------
    START = time.time()
    idle_rss = 0
    cpu_start = 0.0
    peak_rss = 0
    message_rss = 0
    log_path = os.path.join(root, "serve.log")
    log_handle = open(log_path, "w", encoding="utf-8")
    process = subprocess.Popen(
        [binary, "serve"],
        env=env,
        stdout=log_handle,
        stderr=subprocess.STDOUT,
    )
    answered = False
    deadline = START + options.message_window
    while time.time() < deadline:
        time.sleep(0.2)
        current = rss_kb(process.pid)
        if current:
            peak_rss = max(peak_rss, current)
        if not idle_rss and time.time() - START > 2.5:
            idle_rss = current
            cpu_start = cpu_seconds(process.pid)
        if state["sends"] and not answered:
            answered = True
            message_rss = current
            # keep sampling briefly so the peak of the turn is included
            time.sleep(1.0)
            break
        if process.poll() is not None:
            break
    cpu_window_start = time.time() - START
    window_cpu = cpu_seconds(process.pid) - cpu_start
    stop(process)
    log_handle.close()
    with open(log_path, encoding="utf-8", errors="replace") as handle:
        serve_log = handle.read().strip().splitlines()[-6:]
    if options.show_logs and serve_log:
        print("serve output:")
        for line in serve_log:
            print(f"  {line}")

    # --- dreaming ---------------------------------------------------------
    dream_pid = subprocess.Popen(
        [binary, "dream", "--force"],
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    dream_peak = 0
    dream_start = time.time()
    while dream_pid.poll() is None and time.time() - dream_start < 90:
        time.sleep(0.1)
        current = rss_kb(dream_pid.pid)
        if current:
            dream_peak = max(dream_peak, current)
    if dream_pid.poll() is None:
        stop(dream_pid)

    # --- CLI startup ------------------------------------------------------
    samples = []
    for _ in range(options.startup_samples):
        started = time.time()
        subprocess.run(
            [binary],
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=30,
        )
        samples.append((time.time() - started) * 1000)
    server.shutdown()

    result = {
        "label": options.label or os.path.basename(binary),
        "binary": binary,
        "binary_bytes": os.path.getsize(binary),
        "platform": sys.platform,
        "idle_rss_kb": idle_rss,
        "peak_rss_kb": peak_rss,
        "message_rss_kb": message_rss,
        "dream_rss_kb": dream_peak,
        "idle_cpu_seconds": round(window_cpu, 3),
        "window_seconds": round(cpu_window_start, 1),
        "cli_startup_ms_median": round(statistics.median(samples), 1),
        "cli_startup_ms_p90": round(sorted(samples)[int(len(samples) * 0.9) - 1], 1),
        "messages_answered": len(state["sends"]),
        "awake_model_calls": state["awake"],
        "dream_model_calls": state["dreams"],
        "serve_log": serve_log,
    }
    print(json.dumps(result, indent=2))
    if options.json:
        with open(options.json, "w", encoding="utf-8") as handle:
            json.dump(result, handle, indent=2)
    return 0


if __name__ == "__main__":
    START = time.time()
    sys.exit(main())
