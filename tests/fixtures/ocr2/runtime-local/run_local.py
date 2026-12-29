#!/usr/bin/env python3
"""Bounded CPU acceptance run using already downloaded, pinned local assets."""

import argparse
import ctypes
import datetime
import hashlib
import json
import os
from pathlib import Path
import platform
import signal
import socket
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request


ROOT = Path(__file__).resolve().parents[4]
ARCHIVE_SHA = '8c8386785f04effdec71bdb9c096104e7253a2204dfb6037681125557c3a93bf'
PATCH = 'cee548f491bcc0c968f2da645cf257ef95a5906c'
RELEASE = 'llama-ocr2-b11913-20261109'


def save(path, value):
    path.write_text(json.dumps(value, indent=2, ensure_ascii=False) + '\n')


def identity(path):
    digest = hashlib.sha256()
    with path.open('rb') as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b''):
            digest.update(chunk)
    return dict(name=path.name, bytes=path.stat().st_size, sha256=digest.hexdigest())


def capture(cmd):
    p = subprocess.run(cmd, capture_output=True, timeout=15, check=False)
    return dict(command=cmd, exit_code=p.returncode, stdout=p.stdout.decode(errors='replace'),
                stderr=p.stderr.decode(errors='replace'))


def stop(p):
    if p is None:
        return
    try:
        os.killpg(p.pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
    try:
        p.wait(timeout=10)
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, signal.SIGKILL)
        p.wait()


