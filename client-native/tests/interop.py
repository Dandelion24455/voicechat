"""Local-only, end-to-end speech and CPU/RSS probe. See README.md for setup."""
import argparse
import base64
import json
import os
import secrets
import select
import socket
import socketserver
import threading
import subprocess as sp
import tempfile
import time
import urllib.request
from contextlib import ExitStack
from pathlib import Path

import numpy as np
import psutil
from playwright.sync_api import sync_playwright
from scipy.signal import correlate

ROOT = Path(__file__).resolve().parents[1]
LAB = ROOT / ".lab"
HOST = "http://127.0.0.1:18480"
PASSWORD = secrets.token_urlsafe(18)
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def post(path, body, token=None):
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = "Bearer " + token
    request = urllib.request.Request(HOST + "/api/" + path, json.dumps(body).encode(), headers)
    with opener.open(request, timeout=6) as response:
        return json.load(response)


def register():
    name = "test_" + secrets.token_hex(5)
    data = post("register", {"username": name, "password": PASSWORD})
    return name, data["token"]


def wait_api():
    for _ in range(80):
        try:
            with opener.open(HOST + "/api/health", timeout=1) as response:
                assert response.status == 200
                return
        except OSError:
            time.sleep(0.1)
    raise RuntimeError("isolated backend not ready")


def speech_score(samples, reference):
    # Test the changing speech envelope across one whole phrase. A single tone,
    # silent track or the other direction's phrase must not pass.
    def envelope(x):
        n = len(x) // 480
        y = np.sqrt(np.mean(x[:n * 480].reshape(-1, 480) ** 2, axis=1))
        return y - y.mean()
    x, y = envelope(samples), envelope(reference)
    assert len(x) >= 2 * len(y) and y.std() > 0 and x.std() > 0
    energy = np.convolve(x*x, np.ones(len(y)), mode="valid")
    mean = np.convolve(x, np.ones(len(y)), mode="valid") / len(y)
    norm = np.sqrt(np.maximum(energy - len(y)*mean*mean, 1e-12)) * np.linalg.norm(y)
    return round(float(np.max(correlate(x, y, mode="valid") / norm)), 3)


def sample(process, seconds):
    process.cpu_percent()
    rss, cpu = [], []
    for _ in range(2 * seconds):
        time.sleep(0.5)
        cpu.append(process.cpu_percent())
        rss.append(process.memory_info().rss / (1024*1024))
    return dict(seconds=seconds, cpu_one_core_pct=round(float(np.mean(cpu)), 2),
                mean_rss_mib=round(float(np.mean(rss)), 2), max_sampled_rss_mib=round(max(rss), 2))


def fault_proxy(stack):
    """Forward only the first native client's TCP traffic. No payload logging."""
    offline = threading.Event()
    rejected = threading.Event()

    class Relay(socketserver.BaseRequestHandler):
        def handle(self):
            if offline.is_set():
                rejected.set()
                return
            try:
                with socket.create_connection(("127.0.0.1", 18480), timeout=3) as upstream:
                    peers = {self.request: upstream, upstream: self.request}
                    while not offline.is_set():
                        for sock in select.select(list(peers), [], [], 0.1)[0]:
                            data = sock.recv(65536)
                            if not data:
                                return
                            peers[sock].sendall(data)
            except OSError:
                return

    class Proxy(socketserver.ThreadingTCPServer):
        allow_reuse_address = True
        daemon_threads = True

    proxy = stack.enter_context(Proxy(("127.0.0.1", 18485), Relay))
    threading.Thread(target=proxy.serve_forever, daemon=True).start()
    stack.callback(proxy.shutdown)
    return offline, rejected


