#!/usr/bin/env python3
"""Capture the immutable V41 Control Center over an exact native PNG backdrop."""

import argparse
import base64
import json
import os
from pathlib import Path
import selectors
import shutil
import struct
import subprocess
import tempfile
import time


SOURCE = Path(__file__).resolve().parent.parent / "design/reference/AstraOS_Desktop_Concept_v41.html"


def png_size(raw):
    if len(raw) < 24 or raw[:8] != b"\x89PNG\r\n\x1a\n" or raw[12:16] != b"IHDR":
        raise ValueError("Expected a PNG with an IHDR header")
    return struct.unpack(">II", raw[16:24])


def chromium():
    override = os.environ.get("VEYRA_CHROMIUM")
    candidates = [override] if override else [
        "chromium", "chromium-browser", "google-chrome", "google-chrome-stable",
        "/opt/google/chrome/chrome",
    ]
    for name in candidates:
        if path := shutil.which(name):
            return path
    raise RuntimeError("Chromium not found; set VEYRA_CHROMIUM to its executable")


class DevTools:
    def __init__(self, profile, log):
        browser_read, self.write = os.pipe()
        self.read, browser_write = os.pipe()
        try:
            self.process = subprocess.Popen(
                [
                    "bash", "-c", 'exec 3<&"$1" 4>&"$2"; shift 2; exec "$@"',
                    "v41-cdp", str(browser_read), str(browser_write), chromium(),
                    "--headless=new", "--no-sandbox", "--disable-dev-shm-usage",
                    "--disable-background-networking", "--disable-sync", "--no-first-run",
                    "--remote-debugging-pipe", f"--user-data-dir={profile}", "about:blank",
                ],
                pass_fds=(browser_read, browser_write), stderr=log, stdout=subprocess.DEVNULL,
            )
        except BaseException:
            os.close(self.read)
            os.close(self.write)
            raise
        finally:
            os.close(browser_read)
            os.close(browser_write)
        self.selector = selectors.DefaultSelector()
        self.selector.register(self.read, selectors.EVENT_READ)
        self.buffer = bytearray()
        self.sequence = 0
        self.session = None

    def close(self):
        os.close(self.write)
        if self.process.poll() is None:
            self.process.terminate()
        try:
            self.process.wait(timeout=4)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()
        finally:
            self.selector.close()
            os.close(self.read)

    def request(self, method, **params):
        self.sequence += 1
        request = {"id": self.sequence, "method": method, "params": params}
        if self.session is not None:
            request["sessionId"] = self.session
        with os.fdopen(os.dup(self.write), "wb") as stream:
            stream.write(json.dumps(request).encode() + b"\0")
        deadline = time.monotonic() + 20
        while True:
            if b"\0" not in self.buffer:
                remaining = deadline - time.monotonic()
                if remaining <= 0 or not self.selector.select(remaining):
                    raise TimeoutError(f"Chromium did not answer {method}")
                chunk = os.read(self.read, 131072)
                if not chunk:
                    raise RuntimeError(f"Chromium exited during {method}")
                self.buffer.extend(chunk)
                continue
            position = self.buffer.index(0)
            message = json.loads(self.buffer[:position])
            del self.buffer[:position + 1]
            if message.get("id") != self.sequence:
                continue
            if "error" in message:
                raise RuntimeError(f"{method}: {message['error']}")
            return message.get("result", {})

    def evaluate(self, expression):
        result = self.request("Runtime.evaluate", expression=expression, returnByValue=True)
        if "exceptionDetails" in result:
            raise RuntimeError(f"Chromium evaluation failed: {result['exceptionDetails']}")
        return result["result"].get("value")


def wait_for(browser, expression, description):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        if result := browser.evaluate(expression):
            return result
        time.sleep(0.05)
    raise TimeoutError(f"V41 did not reach {description}")


def fixture(source, theme, width, height):
    # Use the supplied raster at one physical pixel per source pixel. Hide only
    # unrelated mock desktop layers, so the original lens and its layout run.
    if "</body>" not in source:
        raise ValueError("Expected standalone V41 HTML with a closing body tag")
    patch = (
        "<style>.wall,.widgets,.dock,.desktop,#files,.menubar"
        "{visibility:hidden!important}"
        "#control-btn{visibility:visible!important;opacity:0!important}"
        "body{min-height:100vh;background:url('backdrop.png') left top / "
        f"{width}px {height}px no-repeat fixed!important}}</style>"
        '<script>document.documentElement.dataset.theme=' + json.dumps(theme)
        + ';document.querySelector("#appearance use").setAttribute("href",'
        + json.dumps("#i-moon" if theme == "dark" else "#i-sun") + ');</script>'
    )
    head, close, tail = source.rpartition("</body>")
    return head + patch + close + tail


