# The app's own server for `App.test.tsx`: answers every request with the
# `Cookie` header it carried ("none" without one). The test's dev server
# forwards the page's `/api` requests here (`nsh.json` `web.proxy`).
from http.server import BaseHTTPRequestHandler, HTTPServer


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        body = (self.headers.get("Cookie") or "none").encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/plain")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


HTTPServer(("127.0.0.1", 47790), Handler).serve_forever()
