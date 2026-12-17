"""Local mock of the Steam pages the Upload Tool touches, for end-to-end tests
of the uploader without a Steam account. Listens on 127.0.0.1:8765 only.

    python desktop/tools/mock_steam.py <out folder>
    WKART_STEAM_BASE=http://127.0.0.1:8765 target/debug/WorkshopArt.exe

(`WKART_STEAM_BASE` is read by debug builds only.) In the Upload Tool,
"Iniciar sesion en Steam" then logs in at once, and every upload lands in
<out folder>/records.jsonl: the form fields as the uploader left them and, for
each file, its name, type, length, SHA-256 and last byte (the size trick).

/my/                          -> 302 /id/tester/ + a fake steamLoginSecure cookie
/sharedfiles/edititem/767/3/  -> the upload form, with SubmitItem()
POST /sharedfiles/upload      -> recorded, then 302 to filedetails/?id=N
"""
import email.parser
import email.policy
import hashlib
import json
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

OUT = Path(sys.argv[1])
OUT.mkdir(parents=True, exist_ok=True)
RECORDS = OUT / "records.jsonl"
COUNTER = [1234567]

FORM = """<!DOCTYPE html><html><head><title>Steam Community :: Upload</title></head><body>
<form id="SubmitItemForm" method="post" action="/sharedfiles/upload" enctype="multipart/form-data">
<input type="hidden" name="consumer_app_id" value="767">
<input type="hidden" name="file_type" value="3">
<input type="hidden" name="visibility" value="2">
<input type="hidden" name="image_width" value=""><input type="hidden" name="image_height" value="">
<input type="hidden" name="edit_id" value="{edit}">
<input type="file" id="file" name="file" style="display:none">
<input type="file" id="preview_file" name="preview_file" style="display:none">
<input id="title" name="title" value="">
<input type="checkbox" id="agree_terms" name="agree_terms" value="on">
<a class="btn_green_steamui" onclick="SubmitItem(false)">Save and Continue</a>
</form>
<script>function SubmitItem(b) { document.getElementById('SubmitItemForm').submit(); }</script>
</body></html>"""


class Handler(BaseHTTPRequestHandler):
    def log_message(self, fmt, *args):
        with (OUT / "access.log").open("a", encoding="utf-8") as f:
            f.write("%s %s\n" % (self.command, self.path))

    def send_html(self, html, code=200, headers=()):
        body = html.encode("utf-8")
        self.send_response(code)
        for name, value in headers:
            self.send_header(name, value)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def redirect(self, location, headers=()):
        self.send_response(302)
        for name, value in headers:
            self.send_header(name, value)
        self.send_header("Location", location)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def do_GET(self):
        path = self.path
        if path.startswith("/my"):
            self.redirect("/id/tester/", [("Set-Cookie", "steamLoginSecure=mock; Path=/")])
        elif path.startswith("/id/tester"):
            self.send_html("<!DOCTYPE html><title>Steam Community :: tester</title><p>tester</p>")
        elif path.startswith("/sharedfiles/edititem/767/3/"):
            edit = path.rstrip("/").split("/")[-1]
            self.send_html(FORM.replace("{edit}", edit if edit.isdigit() and len(edit) > 3 else ""))
        elif path.startswith("/sharedfiles/filedetails/"):
            self.send_html("<!DOCTYPE html><title>Steam Workshop :: item</title><p>ok</p>")
        else:
            self.send_html("<title>404</title>", 404)

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(length)
        head = ("Content-Type: %s\r\nMIME-Version: 1.0\r\n\r\n" % self.headers["Content-Type"]).encode()
        msg = email.parser.BytesParser(policy=email.policy.default).parsebytes(head + body)
        record = {"path": self.path}
        for part in msg.iter_parts():
            name = part.get_param("name", header="content-disposition")
            filename = part.get_filename()
            data = part.get_payload(decode=True) or b""
            if filename is not None:
                record[name] = {"filename": filename, "type": part.get_content_type(), "len": len(data),
                                "sha256": hashlib.sha256(data).hexdigest(),
                                "last": data[-1] if data else None}
            else:
                record[name] = data.decode("utf-8", "replace")
        COUNTER[0] += 1
        record["id"] = COUNTER[0]
        with RECORDS.open("a", encoding="utf-8") as f:
            f.write(json.dumps(record, ensure_ascii=False) + "\n")
        self.redirect("/sharedfiles/filedetails/?id=%d" % COUNTER[0])


ThreadingHTTPServer(("127.0.0.1", 8765), Handler).serve_forever()
