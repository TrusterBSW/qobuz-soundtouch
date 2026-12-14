#!/usr/bin/env python3
"""Qobuz account helper for qobuz-soundtouch (Python 3, standard library only).

  qobuz_auth.py login              log in through the Qobuz web sign-in page (browser on THIS
                                   machine), save the session to ~/.config/qobuz-soundtouch/session.json
  qobuz_auth.py login --paste      same, for someone signing in on ANOTHER machine: send them the
                                   URL, they send back the address their browser ended on
  qobuz_auth.py whoami             show the account / offer behind the saved session
  qobuz_auth.py env [OPTIONS]      print a ready-to-use .env file for the daemon (contains the token!)
  qobuz_auth.py search QUERY       list tracks (id, title, artist, max quality)
  qobuz_auth.py url TRACK_ID [FMT] print a signed stream URL (5 = MP3 320, 6 = FLAC 16/44.1)

How login works: Qobuz no longer accepts password logins from third-party clients
(`user/login` answers 401). This tool does what the official web player does: it opens
`https://www.qobuz.com/signin/oauth?ext_app_id=<web app id>&redirect_url=http://127.0.0.1:53682/callback`,
you sign in on qobuz.com, Qobuz redirects your browser to the small local server started by
this tool with a one-time code, and the code is exchanged for a user token
(`oauth/callback`). Your password never goes through this tool.

With --paste no local server is started: the person signs in wherever they are, their browser
then fails to load http://127.0.0.1:53682/callback?code_autorisation=... (expected), and that
address (or just the code) is pasted here. The code is single-use but yields a token for their
account: only exchange it between people who trust each other.

Several accounts on one machine: give each its own session directory with --conf DIR (or the
QOBUZ_SOUNDTOUCH_CONF environment variable), otherwise a new login replaces the saved session.

The web player's app id and signing secrets are read from play.qobuz.com at run time;
nothing secret is stored in this repository. The token is never printed except by `env`.
"""
import argparse
import base64
import hashlib
import http.server
import json
import os
import re
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
import webbrowser

CONF = os.path.expanduser(os.environ.get("QOBUZ_SOUNDTOUCH_CONF", "~/.config/qobuz-soundtouch"))
SESSION = os.path.join(CONF, "session.json")
API = "https://www.qobuz.com/api.json/0.2/"
UA = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130 Safari/537.36"
PORT = 53682


def http(url, headers=None):
    req = urllib.request.Request(url, headers={"User-Agent": UA, **(headers or {})})
    try:
        with urllib.request.urlopen(req, timeout=20) as r:
            return r.status, r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.read()


def web_player():
    """Return (bundle_js, app_id, signing secret candidates) from play.qobuz.com."""
    _, page = http("https://play.qobuz.com/login")
    bundle = re.search(rb'<script src="(/resources/[\d.]+-[a-z]\d{3}/bundle\.js)"', page).group(1).decode()
    _, js = http("https://play.qobuz.com" + bundle)
    js = js.decode("utf-8", "replace")
    app_id = re.search(r'production:\{api:\{appId:"(\d+)"', js).group(1)
    secrets = []
    for seed, tz in re.findall(r'[a-z]\.initialSeed\("([\w=]+)",window\.utimezone\.([a-z]+)\)', js):
        m = re.search(r'name:"\w+/%s",info:"([\w=]+)",extras:"([\w=]+)"' % tz.capitalize(), js)
        if m:
            try:
                secrets.append(base64.b64decode((seed + m.group(1) + m.group(2))[:-44]).decode())
            except Exception:
                pass
    return js, app_id, secrets


def call(sess, method, params, secret=None, auth=True):
    p = dict(params)
    if secret is not None:
        ts = str(int(time.time()))
        base = method.replace("/", "") + "".join(f"{k}{p[k]}" for k in sorted(p)) + ts + secret
        p["request_ts"] = ts
        p["request_sig"] = hashlib.md5(base.encode()).hexdigest()
    p["app_id"] = sess["app_id"]
    headers = {"X-App-Id": sess["app_id"]}
    if auth and sess.get("token"):
        headers["X-User-Auth-Token"] = sess["token"]
    code, body = http(API + method + "?" + urllib.parse.urlencode(p), headers)
    try:
        return code, json.loads(body)
    except Exception:
        return code, {"raw": body[:200].decode("utf-8", "replace")}


