#!/usr/bin/env python3
"""Capture V41 File menu against an exact supplied full-frame background."""

import argparse
import base64
import json
from pathlib import Path
import tempfile

from v41_notifications_capture import open_desktop_chromium
from v41_reference_capture import SOURCE, fixture, png_size, wait_for


MEASURE = """(() => {
 const trigger=document.querySelector('[data-menu=file]'), menu=document.querySelector('#menu');
 const keys=['backgroundColor','backdropFilter','borderRadius','borderTop','borderRight',
  'borderBottom','borderLeft','boxShadow','color','fontFamily','fontSize','fontWeight',
  'letterSpacing','lineHeight','margin','padding','textShadow','gridTemplateColumns','gap'];
 function measure(el) {
   const {x,y,width,height}=el.getBoundingClientRect(), s=getComputedStyle(el);
   return {x,y,width,height,text:el.textContent.trim(),hover:el.matches(':hover'),
    focus_visible:el.matches(':focus-visible'),...Object.fromEntries(keys.map(k=>[k,s[k]]))};
 }
 return {trigger:measure(trigger), menu:measure(menu), expanded:trigger.getAttribute('aria-expanded'),
   rows:[...menu.querySelectorAll('button')].map(b=>({
      action:b.dataset.action, row:measure(b), check:measure(b.children[0]),
      label:measure(b.children[1]), shortcut:measure(b.children[2]),
   })),
   lens:menu.dataset.astraLiveMenu, pointer:matchMedia('(pointer:fine)').matches,
   hover_media:matchMedia('(hover:hover)').matches, dpr:devicePixelRatio,
   app:document.querySelector('#active-app').textContent.trim()};
})()"""


def capture(args):
    size = (args.width * args.scale, args.height * args.scale)
    backdrop = args.backdrop.read_bytes()
    if png_size(backdrop) != size:
        raise ValueError(f"Expected {size[0]}×{size[1]} physical backdrop")
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-v41-file-menu-") as tmp:
        stage = Path(tmp)
        src = fixture(args.source.read_text(encoding="utf-8"), args.theme, args.width, args.height)
        begin, close, end = src.rpartition("</body>")
        html = stage / "reference.html"
        # Keep the real button laid out and clickable. Its ink is already
        # captured in the shared background, so suppress only its own paint.
        # Its CSS/computed state remains observable in the metrics.
        html.write_text(begin + """
          <style>.menubar [data-menu=file]{visibility:visible!important;opacity:0!important}</style>
        """ + close + end, encoding="utf-8")
        (stage / "backdrop.png").write_bytes(backdrop)
        with (stage / "chromium.log").open("w+") as log:
            browser = open_desktop_chromium(stage, log)
            try:
                tid = next(x["targetId"] for x in browser.request("Target.getTargets")["targetInfos"]
                           if x["type"] == "page")
                browser.session = browser.request("Target.attachToTarget", targetId=tid,
                                                  flatten=True)["sessionId"]
                browser.request("Network.enable")
                browser.request("Network.setBlockedURLs", urls=["http://*", "https://*"])
                browser.request("Emulation.setDeviceMetricsOverride", width=args.width, height=args.height,
                                deviceScaleFactor=args.scale, mobile=False)
                browser.request("Emulation.setEmulatedMedia",
                                features=[{"name": "prefers-reduced-motion", "value": "reduce"}])
                browser.request("Page.navigate", url=html.as_uri())
                wait_for(browser, "document.readyState==='complete' && !!document.querySelector('[data-menu=file]')",
                         "V41 file trigger")
                browser.evaluate("window.__backdrop=new Image(); __backdrop.src='backdrop.png'; true")
                wait_for(browser, "__backdrop.complete && __backdrop.naturalWidth > 0", "background PNG")
                base = browser.evaluate(MEASURE)
                if base["dpr"] != args.scale or not base["pointer"] or not base["hover_media"]:
                    raise RuntimeError("Unexpected chromium scale or pointer profile")
                if browser.evaluate("document.documentElement.dataset.theme") != args.theme:
                    raise RuntimeError("Unexpected chromium theme")

                def screenshot(name):
                    data = browser.request("Page.captureScreenshot", format="png", fromSurface=True,
                                           captureBeyondViewport=False)["data"]
                    blob = base64.b64decode(data)
                    if png_size(blob) != size:
                        raise RuntimeError(f"Wrong screenshot size ({name})")
                    (args.out / f"reference-{name}.png").write_bytes(blob)

                def move(x, y):
                    browser.request("Input.dispatchMouseEvent", type="mouseMoved", x=x, y=y)

                def center(rect):
                    return rect["x"] + rect["width"] / 2, rect["y"] + rect["height"] / 2

                screenshot("base")
                trigger = base["trigger"]
                if trigger["width"] == 0:
                    raise RuntimeError("File trigger is hidden at requested width")
                x, y = center(trigger)
                for event in ("mousePressed", "mouseReleased"):
                    browser.request("Input.dispatchMouseEvent", type=event, x=x, y=y,
                                    button="left", clickCount=1)
                move(2, args.height - 2)
                wait_for(browser, "!document.querySelector('#menu').hidden && document.querySelector('#menu').childElementCount===3",
                         "real File menu click")
                opened = browser.evaluate(MEASURE)
                if args.theme == "dark" and (opened["lens"] != "true" or "url(" not in opened["menu"]["backdropFilter"]):
                    raise RuntimeError("V41 live dark luma filter is inactive")
                screenshot("open")
                hovered = []
                for i in range(len(opened["rows"])):
                    state = f"hover-{i + 1}"
                    move(*center(opened["rows"][i]["row"]))
                    wait_for(browser, f"document.querySelectorAll('#menu button')[{i}].matches(':hover')",
                             f"File menu mouse {state}")
                    screenshot(state)
                    hovered.append(browser.evaluate(MEASURE))
                (args.out / "reference.json").write_text(json.dumps({
                    "source": str(args.source), "theme": args.theme, "scale": args.scale,
                    "logical_size": [args.width, args.height], "physical_size": size,
                    "open": opened, "hovered": hovered,
                }, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
            finally:
                browser.close()


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--source", type=Path, default=SOURCE)
    p.add_argument("--theme", choices=("light", "dark"), required=True)
    p.add_argument("--width", type=int, default=1000)
    p.add_argument("--height", type=int, default=670)
    p.add_argument("--scale", type=int, choices=(1, 2), default=1)
    p.add_argument("--backdrop", type=Path, required=True)
    p.add_argument("--out", type=Path, required=True)
    capture(p.parse_args())


if __name__ == "__main__":
    main()
