import http.server, socketserver, time, sys, os
SIZE=int(os.environ.get("SIZE", 8*1024*1024))
class H(http.server.BaseHTTPRequestHandler):
    protocol_version="HTTP/1.1"
    def log_message(self,*a): pass
    def do_GET(self):
        r=self.headers.get("Range"); a,z=0,SIZE-1; code=200
        if r:
            x,y=r.split("=")[1].split("-"); a=int(x); z=int(y) if y else SIZE-1; code=206
        self.send_response(code)
        self.send_header("Content-Length",str(z-a+1)); self.send_header("Accept-Ranges","bytes")
        self.send_header("Content-Disposition",'attachment; filename="ubuntu-demo.iso"')
        if code==206: self.send_header("Content-Range",f"bytes {a}-{z}/{SIZE}")
        self.end_headers()
        chunk=b"x"*65536; sent=0; n=z-a+1
        try:
            while sent<n:
                m=min(65536,n-sent); self.wfile.write(chunk[:m]); sent+=m; time.sleep(0.04)
        except Exception: pass
class S(socketserver.ThreadingMixIn,http.server.HTTPServer): daemon_threads=True
S(("127.0.0.1",int(os.environ.get("PORT","8765"))),H).serve_forever()