def run(options):
    wait_api()
    with ExitStack() as stack:
        tmp = Path(stack.enter_context(tempfile.TemporaryDirectory(dir=LAB)))
        web_name, token = register()
        room = post("rooms", {"name": "local interop"}, token)
        pw = stack.enter_context(sync_playwright())
        browser = pw.chromium.launch(channel="msedge", headless=True, args=[
            "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
            "--no-proxy-server", "--use-fake-device-for-media-stream",
            "--autoplay-policy=no-user-gesture-required", "--mute-audio",
        ])
        stack.callback(browser.close)
        page = browser.new_page()
        page.set_default_timeout(18000)
        page.on("console", lambda msg: print(msg.text[:130], flush=True)
                if "token" not in msg.text.lower() and "ws://" not in msg.text else print(msg.text.split("?")[0][:120]))
        page.on("pageerror", lambda e: print(str(e)[:120]))

        # Feed generated speech at the browser capture boundary. No physical mic.
        wav = base64.b64encode((LAB / "web.wav").read_bytes()).decode()
        page.add_init_script("""
            navigator.mediaDevices.getUserMedia = async () => {
                const ctx = new AudioContext({sampleRate:48000});
                const dst = ctx.createMediaStreamDestination();
                const src = ctx.createBufferSource();
                const raw=Uint8Array.from(atob('%s'), c=>c.charCodeAt(0));
                src.buffer=await ctx.decodeAudioData(raw.buffer);
                src.loop=true;
                src.connect(dst);
                window.voiceFixture={ctx,src,dst};
                await ctx.resume();
                src.start();
                return dst.stream;
            }
        """ % wav)
        page.on("response", lambda r: print(r.status, r.url.split("?")[0].split("/")[-1], flush=True))
        page.goto("http://127.0.0.1:18484")
        page.locator('input[placeholder^="Username"]').fill(web_name)
        page.locator('input[type="password"]').fill(PASSWORD)
        page.get_by_role("button", name="Login", exact=True).click()
        page.locator("#room-list button").first.click()
        page.wait_for_selector(".status-dot.connected", state="attached")
        denoise = page.locator(".room-controls button").nth(1).inner_text()
        print("web connected",denoise, flush=True)
        if options.web_only:
            page.get_by_role("button", name="Leave Room").click()
            return

        if options.reconnect:
            offline, rejected = fault_proxy(stack)

        def launch(index):
            name, _ = register()
            dest = tmp / f"received{index}.pcm"
            host = "http://127.0.0.1:18485" if options.reconnect and index == 0 else HOST
            child = sp.Popen([str(options.binary.resolve()), name, room["invite_code"],
                              "--probe", str(LAB/"native.pcm"), str(dest)],
                             env={**os.environ, "PUFF_URL": host, "PUFF_PASSWORD": PASSWORD},
                             stdin=sp.PIPE)
            def stop():
                if child.poll() is None:
                    child.stdin.write(b"q\n")
                    child.stdin.flush()
                    try:
                        child.wait(5)
                    except sp.TimeoutExpired:
                        child.kill()
                        child.wait()
            stack.callback(stop)
            return child, dest

        client, received = launch(0)
        def monitor():
            page.wait_for_selector("audio", state="attached")
            page.evaluate("""async () => {
                if (window.monitor) await window.monitor.ctx.close();
                const track = document.querySelector("audio").srcObject;
                const ctx = new AudioContext({sampleRate:48000});
                await ctx.resume();
                const node = ctx.createScriptProcessor(2048,1,1);
                const source = ctx.createMediaStreamSource(track);
                window.monitor={ctx,source,node,env:[],sum:0,n:0};
                node.onaudioprocess = e=>{
                    const m=window.monitor;
                    for (const x of e.inputBuffer.getChannelData(0)){
                        m.sum+=x*x;
                        if (++m.n===480){m.env.push(Math.sqrt(m.sum/480)); m.sum=m.n=0;}
                    }
                };
                source.connect(node).connect(ctx.destination);
            }""")

        monitor()
        page.wait_for_timeout(2500)
        assert client.poll() is None
        proc = psutil.Process(client.pid)
        stats = {"web_filter":denoise, "two": sample(proc, options.seconds)}
        web_rx = np.repeat(np.array(page.evaluate("window.monitor.env")), 480)
        def read(path):
            return np.fromfile(path, dtype="<i2").astype(float)/32768
        native_rx = read(received)
        native, web = read(LAB/"native.pcm"), read(LAB/"web.pcm")
        for key, signal, expected, other in [("web_to_native",native_rx,web,native),
                                             ("native_to_web",web_rx,native,web)]:
            stats[key] = dict(match=speech_score(signal, expected), control=speech_score(signal,other))
        print(json.dumps(stats),flush=True)
        for key in ["web_to_native","native_to_web"]:
            assert stats[key]["match"] > 0.65 and stats[key]["match"] > stats[key]["control"]+0.15, key
        def toggle():
            client.stdin.write(b"m\n")
            client.stdin.flush()
            page.wait_for_timeout(1500)

        toggle()
        quiet = page.evaluate("Math.max(...monitor.env.slice(-50))")
        assert quiet < 0.001, quiet
        toggle()
        resumed = page.evaluate("Math.max(...monitor.env.slice(-100))")
        assert resumed > 0.01, resumed
        stats["mute_resume"] = [round(quiet,5),round(resumed,5)]
        if options.reconnect:
            toggle()
            assert page.evaluate("Math.max(...monitor.env.slice(-50))") < 0.001
            start = time.monotonic()
            offline.set()
            page.wait_for_selector("audio", state="detached")
            assert rejected.wait(6), "expected at least one failed reconnect attempt"
            offline.clear()
            monitor()
            elapsed = time.monotonic() - start
            page.wait_for_function("monitor.env.length > 100")
            quiet = page.evaluate("Math.max(...monitor.env.slice(-50))")
            assert quiet < 0.001, "mute lost on reconnect"
            offset = received.stat().st_size // 2
            page.evaluate("monitor.env = []")
            toggle()
            page.wait_for_timeout(9500)
            after = np.repeat(np.array(page.evaluate("monitor.env")), 480)
            scores = [speech_score(read(received)[offset:], web), speech_score(after, native)]
            assert min(scores) > 0.65, scores
            assert page.locator("audio").count() == 1
            stats["reconnect"] = dict(track_seconds=round(elapsed, 2),
                muted_peak=round(quiet, 5), web_to_native=scores[0], native_to_web=scores[1])
        if options.five:
            others = [launch(i)[0] for i in range(1,4)]
            page.wait_for_function('document.querySelectorAll("audio").length === 4')
            page.wait_for_timeout(3000)
            stats["five"] = sample(proc, options.seconds)
            assert all(c.poll() is None for c in others)
        assert client.poll() is None
        print("PASS", json.dumps(stats), flush=True)
        page.get_by_role("button", name="Leave Room").click()


if __name__ == "__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, default=ROOT/"target/release/puff-native")
    parser.add_argument("--seconds",type=int,default=20)
    parser.add_argument("--reconnect",action="store_true")
    parser.add_argument("--five",action="store_true")
    parser.add_argument("--web-only",action="store_true")
    options = parser.parse_args()
    if options.seconds < 10:
        parser.error("at least 10 seconds for two complete test phrases")
    run(options)
