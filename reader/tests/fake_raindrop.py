"""A made-up Raindrop on 127.0.0.1, for tests. `fake_raindrop.py <scenario> [other]`.
It prints its port, records every request (GET /__log), and ends when its input closes."""
import base64, json, os, sys, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

TOKEN = "made-up-token-for-tests"
scenario = sys.argv[1]
other = sys.argv[2] if len(sys.argv) > 2 else ""
log, seen = [], {}
here = ""
PNG = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==")


def picture():
    import struct, zlib
    w, h = 120, 160
    rows = b"".join(b"\x00" + bytes(c for x in range(w) for c in ((200, 120 + y % 100, 60) if (x - 60) ** 2 + (y - 80) ** 2 < 1600 else (40, 90 + x % 80, 120))) for y in range(h))
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")


def item(i):
    kinds = ["article", "link", "video", "image", "document", "audio"]
    return {"_id": i, "title": f"Saved thing {i} caf\u00e9", "link": f"https://example{i % 7}.invalid/p/{i}",
            "excerpt": "about rivers and \u00fcber bridges " * 3, "note": "", "type": kinds[i % 6],
            "domain": f"example{i % 7}.invalid", "cover": "", "tags": ["maps"] if i % 5 == 0 else [],
            "important": i % 11 == 0, "collection": {"$id": [-1, 1, 2, 3][i % 4]},
            "created": "2026-%02d-%02dT10:00:00.000Z" % (12 - (i // 2000) % 12, 28 - (i // 100) % 28),
            "lastUpdate": "2026-12-01T00:00:00.000Z"}


count = 60 if scenario == "grow" else 40 if scenario == "odd" else 0 if scenario == "empty" else int(scenario[5:]) if scenario.startswith("many-") else 1234 if scenario == "shift" else 8
items = [item(i) for i in range(1, count + 1)]
roots = [] if scenario == "empty" else [{"_id": 1, "title": "Reading", "sort": 2, "count": 3}]
nested = [] if scenario == "empty" else [
    {"_id": 2, "title": "Essays", "parent": {"$id": 1}, "sort": 1, "count": 2},
    {"_id": 3, "title": "Old essays", "parent": {"$id": 2}, "sort": 1, "count": 2}]


names = ["A very long folder name that goes on and on past the sidebar", "\U0001F33F Plants \U0001F331", "\u05e7\u05e8\u05d9\u05d0\u05d4 \u05de\u05d0\u05d5\u05d7\u05e8\u05ea", "\u0645\u0642\u0627\u0644\u0627\u062a"]
if scenario == "odd":
    roots = [{"_id": 1, "title": "Reading", "sort": 9, "color": "#4a90d9"}, {"_id": 4, "title": "Black dot", "sort": 3, "color": "#000000"}, {"_id": 8, "title": "Closed one", "sort": 2, "expanded": False}]
    nested = [dict(n) for n in nested] + [{"_id": 9, "title": "Hidden child", "parent": {"$id": 8}}]
    nested[0]["color"] = "#7ac142"
    nested[1]["color"] = "#e0563a"
if scenario == "odd":
    roots += [{"_id": 10 + n, "title": t, "sort": -n, "color": ["#ffd400", "#8e44ad", "", "#16a085"][n]} for n, t in enumerate(names)]
    titles = ["An extraordinarily long title about the slow rivers of the north and everything that ever floated down them in spring",
              "\U0001F30A Waves \U0001F6F6 and boats", "\u05d4\u05e0\u05d4\u05e8 \u05d6\u05d5\u05e8\u05dd \u05dc\u05d0\u05d8", "\u0627\u0644\u0646\u0647\u0631 \u064a\u062c\u0631\u064a \u0628\u0628\u0637\u0621", "Short", "A field guide to mosses", "How bridges stand", "Notes on tea"]
    kinds = ["article", "link", "video", "image", "article", "link", "document", "article"]
    for i, it in enumerate(items):
        it.update(title=titles[i % 8] + ("" if i < 8 else f" {i}"), type=kinds[i % 8], tags=[f"tag{n:03}" for n in range(i * 5, i * 5 + 5)], collection={"$id": [1, 2, 3, -1, 10, 11, 12, 13][i % 8]})


def with_covers(rows, port):
    for r in rows:
        if scenario == "odd" and r["_id"] % 3 == 0:
            r["cover"] = f"http://127.0.0.1:{port}/img/shape{r['_id'] % 3}"
    return rows


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.0"

    def log_message(self, *_):
        pass

    def answer(self, code, body, kind="application/json", extra=()):
        self.send_response(code)
        self.send_header("Content-Type", kind)
        for k, v in extra:
            self.send_header(k, v)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path == "/__log":
            return self.answer(200, json.dumps({"result": True, "items": log}).encode())
        given = self.headers.get("Authorization")
        log.append({"method": self.command, "path": self.path, "auth": None if given is None else given == "Bearer " + TOKEN,
                    "cookie": "Cookie" in self.headers, "referer": "Referer" in self.headers})
        path, _, query = self.path.partition("?")
        seen[path] = seen.get(path, 0) + 1
        try:
            if scenario == "pace":
                time.sleep(0.15)
            if path == "/page/article":
                words = "The river runs past the old mill and under the bridge, slowly in summer. " * 6
                page = "<!doctype html><title>A made-up article</title><article><h1>A made-up article</h1>" + f"<p>{words}</p>" * 6 + "</article>"
                return self.answer(200, page.encode(), "text/html; charset=utf-8")
            if path == "/page/empty":
                return self.answer(200, b"<!doctype html><title>Nothing</title><p>Hi.</p>", "text/html")
            if path == "/page/file.pdf":
                return self.answer(200, b"%PDF-1.4", "application/pdf")
            if path.startswith("/img/shape"):
                return self.answer(200, picture(), "image/png")
            if path.startswith("/img/"):
                if path == "/img/flaky" and seen[path] == 1:
                    return self.answer(503, b"busy", "text/plain")
                if path == "/img/huge":
                    return self.answer(200, PNG + bytes(6 << 20), "image/png")
                if path == "/img/text":
                    return self.answer(200, b"not a picture", "text/plain")
                if path == "/img/away":
                    return self.answer(302, b"", extra=[("Location", "http://169.254.1.1/x.png")])
                return self.answer(200, PNG, "image/png")
            if scenario == "401" or given != "Bearer " + TOKEN:
                return self.answer(401, b'{"result":false}')
            if scenario == "429" and seen[path] == 1 and path == "/raindrops/0":
                return self.answer(429, b"{}", extra=[("X-RateLimit-Reset", str(int(time.time()) + 1))])
            if scenario == "500twice" and seen[path] <= 2 and path == "/user":
                return self.answer(500, b"oops")
            if scenario == "cut" and path == "/raindrops/0":
                self.send_response(200)
                self.send_header("Content-Length", "100000")
                self.end_headers()
                return self.wfile.write(b'{"result":true,"items":[{"_id":')
            if scenario == "huge" and path == "/raindrops/0":
                self.send_response(200)
                self.end_headers()
                for _ in range(100):
                    self.wfile.write(b" " * (1 << 20))
                return
            if scenario == "html":
                return self.answer(200, b"<!doctype html><p>Sign in to the wifi", "text/html")
            if scenario == "redirect":
                return self.answer(302, b"", extra=[("Location", other + self.path)])
            if scenario == "slow":
                time.sleep(20)
            if scenario == "types":
                bad = {"_id": "x", "title": 5, "link": [], "tags": "no", "collection": 4}
                odd = {"_id": 9, "title": {}, "link": 3, "excerpt": [1], "note": None, "type": 7, "domain": False, "cover": 1,
                       "tags": [1, None, "ok", "x" * 5000], "important": "yes", "collection": {"$id": "z"}, "created": 4}
                if path == "/user":
                    return self.answer(200, b'{"result":true,"user":{"_id":"a","fullName":[1]}}')
                return self.answer(200, json.dumps({"result": True, "items": [bad, odd, 3, None, "s", {"_id": 1, "count": "many", "parent": 5, "title": 2}]}).encode())
            if path == "/user":
                body = {"user": {"_id": 1, "fullName": "Test Person"}}
            elif path == "/user/stats":
                if scenario == "grow" and seen[path] > 1:
                    items[:0] = [dict(item(1000 + 10 * seen[path] + n), title=f"Just saved {n}", created="2027-02-01T00:00:00.000Z") for n in range(7)]
                    nested[:] = [n for n in nested if n["_id"] == 2]
                body = {"items": [{"_id": 0, "count": len(items)}, {"_id": -1, "count": 1}, {"_id": -99, "count": 0}]}
            elif path == "/collections":
                body = {"items": roots}
            elif path == "/collections/childrens":
                body = {"items": nested}
            elif path == "/raindrops/0":
                q = dict(p.split("=", 1) for p in query.split("&"))
                page, per = int(q["page"]), min(int(q["perpage"]), 50)
                start = page * per
                # Something is added while the pages are being turned: everything moves down one.
                if scenario == "shift" and page > 0:
                    start -= 1
                if scenario == "local":
                    here = f"http://127.0.0.1:{self.server.server_address[1]}/page/"
                    for n, name in enumerate(["article", "empty", "file.pdf"]):
                        items[n].update(link=here + name, type="link", title=name, created=f"2027-01-0{9 - n}T00:00:00.000Z")
                body = {"items": with_covers(items[start:start + per], self.server.server_address[1]), "count": len(items)}
                if page == 0 and body["items"] and scenario == "tree":
                    body["items"].append(dict(item(999), collection={"$id": -99}))
            else:
                return self.answer(404, b"{}")
            body["result"] = True
            self.answer(200, json.dumps(body).encode())
        except (BrokenPipeError, ConnectionResetError):
            pass

    def do_POST(self):
        log.append({"method": self.command, "path": self.path})
        self.answer(405, b"{}")

    do_PUT = do_DELETE = do_PATCH = do_HEAD = do_OPTIONS = do_POST


server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
server.daemon_threads = True
print(server.server_address[1], flush=True)
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
server.serve_forever()
