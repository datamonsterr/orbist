"""Authenticated opaque workspace storage for one Orbist Docker instance."""
import hmac
import os
import re
import sqlite3
from http.server import BaseHTTPRequestHandler, HTTPServer


class Store(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, code, body=b""):
        self.send_response(code)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def handle_store(self):
        if not hmac.compare_digest(self.headers.get("Authorization", "").encode(), bearer):
            return self.reply(401)
        match = re.fullmatch(r"/v1/workspaces/([1-9][0-9]{0,18})/store", self.path)
        if not match:
            return self.reply(404)
        workspace = match[1]
        if self.command == "GET":
            row = db.execute("SELECT version, body FROM stores WHERE workspace=?", (workspace,)).fetchone()
            return self.reply(200, row[0].to_bytes(8, "big") + row[1]) if row else self.reply(204)
        try:
            version = int(self.headers["x-orbist-version"])
            length = int(self.headers["Content-Length"])
        except (TypeError, ValueError):
            return self.reply(400)
        if not (0 <= version < 2**53 and 40 <= length <= 20_000_000):
            return self.reply(400)
        body = self.rfile.read(length)
        if len(body) != length:
            return self.reply(400)
        with db:
            if version == 0:
                result = db.execute("INSERT OR IGNORE INTO stores VALUES (?,1,?)", (workspace, body))
            else:
                result = db.execute("UPDATE stores SET version=version+1, body=? WHERE workspace=? AND version=?",
                                    (body, workspace, version))
        self.reply(204 if result.rowcount else 409)

    do_GET = do_PUT = handle_store


bearer = ("Bearer " + os.environ["ORBIST_TOKEN"]).encode()
db = sqlite3.connect(os.environ["ORBIST_DB"])
db.execute("CREATE TABLE IF NOT EXISTS stores(workspace TEXT PRIMARY KEY, version INTEGER, body BLOB)")
HTTPServer(("0.0.0.0", 8787), Store).serve_forever()
