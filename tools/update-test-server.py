"""Local stand-in for GitHub's "latest release", to test the in-app update on a PC.

It serves a release JSON in the same shape as GitHub's and the installer file, with
the SHA-256 digest GitHub would list. The app only accepts an installer whose digest
matches, so this checks the whole path: download, checksum, silent install, relaunch.

1. Build an installer with a NEWER version than the one installed, for example
   1.6.2 (version bump on a test branch, built by the Windows build workflow).
2. Run this script with that installer:
       python tools/update-test-server.py TokenPulse_1.6.2_x64-setup.exe --version 1.6.2
3. In another PowerShell window, start the INSTALLED app (1.6.1) with the URL set:
       $env:TOKENPULSE_UPDATE_URL = "http://127.0.0.1:8765/releases/latest"
       & "$env:LOCALAPPDATA\\Programs\\TokenPulse\\tokenpulse.exe"
   The app must be closed first, or the variable is not read.
4. Wait for "Restart to update" in the banner, then click it. The app should close,
   install the new version without a window, and open again.

Only this PC is affected. The variable is read only when it is set. Stop the script
with Ctrl+C when done.
"""

import argparse
import hashlib
import http.server
import json
import pathlib
import sys


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("installer", help="the newer installer, named TokenPulse_<version>_x64-setup.exe")
    parser.add_argument("--version", required=True, help="the version inside the installer, such as 1.6.2")
    parser.add_argument("--port", type=int, default=8765)
    args = parser.parse_args()

    path = pathlib.Path(args.installer)
    if not path.is_file():
        print(f"not a file: {path}", file=sys.stderr)
        return 2
    name = f"TokenPulse_{args.version}_x64-setup.exe"
    if path.name != name:
        print(f"rename the installer to {name}: the app looks for that name", file=sys.stderr)
        return 2

    data = path.read_bytes()
    digest = hashlib.sha256(data).hexdigest()
    base = f"http://127.0.0.1:{args.port}"
    release = {
        "tag_name": f"v{args.version}",
        "draft": False,
        "prerelease": False,
        "assets": [
            {
                "name": name,
                "browser_download_url": f"{base}/download/{name}",
                "digest": f"sha256:{digest}",
                "size": len(data),
            }
        ],
    }
    body = json.dumps(release).encode("utf-8")

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:  # noqa: N802 (name required by http.server)
            if self.path == "/releases/latest":
                self._send(body, "application/json")
            elif self.path == f"/download/{name}":
                self._send(data, "application/octet-stream")
            else:
                self.send_error(404)

        def _send(self, payload: bytes, kind: str) -> None:
            self.send_response(200)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

        def log_message(self, fmt: str, *values) -> None:  # keep the console readable
            print("request:", fmt % values)

    print(f"serving {name} ({len(data)} bytes, sha256 {digest[:16]}...) on {base}")
    print(f"set TOKENPULSE_UPDATE_URL to {base}/releases/latest in the app's environment")
    http.server.ThreadingHTTPServer(("127.0.0.1", args.port), Handler).serve_forever()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