def save(sess):
    os.makedirs(CONF, mode=0o700, exist_ok=True)
    old = os.umask(0o077)
    try:
        with open(SESSION, "w") as f:
            json.dump(sess, f)
    finally:
        os.umask(old)
    os.chmod(SESSION, 0o600)


def load():
    try:
        return json.load(open(SESSION))
    except FileNotFoundError:
        sys.exit(f"no session in {SESSION}: run `{sys.argv[0]} login` first")


def code_from(text):
    """Authorization code from a pasted callback address, or the bare code itself."""
    text = text.strip().strip("'\"<>")
    if "?" in text or "=" in text:
        q = urllib.parse.parse_qs(urllib.parse.urlparse(text).query or text.split("?", 1)[-1])
        return (q.get("code_autorisation") or q.get("code") or [None])[0]
    return text or None


def wait_for_paste():
    print("After signing in, the browser tries to open http://127.0.0.1:53682/callback?code_autorisation=...\n"
          "and shows a connection error: that is expected. Paste that whole address (or just the code).",
          flush=True)
    while True:
        try:
            line = input("address or code> ")
        except EOFError:
            sys.exit("no authorization code given")
        code = code_from(line)
        if code:
            return code
        print("no code_autorisation found in that, try again")


def wait_for_callback():
    got = {}

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            q = urllib.parse.parse_qs(urllib.parse.urlparse(self.path).query)
            code = (q.get("code_autorisation") or q.get("code") or [None])[0]
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.end_headers()
            self.wfile.write(b"<p>Done, you can close this tab.</p>" if code else b"<p>No code in the URL.</p>")
            if code:
                got["code"] = code

        def log_message(self, *a):
            pass

    srv = http.server.HTTPServer(("127.0.0.1", PORT), Handler)
    srv.timeout = 5
    end = time.time() + 900
    while "code" not in got and time.time() < end:
        srv.handle_request()
    if "code" not in got:
        sys.exit("timeout: no authorization code received")
    return got["code"]


def cmd_login(args):
    js, app_id, secrets = web_player()
    private_key = re.search(r'authenticate\(\{privateKey:"(\w+)"', js).group(1)
    redirect = f"http://127.0.0.1:{PORT}/callback"
    url = "https://www.qobuz.com/signin/oauth?" + urllib.parse.urlencode(
        {"ext_app_id": app_id, "redirect_url": redirect})
    if args.paste:
        print(f"Send this URL to the person; they open it and sign in to Qobuz with THEIR account:\n\n  {url}\n",
              flush=True)
        auth_code = wait_for_paste()
    else:
        print(f"Open this URL in a browser on this machine and sign in to Qobuz:\n\n  {url}\n", flush=True)
        if not args.no_browser:
            webbrowser.open(url)
        auth_code = wait_for_callback()
    sess = {"app_id": app_id}
    code, r = call(sess, "oauth/callback", {"code": auth_code, "private_key": private_key}, auth=False)
    if code != 200 or not (r.get("token") or r.get("user_auth_token")):
        sys.exit(f"oauth/callback failed: HTTP {code} {str(r)[:200]}")
    sess["token"] = r.get("token") or r.get("user_auth_token")
    # find the signing secret that works (needed only by the `url` command)
    _, s = call(sess, "track/search", {"query": "Erik Satie Gymnopedie", "limit": 1})
    tid = s["tracks"]["items"][0]["id"]
    for sec in secrets:
        code, r = call(sess, "track/getFileUrl", {"track_id": tid, "format_id": 6, "intent": "stream"}, sec)
        if code == 200 and "url" in r:
            sess["secret"] = sec
            break
    save(sess)
    print(f"session saved to {SESSION}")
    cmd_whoami(args)


