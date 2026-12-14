#!/usr/bin/env python3
"""Add a "Compte Qobuz" link (top-right corner) to AfterTouch's landing page.

The landing page HTML is embedded uncompressed in the aftertouch-service binary.
We overwrite a JS comment of its <script> with a same-length snippet, so no offset
in the binary moves.  Re-run after every AfterTouch update (the patch is lost).

usage: aftertouch-qobuz-link.py IN_BINARY OUT_BINARY [PORT]   (PORT default 8001)
Exit 2 if the page layout changed (nothing written).
"""
import os
import sys

src, dst = sys.argv[1], sys.argv[2]
port = sys.argv[3] if len(sys.argv) > 3 else "8001"
b = open(src, "rb").read()
marker = b"kept to a tiny vanilla fetch"
if b.count(marker) != 1:
    print("landing page comment not found (already patched or new AfterTouch layout)", file=sys.stderr)
    sys.exit(2)
i = b.find(marker)
s = b.rfind(b"<script>", 0, i) + len(b"<script>")
e = b.find(b"(async function", i)
old = b[s:e]
js = (
    "\nq=document.createElement('a');q.href=`http://${location.hostname}:" + port + "/`;"
    "q.textContent='Compte Qobuz';q.style='border:1px solid;border-radius:8px;padding:0 8px';"
    "document.body.children[0].append(q);"
).encode()
if s < len(b"<script>") or e < 0 or len(js) > len(old) - 2 or b"*/" in old:
    print("unexpected layout, not patching", file=sys.stderr)
    sys.exit(2)
new = js + b"\n" + b" " * (len(old) - len(js) - 1)
out = b[:s] + new + b[e:]
assert len(out) == len(b)
with open(dst, "wb") as f:
    f.write(out)
os.chmod(dst, 0o755)
print(f"patched {len(old)} bytes at offset {s} -> {dst}")