def capture(args):
    expected = (args.width * args.scale, args.height * args.scale)
    raw = args.backdrop.read_bytes()
    if png_size(raw) != expected:
        raise ValueError(f"--backdrop must be {expected[0]}×{expected[1]} physical pixels")
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-v41-capture-") as work:
        stage = Path(work)
        html = stage / "reference.html"
        html.write_text(
            fixture(args.source.read_text(encoding="utf-8"), args.theme, args.width, args.height),
            encoding="utf-8",
        )
        (stage / "backdrop.png").write_bytes(raw)
        with (stage / "chromium.log").open("w+") as log:
            browser = DevTools(stage / "profile", log)
            try:
                targets = browser.request("Target.getTargets")["targetInfos"]
                target = next(item["targetId"] for item in targets if item["type"] == "page")
                browser.session = browser.request(
                    "Target.attachToTarget", targetId=target, flatten=True,
                )["sessionId"]
                browser.request("Network.enable")
                browser.request("Network.setBlockedURLs", urls=["http://*", "https://*"])
                browser.request(
                    "Emulation.setDeviceMetricsOverride",
                    width=args.width, height=args.height,
                    deviceScaleFactor=args.scale, mobile=False,
                )
                browser.request(
                    "Emulation.setEmulatedMedia",
                    features=[{"name": "prefers-reduced-motion", "value": "reduce"}],
                )
                browser.request("Page.navigate", url=html.as_uri())
                wait_for(
                    browser, "document.readyState === 'complete' && !!document.querySelector('#control-btn')",
                    "a loaded reference with Control Center",
                )
                dpr = browser.evaluate("devicePixelRatio")
                if dpr != args.scale:
                    raise RuntimeError("Chromium did not use the requested physical scale")
                browser.evaluate(
                    "window.__backdrop = new Image(); window.__backdrop.src = 'backdrop.png'; true"
                )
                wait_for(browser, "__backdrop.complete && __backdrop.naturalWidth > 0", "the PNG backdrop")

                def screenshot(name):
                    raw_png = base64.b64decode(browser.request(
                        "Page.captureScreenshot", format="png", fromSurface=True,
                        captureBeyondViewport=False,
                    )["data"])
                    if png_size(raw_png) != expected:
                        raise RuntimeError(f"Wrong screenshot size for {name}: {png_size(raw_png)}")
                    (args.out / name).write_bytes(raw_png)

                screenshot("reference-base.png")
                x, y = browser.evaluate(
                    "(() => {const r=document.querySelector('#control-btn').getBoundingClientRect();"
                    "return [r.x+r.width/2,r.y+r.height/2]})()"
                )
                for event in ("mousePressed", "mouseReleased"):
                    browser.request(
                        "Input.dispatchMouseEvent", type=event, x=x, y=y, button="left", clickCount=1,
                    )
                panel = wait_for(
                    browser,
                    """(() => {
                     const el=document.querySelector('#control');
                     if(el.hidden || document.documentElement.dataset.panelOptics !== 'on') return false;
                     const nodes=[...el.querySelectorAll('.cc-grid>.cc-module')];
                     if(!nodes.length || nodes.some(n=>n.dataset.liveLens !== 'ready')) return false;
                     if(!getComputedStyle(nodes[0]).backdropFilter.includes('url(')) return false;
                     const {x,y,width,height}=el.getBoundingClientRect();
                     const names={'wifi':'wifi','bluetooth':'bluetooth','air':'nearby','media':'media',
                       'windows':'windows','mirror':'mirror','ap':'appearance','keyboard':'keyboard',
                       'focus':'focus','display':'display','sound':'sound'};
                     const rects=Object.fromEntries(Object.entries(names).map(([css,key]) => {
                       const r=el.querySelector('.cc-'+css).getBoundingClientRect();
                       return [key,{x:r.x,y:r.y,width:r.width,height:r.height}];
                     }));
                     return {x,y,width,height,tiles:nodes.length,rects,
                             theme:document.documentElement.dataset.theme};
                    })()""",
                    "the opened panel with all tile lenses active",
                )
                if panel["theme"] != args.theme:
                    raise RuntimeError(f"V41 did not use requested theme: {panel}")
                time.sleep(0.2)
                screenshot("reference-open.png")
                (args.out / "reference.json").write_text(json.dumps({
                    "source": str(args.source), "logical_size": [args.width, args.height],
                    "physical_size": expected, "scale": args.scale, "theme": args.theme,
                    "dpr": dpr, "panel": panel, "rects": panel["rects"], "live_lens": True,
                }, indent=2) + "\n")
            finally:
                browser.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=SOURCE)
    parser.add_argument("--backdrop", type=Path, required=True)
    parser.add_argument("--theme", choices=("light", "dark"), required=True)
    parser.add_argument("--width", type=int, required=True)
    parser.add_argument("--height", type=int, required=True)
    parser.add_argument("--scale", type=int, choices=(1, 2), required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    if not (1 <= args.width <= 4096 and 1 <= args.height <= 4096):
        parser.error("logical width and height must be in 1–4096")
    capture(args)


if __name__ == "__main__":
    main()
