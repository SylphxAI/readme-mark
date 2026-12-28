#!/usr/bin/env python3
"""E2E parity, security, CLI, SIGTERM, and throughput/VmRSS verifier for mark-sx."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import pathlib
import signal
import socket
import statistics
import subprocess
import sys
import time

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent
SNAPS = ROOT / "tests" / "snapshots"


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def http_raw(port: int, payload: bytes, timeout: float = 5.0) -> tuple[int, dict[str, str], bytes]:
    with socket.create_connection(("127.0.0.1", port), timeout=timeout) as s:
        s.settimeout(timeout)
        s.sendall(payload)
        buf = bytearray()
        while True:
            try:
                chunk = s.recv(65536)
            except TimeoutError:
                break
            if not chunk:
                break
            buf.extend(chunk)
    head, sep, body = bytes(buf).partition(b"\r\n\r\n")
    if not (sep):
        raise AssertionError(f"incomplete HTTP response: {bytes(buf[:120])!r}")
    lines = head.decode("latin1").split("\r\n")
    status = int(lines[0].split()[1])
    hdrs: dict[str, str] = {}
    for ln in lines[1:]:
        k, _, v = ln.partition(":")
        hdrs[k.strip().lower()] = v.strip()
    return status, hdrs, body


def http_get(port: int, path: str, headers: dict[str, str] | None = None) -> tuple[int, dict[str, str], bytes]:
    req = f"GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n"
    for k, v in (headers or {}).items():
        req += f"{k}: {v}\r\n"
    req += "\r\n"
    return http_raw(port, req.encode("utf-8"))


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", required=True)
    ap.add_argument("--bench-n", type=int, default=1500)
    args = ap.parse_args()

    bin_path = str(pathlib.Path(args.bin).resolve())
    rev = "deadbeef1234"
    env_base = {
        "PATH": "/usr/bin:/bin",
        "SYLPHX_GIT_COMMIT_SHA": rev,
        "PUBLIC_BASE_URL": "https://mark.sylphx.com",
        "LIVE_CLIENT_FETCHES_PER_MIN": "3",
    }

    # 1. CLI contracts (--help, --version)
    hp = subprocess.run([bin_path, "--help"], env=env_base, cwd=str(ROOT), capture_output=True, text=True, check=True)
    if not (f"Sylphx Mark 0.1.0 (rev {rev})" in hp.stdout):
        raise AssertionError(hp.stdout)
    vp = subprocess.run([bin_path, "--version"], env=env_base, cwd=str(ROOT), capture_output=True, text=True, check=True)
    if not (f"rev {rev}" in vp.stdout):
        raise AssertionError(vp.stdout)

    # 2. Start server & measure cold start
    port = free_port()
    srv_env = {**env_base, "PORT": str(port)}
    t0 = time.perf_counter()
    proc = subprocess.Popen([bin_path], env=srv_env, cwd=str(ROOT), stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        while True:
            try:
                st, hdrs, body = http_get(port, "/health")
                if st == 200:
                    cold_ms = (time.perf_counter() - t0) * 1000.0
                    break
            except OSError:
                if proc.poll() is not None:
                    raise RuntimeError(f"server exited early rc={proc.returncode} err={proc.stderr.read()!r}")
                time.sleep(0.005)
        hj = json.loads(body.decode())
        if not (hj == {"ok": True, "service": "mark", "version": "0.1.0", "revision": rev}):
            raise AssertionError(hj)
        if not (hdrs["strict-transport-security"] == "max-age=31536000; includeSubDomains"):
            raise AssertionError
        if not (hdrs["x-content-type-options"] == "nosniff"):
            raise AssertionError
        if not (hdrs["referrer-policy"] == "no-referrer"):
            raise AssertionError

        # 3. Healthcheck subcommand
        hc = subprocess.run([bin_path, "healthcheck"], env=srv_env, cwd=str(ROOT), capture_output=True, timeout=5)
        if not (hc.returncode == 0):
            raise AssertionError(f"healthcheck failed rc={hc.returncode}")

        # 4. Byte-exact visual snapshot checks against real tests/snapshots/*.svg
        snap_names = sorted(
            [
                "badge-css-color",
                "badge-data-logo",
                "badge-escaped",
                "badge-flat-square",
                "badge-label-color",
                "badge-logo-color",
                "badge-logo-for-the-badge",
                "badge-logo-message-only",
                "badge-logo-named",
                "badge-logo-social",
                "badge-logo-unknown",
                "badge-message-only",
                "badge-plastic",
                "badge-social",
                "badge-static-v1",
                "score-flat",
                "score-for-the-badge",
                "score-logo",
                "score-logo-for-the-badge",
                "score-missing-value",
                "score-out-of-ten",
                "typing-center-multiline",
                "typing-default",
                "typing-native-form",
                "typing-root-dialect",
                "suffix-svg-badge",
            ]
        )
        import re

        def norm_keytimes_15(svg: str) -> str:
            def _r(m: re.Match[str]) -> str:
                parts = [p if "." not in p or len(p) <= 14 else f"{float(p):.14f}" for p in m.group(1).split(";")]
                return f'keyTimes="{";".join(parts)}"'
            return re.sub(r'keyTimes="([^"]+)"', _r, svg)

        exact = 0
        equiv_1e14 = 0
        mismatches = []
        for name in snap_names:
            url = (SNAPS / f"{name}.url").read_text(encoding="utf-8").strip()
            want = (SNAPS / f"{name}.svg").read_text(encoding="utf-8").strip()
            st, h, b = http_get(port, url)
            got = b.decode("utf-8", errors="replace").strip()
            if not (st == 200):
                raise AssertionError(f"{name} ({url}) -> HTTP {st}")
            if not (h["content-type"].startswith("image/svg+xml")):
                raise AssertionError(h)
            if not (h["access-control-allow-origin"] == "*"):
                raise AssertionError
            if not (h["cross-origin-resource-policy"] == "cross-origin"):
                raise AssertionError
            if not ("script-src 'none'" in h["content-security-policy"]):
                raise AssertionError
            if not ("immutable" in h["cache-control"]):
                raise AssertionError
            if not ("cdn-cache-control" in h and "cloudflare-cdn-cache-control" in h):
                raise AssertionError
            if got == want:
                exact += 1
                equiv_1e14 += 1
            elif norm_keytimes_15(got) == norm_keytimes_15(want):
                equiv_1e14 += 1
            else:
                mismatches.append((name, url, want[:180], got[:180]))
        if mismatches:
            for nm, u, w, g in mismatches[:6]:
                print(f"SNAP_DIFF {nm} ({u})\n  want: {w}\n  got : {g}", file=sys.stderr)
            raise AssertionError(f"snapshot mismatch: {len(mismatches)}/{len(snap_names)}")

        # 5. ETag & 304 Not Modified (exact, weak, wildcard, invalid ignored)
        st, h, b = http_get(port, "/badge/build-passing-brightgreen.svg")
        if not (st == 200):
            raise AssertionError
        etag = h["etag"]
        st304, h304, b304 = http_get(port, "/badge/build-passing-brightgreen.svg", {"If-None-Match": etag})
        if not (st304 == 304 and b304 == b"" and h304["etag"] == etag):
            raise AssertionError
        st304w, _, _ = http_get(port, "/badge/build-passing-brightgreen.svg", {"If-None-Match": f"W/{etag}"})
        if not (st304w == 304):
            raise AssertionError
        st200bad, _, b200bad = http_get(port, "/badge/build-passing-brightgreen.svg", {"If-None-Match": "bad-etag"})
        if not (st200bad == 200 and len(b200bad) == len(b)):
            raise AssertionError

        # 6. Catalog, API negotiation, static assets, redirects, icons, hero, 404/unsupported
        st, h, b = http_get(port, "/api/v1/catalog")
        cat = json.loads(b.decode())
        if not (st == 200 and cat["brand_icons"] > 3000 and cat["skill_icons"] > 50):
            raise AssertionError(cat)

        st, h, b = http_get(port, "/api", {"Accept": "application/json, text/html;q=0.1"})
        if not (st == 200 and "application/json" in h["content-type"] and h["vary"] == "Accept"):
            raise AssertionError
        st, h, _ = http_get(port, "/api", {"Accept": "text/html"})
        if not (st == 302 and h["location"] == "/docs" and h["vary"] == "Accept"):
            raise AssertionError
        st, h, _ = http_get(port, "/api", {"Accept": "text/html, application/json;q=0"})
        if not (st == 302 and h["location"] == "/docs"):
            raise AssertionError
        st, h, _ = http_get(port, "/privacy")
        if not (st == 301 and h["location"] == "/legal/privacy"):
            raise AssertionError
        st, h, _ = http_get(port, "/login")
        if not (st == 302 and h["location"] == "https://sylphx.com/login"):
            raise AssertionError

        st, h, b = http_get(port, "/icons?i=js,ts,rust&theme=light&perline=3")
        if not (st == 200 and b"<svg" in b and b"<path" in b):
            raise AssertionError
        st, h, b = http_get(port, "/api/v1/mark/hero?text=Mark&desc=Pure+Silex&theme=ocean&layout=left")
        if not (st == 200 and b"Pure Silex" in b and b"#04111E" in b):
            raise AssertionError
        st, h, b = http_get(port, "/api?type=waving&text=Hello&color=gradient")
        if not (st == 200 and b"Hello" in b and b"<path" in b):
            raise AssertionError
        st, h, b = http_get(port, "/api/v1/mark/deploy?service=Edge")
        if not (st == 200 and b"Deploy on" in b and b"Edge" in b):
            raise AssertionError

        for route, ctype_pfx in [
            ("/", "text/html"),
            ("/docs", "text/html"),
            ("/legal/privacy", "text/html"),
            ("/llms.txt", "text/plain"),
            ("/robots.txt", "text/plain"),
            ("/site.css", "text/css"),
            ("/favicon.svg", "image/svg+xml"),
        ]:
            st, h, b = http_get(port, route)
            if not (st == 200 and h["content-type"].startswith(ctype_pfx) and len(b) > 20):
                raise AssertionError((route, st, h))

        # Unknown badge family -> 200 unsupported SVG; unknown web path -> 404 HTML
        st, h, b = http_get(port, "/codecov/c/github/org/repo")
        if not (st == 200 and b"unsupported" in b and "max-age=300" in h["cache-control"]):
            raise AssertionError
        st, h, b = http_get(port, "/missing-page-xyz")
        if not (st == 404 and "text/html" in h["content-type"]):
            raise AssertionError

        # 7. Anti-smuggling checks
        st, _, _ = http_raw(port, b"GET /health HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n")
        if not (st == 400):
            raise AssertionError(st)
        st, _, _ = http_raw(port, b"GET /health HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\r\nhello")
        if not (st == 400):
            raise AssertionError(st)
        st, _, _ = http_raw(port, b"GET /../etc/passwd\\foo HTTP/1.1\r\nHost: x\r\n\r\n")
        if not (st == 400):
            raise AssertionError(st)

        # 8. Live route per-client budget (LIVE_CLIENT_FETCHES_PER_MIN=3)
        live_bodies = [http_get(port, "/github/stars/SylphxAI/readme-mark")[2] for _ in range(4)]
        if not (b"requires craton::tls" in live_bodies[0] and b"rate limit" in live_bodies[3]):
            raise AssertionError(live_bodies)

        # 9. Read VmRSS before sustained keep-alive bench
        vmrss_kb = 0
        for ln in pathlib.Path(f"/proc/{proc.pid}/status").read_text().splitlines():
            if ln.startswith("VmRSS:"):
                vmrss_kb = int(ln.split()[1])

        # 10. Throughput & latency bench (keep-alive /badge/build-passing-brightgreen + /health)
        def bench(path: str, n: int) -> tuple[float, float, float, float]:
            req = f"GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: keep-alive\r\n\r\n".encode()
            lat_ms: list[float] = []
            t_start = time.perf_counter()
            done = 0
            while done < n:
                with socket.create_connection(("127.0.0.1", port), timeout=5.0) as s:
                    batch = min(64, n - done)
                    for _ in range(batch):
                        ts = time.perf_counter()
                        s.sendall(req)
                        data = bytearray()
                        while b"\r\n\r\n" not in data:
                            data.extend(s.recv(4096))
                        hdr, _, rest = bytes(data).partition(b"\r\n\r\n")
                        cl = 0
                        for ln in hdr.decode("latin1").split("\r\n")[1:]:
                            if ln.lower().startswith("content-length:"):
                                cl = int(ln.split(":", 1)[1].strip())
                        while len(rest) < cl:
                            rest += s.recv(65536)
                        lat_ms.append((time.perf_counter() - ts) * 1000.0)
                        done += 1
            dur = time.perf_counter() - t_start
            lat_ms.sort()
            return (
                n / dur,
                lat_ms[len(lat_ms) // 2],
                lat_ms[int(len(lat_ms) * 0.95)],
                lat_ms[int(len(lat_ms) * 0.99)],
            )

        h_rps, h_p50, h_p95, h_p99 = bench("/health", args.bench_n)
        b_rps, b_p50, b_p95, b_p99 = bench("/badge/build-passing-brightgreen", args.bench_n)

        # 11. Graceful SIGTERM drain
        proc.send_signal(signal.SIGTERM)
        rc = proc.wait(timeout=5)
        if not (rc == 0):
            raise AssertionError(f"SIGTERM exit rc={rc}")
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=5)

    report = {
        "e2e_ok": True,
        "snapshots_byte_exact": f"{exact}/{len(snap_names)}",
        "snapshots_equiv_1e14": f"{equiv_1e14}/{len(snap_names)}",
        "brand_icons": cat["brand_icons"],
        "skill_icons": cat["skill_icons"],
        "cold_start_ms": round(cold_ms, 2),
        "vmrss_kb": vmrss_kb,
        "health_rps": round(h_rps, 1),
        "health_p50_ms": round(h_p50, 3),
        "health_p95_ms": round(h_p95, 3),
        "health_p99_ms": round(h_p99, 3),
        "badge_rps": round(b_rps, 1),
        "badge_p50_ms": round(b_p50, 3),
        "badge_p95_ms": round(b_p95, 3),
        "badge_p99_ms": round(b_p99, 3),
        "sigterm_rc": rc,
    }
    print(json.dumps(report, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
