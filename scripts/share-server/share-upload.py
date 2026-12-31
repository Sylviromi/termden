#!/usr/bin/env python3
"""Takes result sets that termdenctl uploads and puts them under /var/lib/share.

POST /upload?hours=1|24|168 with headers X-Termden-Key (hex ed25519 public
key of the PC's relay identity), X-Termden-Time (unix seconds) and
X-Termden-Sig (hex signature of "termden-share\\n<hours>\\n<time>\\n<sha256 hex
of the body>"). The body is a JSON line [[name, size], ...] and then those
files back to back. The reply is the set's link.
"""

import hashlib
import json
import os
import re
import secrets
import shutil
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey

SHARE = "/var/lib/share"
TMP = "/var/lib/share/.tmp"
URL = "https://share.rivynaut.com"
# Cloudflare's free plan refuses request bodies over 100 MB.
MAX_BODY = 95 << 20
PER_KEY = 500 << 20
TOTAL = 10 << 30
HOURS = {1, 24, 168}
NAME = re.compile(r"^(\d{1,4}\.[a-z0-9]{1,8}|index\.html)$")
SKEW = 300

quota = threading.Lock()
slots = threading.BoundedSemaphore(4)


def usage():
    """Bytes in live sets, in total and per uploading key."""
    total, per = 0, {}
    for token in os.listdir(SHARE):
        d = os.path.join(SHARE, token)
        try:
            owner = open(os.path.join(d, "owner")).read().strip()
            size = sum(e.stat().st_size for e in os.scandir(d) if e.is_file())
        except OSError:
            continue
        total += size
        per[owner] = per.get(owner, 0) + size
    return total, per


def check(key, stamp, sig, hours, digest):
    """Why the upload is refused, or None."""
    try:
        stamp = int(stamp)
        pub = Ed25519PublicKey.from_public_bytes(bytes.fromhex(key))
        pub.verify(bytes.fromhex(sig), f"termden-share\n{hours}\n{stamp}\n{digest}".encode())
    except (ValueError, InvalidSignature):
        return "bad signature"
    if abs(time.time() - stamp) > SKEW:
        return "the PC clock is off by more than 5 minutes"
    return None


class Upload(BaseHTTPRequestHandler):
    # A client that stops sending frees its slot instead of holding it.
    timeout = 60

    def reply(self, code, text):
        body = (text + "\n").encode()
        self.send_response(code)
        self.send_header("Content-Type", "text/plain; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        url = urlparse(self.path)
        if url.path != "/upload":
            return self.reply(404, "not found")
        try:
            hours = int(parse_qs(url.query).get("hours", [""])[0])
            length = int(self.headers.get("Content-Length", ""))
        except ValueError:
            return self.reply(400, "need hours and Content-Length")
        if hours not in HOURS:
            return self.reply(400, "a link lasts 1, 24 or 168 hours")
        if length > MAX_BODY:
            return self.reply(413, f"set over {MAX_BODY >> 20} MiB")
        key = self.headers.get("X-Termden-Key", "")
        if not slots.acquire(blocking=False):
            return self.reply(503, "the share server is busy, try again")
        token = secrets.token_hex(16)
        tmp = os.path.join(TMP, token)
        try:
            err = self.receive(tmp, length)
            if err is None:
                err = check(
                    key,
                    self.headers.get("X-Termden-Time", ""),
                    self.headers.get("X-Termden-Sig", ""),
                    hours,
                    self.digest,
                )
            if err:
                return self.reply(400, err)
            with quota:
                total, per = usage()
                if per.get(key, 0) + length > PER_KEY:
                    return self.reply(507, f"this PC already shares {PER_KEY >> 20} MiB, wait for links to expire")
                if total + length > TOTAL:
                    return self.reply(507, "the share server is full, try later")
                with open(os.path.join(tmp, "owner"), "w") as f:
                    f.write(key)
                with open(os.path.join(tmp, "expires"), "w") as f:
                    f.write(str(int(time.time()) + hours * 3600))
                os.chmod(tmp, 0o755)
                os.rename(tmp, os.path.join(SHARE, token))
            self.reply(200, f"{URL}/{token}/")
        finally:
            shutil.rmtree(tmp, ignore_errors=True)
            slots.release()

    def receive(self, tmp, length):
        """Writes the body's files into `tmp`, hashing it; an error or None."""
        h = hashlib.sha256()
        left = length

        def read(n):
            nonlocal left
            data = self.rfile.read(n)
            if len(data) != n:
                raise EOFError
            left -= n
            h.update(data)
            return data

        try:
            line = self.rfile.readline(min(64 << 10, length))
            left -= len(line)
            h.update(line)
            files = json.loads(line)
            names = [n for n, _ in files]
            sizes = [int(s) for _, s in files]
            if (
                not files
                or len(set(names)) != len(names)
                or not all(isinstance(n, str) and NAME.match(n) for n in names)
                or "index.html" not in names
                or min(sizes) < 0
                or sum(sizes) != left
            ):
                return "bad manifest"
            os.mkdir(tmp, 0o700)
            for name, size in zip(names, sizes):
                with open(os.path.join(tmp, name), "wb") as f:
                    while size:
                        chunk = read(min(size, 1 << 20))
                        f.write(chunk)
                        size -= len(chunk)
                os.chmod(os.path.join(tmp, name), 0o644)
        except (ValueError, TypeError, EOFError, OSError):
            return "bad upload"
        self.digest = h.hexdigest()
        return None

    def log_message(self, fmt, *args):
        sys.stderr.write("%s\n" % (fmt % args))


if __name__ == "__main__":
    os.makedirs(TMP, exist_ok=True)
    ThreadingHTTPServer(("127.0.0.1", 8124), Upload).serve_forever()