def cmd_whoami(_args):
    sess = load()
    code, u = call(sess, "user/get", {})
    if code != 200:
        sys.exit(f"user/get failed (HTTP {code}): the token may have expired, run `login` again")
    cred = u.get("credential") or {}
    params = cred.get("parameters") or {}
    print(f"user id {u.get('id')}, country {u.get('country_code')}, "
          f"offer {cred.get('label') or cred.get('description') or 'none'}, "
          f"lossless streaming: {params.get('lossless_streaming')}")


def cmd_env(args):
    sess = load()
    print(f"""# qobuz-soundtouch settings. CONTAINS A SECRET (Qobuz user token): keep it mode 600.
QOBUZ_APP_ID={sess['app_id']}
QOBUZ_USER_AUTH_TOKEN={sess['token']}
SOUNDTOUCH_HOST={args.host}
QCONNECT_DEVICE_NAME="{args.name}"
QCONNECT_DEVICE_MODEL="{args.model}"
QCONNECT_DEVICE_UUID={args.uuid or uuid.uuid4()}
SOUNDTOUCH_SOURCE_NAME={args.source}
SOUNDTOUCH_ACCOUNT_NAME={args.account}
SOUNDTOUCH_MAX_VOLUME={args.max_volume}
{f"QOBUZ_LOGIN_PORT={args.login_port}" if args.login_port else "#QOBUZ_LOGIN_PORT=8001"}
RUST_LOG=warn,qobuz_soundtouch::sts=info,qobuz_soundtouch::sts_playback=info""")


def cmd_search(args):
    sess = load()
    _, r = call(sess, "track/search", {"query": " ".join(args.query), "limit": 10})
    for t in r["tracks"]["items"]:
        print(t["id"], "|", t["title"], "|", t["performer"]["name"], "|", t["album"]["title"],
              f"| {t.get('duration')} s | max {t.get('maximum_bit_depth')}/{t.get('maximum_sampling_rate')}")


def cmd_url(args):
    sess = load()
    if "secret" not in sess:
        sys.exit("no signing secret in the session")
    code, r = call(sess, "track/getFileUrl",
                   {"track_id": args.track_id, "format_id": args.format_id, "intent": "stream"}, sess["secret"])
    if code != 200:
        sys.exit(f"HTTP {code} {r}")
    print(json.dumps({k: r.get(k) for k in ("format_id", "mime_type", "bit_depth", "sampling_rate")}),
          file=sys.stderr)
    print(r["url"])


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--conf", metavar="DIR",
                    help="session directory (default: $QOBUZ_SOUNDTOUCH_CONF or ~/.config/qobuz-soundtouch); "
                         "use one per Qobuz account")
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("login")
    p.add_argument("--no-browser", action="store_true", help="only print the URL")
    p.add_argument("--paste", action="store_true",
                   help="no local server: paste the callback address (sign-in on another machine)")
    p.set_defaults(func=cmd_login)
    sub.add_parser("whoami").set_defaults(func=cmd_whoami)
    p = sub.add_parser("env")
    p.add_argument("--host", default="127.0.0.1",
                   help="speaker IP (127.0.0.1 when the daemon runs on the speaker itself)")
    p.add_argument("--name", default="SoundTouch", help="name shown in the Qobuz app")
    p.add_argument("--model", default="SoundTouch 20")
    p.add_argument("--uuid", help="keep an existing device UUID (default: new one)")
    p.add_argument("--source", default="QOBUZ", help="STS source name (unique per instance)")
    p.add_argument("--account", default="QobuzConnect", help="STS account name (unique per instance)")
    p.add_argument("--max-volume", type=int, default=100)
    p.add_argument("--login-port", type=int,
                   help="enable the web page to (re)connect the account on this port (e.g. 8001)")
    p.set_defaults(func=cmd_env)
    p = sub.add_parser("search")
    p.add_argument("query", nargs="+")
    p.set_defaults(func=cmd_search)
    p = sub.add_parser("url")
    p.add_argument("track_id")
    p.add_argument("format_id", nargs="?", default="6")
    p.set_defaults(func=cmd_url)
    args = ap.parse_args()
    if args.conf:
        global CONF, SESSION
        CONF = os.path.expanduser(args.conf)
        SESSION = os.path.join(CONF, "session.json")
    args.func(args)


if __name__ == "__main__":
    main()
