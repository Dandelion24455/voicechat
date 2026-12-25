"""Run the unmodified backend and SFU in a disposable local environment on macOS."""
import os
from pathlib import Path
import secrets
import socket
import subprocess as sp
import sys
import time
from contextlib import ExitStack
import tempfile

ROOT = Path(__file__).resolve().parents[1]
LAB = ROOT / ".lab"
PG = LAB/"node_modules/@embedded-postgres/darwin-arm64/native/bin"


def start(stack, command, port, **env):
    log = stack.enter_context(tempfile.TemporaryFile())
    p = sp.Popen(command, cwd=LAB, stdout=log, stderr=log, env={**os.environ, **env})

    def stop():
        if p.poll() is None:
            p.terminate()
            try:
                p.wait(timeout=5)
            except sp.TimeoutExpired:
                p.kill()
                p.wait()
        if port in [18480,18481]:
            log.seek(0)
            for line in log.read().decode(errors="replace").splitlines():
                if "ms-proxy" in line or "error" in line or "mediasoup/" in line:
                    print(line.split("?")[0][:180])
    stack.callback(stop)
    for _ in range(100):
        if p.poll() is not None:
            log.seek(0)
            raise RuntimeError(log.read()[-1000:])
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.1):
                return
        except OSError:
            time.sleep(.1)
    raise RuntimeError(f"timeout waiting for {port}")


with ExitStack() as stack:
    for port in [18480, 18481, 18482, 18483, 18484]:
        with socket.socket() as check:
            check.bind(("127.0.0.1", port))
    data = Path(stack.enter_context(tempfile.TemporaryDirectory(dir=LAB)))
    sp.run([PG/"initdb","-A","trust","--locale=C","-D",data,"-U","postgres"],
           stdout=sp.DEVNULL, check=True)
    start(stack, [PG/"postgres","-D",data,"-h","127.0.0.1","-p","18482","-k","/tmp"],18482)
    start(stack, [LAB/"redis-7.4.7/src/redis-server","--bind","127.0.0.1","--port","18483",
                  "--save","","--appendonly","no","--dir",data],18483)
    key = secrets.token_urlsafe(32)
    start(stack, ["node",LAB/"sfu/src/server.js"],18481,JWT_SECRET=key,PORT="18481",
          MAX_WORKERS="1",ANNOUNCED_IP="127.0.0.1",RTC_MIN_PORT="48500",RTC_MAX_PORT="48599")
    start(stack, [sys.executable, "-m", "http.server", "18484", "--bind", "127.0.0.1", "--directory", LAB/"webapp/dist"],18484)
    start(stack, [LAB/"api"],18480,JWT_SECRET=key,DOMAIN="",PORT="18480",DB_NAME="postgres",
          DB_HOST="127.0.0.1",DB_PORT="18482",DB_USER="postgres",DB_PASS="local",
          REDIS_ADDR="127.0.0.1:18483",ALLOWED_ORIGINS="http://127.0.0.1:18480,http://127.0.0.1:18484,http://127.0.0.1:18485",
          MEDIASOUP_WS_HOST="127.0.0.1",MEDIASOUP_WS_PORT="18481",METRICS_PORT="")
    sys.exit(sp.call([sys.executable,ROOT/"tests/interop.py",*sys.argv[1:]]))
