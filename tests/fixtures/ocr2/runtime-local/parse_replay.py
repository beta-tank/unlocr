#!/usr/bin/env python3
"""Replay captured REAL SSE through the existing CLI's primary Rust parser.

This is a parser replay, never an additional inference measurement. The captured
model bytes are served unchanged; all CLI requests are separately recorded.
"""

import argparse
import hashlib
import http.server
import json
from pathlib import Path
import subprocess
import threading


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--capture', type=Path, required=True)
    ap.add_argument('--output-dir', type=Path, required=True)
    args = ap.parse_args()
    root = Path(__file__).resolve().parents[4]
    out, capture = args.output_dir.resolve(), args.capture.resolve()
    out.mkdir()
    body = (capture / 'document-stream/response.body').read_bytes()
    requests = []

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            data = (capture / 'models/response.body').read_bytes()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_POST(self):
            request = self.rfile.read(int(self.headers['Content-Length']))
            name = f'cli-request-{len(requests)}.json'
            (out / name).write_bytes(request)
            requests.append(dict(route=self.path, file=name,
                                 sha256=hashlib.sha256(request).hexdigest()))
            assert self.path == '/v1/chat/completions', self.path
            assert json.loads(request)['stream'] is True
            self.send_response(200)
            self.send_header('Content-Type', 'text/event-stream')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    image_list = out / 'input.txt'
    image_list.write_text(''.join(str(capture / f'page_{i:02}.png') + '\n' for i in range(1, 4)))
    command = [str(root / 'target/debug/unlocr'), '--image-document-list', str(image_list),
               '--endpoint', f'http://127.0.0.1:{server.server_port}', '--endpoint-profile', 'pinned-llama',
               '--endpoint-model', 'ocr2-local', '--processing-mode', 'document',
               '--max-tokens', '512', '--max-output-tokens', '2048', '--save-document',
               '--result-format', 'markdown', '--out', str(out)]
    try:
        p = subprocess.run(command, capture_output=True, timeout=45, check=False)
        (out / 'cli.stdout').write_bytes(p.stdout)
        (out / 'cli.stderr').write_bytes(p.stderr)
        result = dict(evidence_kind='primary-parser-replay-of-real-inference-not-new-inference',
                      command=command, exit_code=p.returncode, requests=requests,
                      source_response=str(capture / 'document-stream/response.body'),
                      source_sha256=hashlib.sha256(body).hexdigest(),
                      cli_sha256=hashlib.sha256((root / 'target/debug/unlocr').read_bytes()).hexdigest())
        (out / 'replay.json').write_text(json.dumps(result, indent=2) + '\n')
        print(json.dumps(result))
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)


if __name__ == '__main__':
    main()
