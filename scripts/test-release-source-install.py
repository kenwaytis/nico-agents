#!/usr/bin/env python3
"""Installer release-source handoff over loopback HTTP, with isolated homes."""
import functools
import http.server
import os
from pathlib import Path
import subprocess
import sys
import threading


class QuietHandler(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        prefix = "/proxy/https://github.com/kenwaytis/nico-agents/releases/download/"
        if self.path.startswith(prefix):
            self.path = "/release/" + self.path[len(prefix):]
        super().do_GET()

    def log_message(self, *_):
        pass


installer, fixture, sandbox, version = sys.argv[1:]
root = Path(sandbox)
label = "root" if os.geteuid() == 0 else "user"
with http.server.ThreadingHTTPServer(
    ("127.0.0.1", 0), functools.partial(QuietHandler, directory=fixture)
) as server:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{server.server_port}"
    home = root / "source-home"
    bindir = root / "source-system-bin"
    for path in (home, bindir):
        path.mkdir()
    config = root / "explicit-nico.toml"
    env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home / ".config"),
               NICO_CONFIG=str(config), NICO_SYSTEM_BIN_DIR=str(bindir),
               NICO_RELEASE_API=f"{base}/api///", NICO_RELEASE_DOWNLOAD=f"{base}/release///",
               NO_COLOR="1", NICO_LANG="en", NO_PROXY="127.0.0.1")
    env.pop("NICO_INSTALL_DIR", None)
    exe = (bindir if os.geteuid() == 0 else home / ".local/bin") / "nico"

    def install(*args):
        result = subprocess.run(
            ["sh", installer, "--no-setup", *args], env=env, stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=45,
        )
        assert result.returncode == 0, result.stdout

    install("--save-release-source")
    clean = {k: v for k, v in env.items() if k not in ("NICO_RELEASE_API", "NICO_RELEASE_DOWNLOAD")}

    def nico(*args):
        return subprocess.check_output([exe, *args], env=clean, text=True).strip()

    assert nico("--version") == f"nico {version}"
    assert nico("config", "get", "update.download_url") == f"{base}/release"
    assert nico("config", "get", "update.api_url") == f"{base}/api"
    assert "up to date" in nico("update", "--check")
    config.write_text('# operator comment\nworkspace = "docs"\n\n' + config.read_text())
    before = config.read_bytes()
    install("--download-url", f"{base}/release/")
    assert config.read_bytes() == before, "one-off installer override wrote to the config"
    install("--version", version, "--download-url", f"{base}/release/", "--save-release-source")
    assert config.read_bytes() == before, "reinstall changed unrelated configuration"
    install("--version", version, "--mirror", f"{base}/proxy///", "--save-release-source")
    assert nico("config", "get", "update.download_url") == f"{base}/proxy/https://github.com/kenwaytis/nico-agents/releases/download"
    assert nico("config", "get", "update.api_url") == f"{base}/api"
    assert config.read_text().startswith('# operator comment\nworkspace = "docs"')
    print(f"  ok   {label} install with --no-setup saves both sources; update reads them, reinstall preserves config")