def parent_death():
    # Linux server backstop if the supervisor itself is killed by the tool runner.
    parent = os.getppid()
    if ctypes.CDLL(None).prctl(1, signal.SIGKILL, 0, 0, 0) != 0:
        os._exit(125)
    if os.getppid() != parent:
        os._exit(125)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--runtime', type=Path, required=True)
    parser.add_argument('--output-dir', type=Path, required=True)
    parser.add_argument('--isolated-glibc', action='store_true')
    args = parser.parse_args()
    out, runtime = args.output_dir.resolve(), args.runtime.resolve()
    if out.exists():
        raise ValueError('output directory must be new')
    out.mkdir()
    managed = runtime / 'tools/llama-server' / RELEASE / f'{PATCH}-{ARCHIVE_SHA}'
    engine = managed / 'payload/llama-server'
    model = runtime / 'Unlimited-OCR-2-AD-Q4_K.gguf'
    mmproj = runtime / 'mmproj-Unlimited-OCR-2-F16.gguf'
    assets = {name: identity(path) for name, path in
              [('archive', managed / 'download.zip'), ('executable', engine),
               ('model', model), ('mmproj', mmproj)]}
    for key, expected in [('archive', ARCHIVE_SHA),
                          ('executable', 'e11515ad565beba61c185629bad857374b8bf84b93ea5a1d3a46f8dd6e0fda53'),
                          ('model', '38765f1267120535de6f46bf2d0e6c27ebdbfc45fd83996643265f2b7a8f3538'),
                          ('mmproj', '6e00b887bc6171c5f16dba4b96d894e1b8f0fcf3fcaa978d89e30dd5ec3e017b')]:
        assert assets[key]['sha256'] == expected, key
    launch = [str(engine)]
    if args.isolated_glibc:
        lib = runtime / 'glibc/usr/lib/x86_64-linux-gnu'
        launch = [str(lib / 'ld-linux-x86-64.so.2'), '--library-path', str(lib), str(engine)]
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        port = s.getsockname()[1]
    command = launch + ['-m', str(model), '--mmproj', str(mmproj), '-np', '1', '-c', '32768',
                        '--no-context-shift', '--special', '--jinja', '--image-max-tokens', '273',
                        '-t', '8', '-tb', '8', '--host', '127.0.0.1', '--port', str(port),
                        '--alias', 'ocr2-local', '--metrics']
    provenance = dict(started_utc=datetime.datetime.now(datetime.timezone.utc).isoformat(),
                      assets=assets, managed_manifest=json.loads((managed / 'manifest.json').read_text()),
                      host_platform=f'{platform.system()} {platform.machine()} container',
                      host_libc=platform.libc_ver(),
                      environment={'LLAMA_ARG_N_GPU_LAYERS': '0'}, command=command,
                      native_version=capture([str(engine), '--version']),
                      actual_launch_version=capture(launch + ['--version']),
                      supervisor=identity(Path(__file__)))
    if args.isolated_glibc:
        provenance['isolated_loader'] = json.loads((runtime / 'loader.json').read_text())
    save(out / 'provenance.json', provenance)
    server = probe = None
    samples, monitor_errors = [], []
    finished = threading.Event()
    started = time.monotonic()

    def monitor():
        while not finished.wait(.25):
            try:
                status = Path(f'/proc/{server.pid}/status').read_text()
                fields = {line.split(':')[0]: int(line.split()[1]) for line in status.splitlines()
                          if line.startswith(('VmRSS:', 'VmHWM:', 'VmSwap:'))}
                samples.append(dict(seconds=time.monotonic()-started, **fields))
                if fields.get('VmRSS', 0) > 10 * 1024 * 1024:
                    monitor_errors.append('RSS exceeded 10 GiB cap')
                    os.killpg(server.pid, signal.SIGTERM)
                    return
                if time.monotonic()-started > 690:
                    monitor_errors.append('690-second overall server cap')
                    os.killpg(server.pid, signal.SIGTERM)
                    return
            except (FileNotFoundError, ProcessLookupError):
                return

    def cancel(signum, frame):
        raise KeyboardInterrupt()

    signal.signal(signal.SIGTERM, cancel)
    signal.signal(signal.SIGINT, cancel)
    monitor_thread = None
    result = {}
    try:
        with (out / 'server.log').open('wb') as log:
            server = subprocess.Popen(command, stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
                                      env=dict(os.environ, LLAMA_ARG_N_GPU_LAYERS='0'),
                                      start_new_session=True, preexec_fn=parent_death, cwd=runtime)
            monitor_thread = threading.Thread(target=monitor, daemon=True)
            monitor_thread.start()
            opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
            while True:
                if server.poll() is not None:
                    raise RuntimeError(f'server exited before readiness: {server.returncode}')
                if time.monotonic()-started > 90:
                    raise TimeoutError('90-second startup cap')
                try:
                    with opener.open(f'http://127.0.0.1:{port}/health', timeout=2) as response:
                        if response.status == 200:
                            break
                except (OSError, urllib.error.URLError):
                    time.sleep(.5)
            result['ready_seconds'] = time.monotonic()-started
            cmd = [sys.executable, str(ROOT / 'scripts/ocr2_probe.py'), 'run',
                   '--endpoint', f'http://127.0.0.1:{port}', '--model', 'ocr2-local',
                   '--profile', 'pinned-llama', '--output-dir', str(out / 'probe'), '--pages', '3',
                   '--max-tokens', '2048', '--timeout', '230', '--max-response-bytes', '2097152',
                   '--llama-bin', str(engine), '--model-file', str(model), '--mmproj-file', str(mmproj),
                   '--provenance-file', str(out / 'provenance.json'), '--capture-metrics',
                   '--context-overflow', '--overflow-words', '40000', '--overflow-max-tokens', '32']
            result['probe_command'] = cmd
            with (out / 'probe.log').open('wb') as log:
                probe = subprocess.Popen(cmd, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
                try:
                    result['probe_exit_code'] = probe.wait(timeout=580)
                except subprocess.TimeoutExpired:
                    result['probe_error'] = '580-second inference budget exceeded'
    finally:
        # Only per-inference memory counters are retained. Full process status,
        # UID/GID, affinity and memory maps are not needed for acceptance evidence.
        stop(probe)
        stop(server)
        finished.set()
        if monitor_thread:
            monitor_thread.join(timeout=2)
        result.update(elapsed_seconds=time.monotonic()-started,
                      server_exit_code=server.returncode if server else None,
                      server_reaped=server is not None and server.poll() is not None,
                      monitor_errors=monitor_errors,
                      peak_rss_kib=max((s.get('VmRSS', 0) for s in samples), default=None),
                      peak_hwm_kib=max((s.get('VmHWM', 0) for s in samples), default=None),
                      peak_swap_kib=max((s.get('VmSwap', 0) for s in samples), default=None))
        save(out / 'memory-samples.json', samples)
        save(out / 'supervisor.json', result)
        print(json.dumps(result))


if __name__ == '__main__':
    main()
