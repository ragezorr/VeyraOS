#!/usr/bin/env python3
"""Capture the immutable V41 left menu bar family on one supplied backdrop."""

import argparse
import base64
import json
from pathlib import Path
import tempfile

from v41_notifications_capture import open_desktop_chromium
from v41_reference_capture import SOURCE, fixture, png_size, wait_for


MENUS = ("system", "app", "file", "view", "go", "window", "help")
MEASURE = """(kind => {
 const triggers=[...document.querySelectorAll('.menubar .menus [data-menu]')];
 const menu=document.querySelector('#menu'), trigger=triggers.find(b=>b.dataset.menu===kind);
 const keys=['backgroundColor','backdropFilter','borderRadius','borderTop','borderRight',
   'borderBottom','borderLeft','boxShadow','color','fontFamily','fontSize','fontWeight',
   'letterSpacing','lineHeight','margin','padding','textShadow','gridTemplateColumns','gap','display'];
 function measure(el) {
   const {x,y,width,height}=el.getBoundingClientRect(), s=getComputedStyle(el);
   return {x,y,width,height,text:el.textContent.trim(),hover:el.matches(':hover'),
     focus_visible:el.matches(':focus-visible'),...Object.fromEntries(keys.map(k=>[k,s[k]]))};
 }
 return {trigger:measure(trigger), triggers:Object.fromEntries(triggers.map(b=>[b.dataset.menu,measure(b)])),
   expanded:trigger.getAttribute('aria-expanded'), menu:measure(menu),
   rows:[...menu.children].map(b=>b.tagName==='HR' ? {separator:measure(b)} : {
     action:b.dataset.action, pressed:b.getAttribute('aria-pressed'), row:measure(b),
     check:measure(b.children[0]), label:measure(b.children[1]), shortcut:measure(b.children[2]),
   }), lens:menu.dataset.astraLiveMenu, pointer:matchMedia('(pointer:fine)').matches,
   hover_media:matchMedia('(hover:hover)').matches, dpr:devicePixelRatio,
   app:document.querySelector('#active-app').textContent.trim()};
})"""


def capture(args):
    expected = args.width * args.scale, args.height * args.scale
    backdrop = args.backdrop.read_bytes()
    if png_size(backdrop) != expected:
        raise ValueError(f"Expected {expected[0]}×{expected[1]} physical backdrop")
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-v41-left-menus-",
                                     ignore_cleanup_errors=True) as tmp:
        stage = Path(tmp)
        source = args.source.read_text(encoding="utf-8")
        begin, close, end = fixture(source, args.theme, args.width, args.height).rpartition("</body>")
        html = stage / "reference.html"
        html.write_text(begin + """
          <style>.menubar .menus [data-menu]{visibility:visible!important;opacity:0!important}</style>
        """ + close + end, encoding="utf-8")
        (stage / "backdrop.png").write_bytes(backdrop)
        with (stage / "chromium.log").open("w+") as log:
            browser = open_desktop_chromium(stage, log)
            try:
                tid = next(t["targetId"] for t in browser.request("Target.getTargets")["targetInfos"]
                           if t["type"] == "page")
                browser.session = browser.request("Target.attachToTarget", targetId=tid,
                                                  flatten=True)["sessionId"]
                browser.request("Network.enable")
                browser.request("Network.setBlockedURLs", urls=["http://*", "https://*"])
                browser.request("Emulation.setDeviceMetricsOverride", width=args.width, height=args.height,
                                deviceScaleFactor=args.scale, mobile=False)
                browser.request("Emulation.setEmulatedMedia",
                                features=[{"name": "prefers-reduced-motion", "value": "reduce"}])
                browser.request("Page.navigate", url=html.as_uri())
                wait_for(browser, "document.readyState==='complete' && !!document.querySelector('#menu')",
                         "V41 shared menu")
                browser.evaluate("window.__backdrop=new Image(); __backdrop.src='backdrop.png'; true")
                wait_for(browser, "__backdrop.complete && __backdrop.naturalWidth > 0", "background PNG")

                def measure(kind):
                    return browser.evaluate(MEASURE + f"({json.dumps(kind)})")

                base = measure("file")
                if base["dpr"] != args.scale or not base["pointer"] or not base["hover_media"]:
                    raise RuntimeError("Unexpected Chromium scale or pointer profile")
                if browser.evaluate("document.documentElement.dataset.theme") != args.theme:
                    raise RuntimeError("Unexpected Chromium theme")

                def screenshot(tag):
                    value = browser.request("Page.captureScreenshot", format="png", fromSurface=True,
                                            captureBeyondViewport=False)["data"]
                    image = base64.b64decode(value)
                    if png_size(image) != expected:
                        raise RuntimeError(f"Wrong screenshot dimensions ({tag})")
                    (args.out / f"reference-{tag}.png").write_bytes(image)

                def click(x, y):
                    for event in ("mousePressed", "mouseReleased"):
                        browser.request("Input.dispatchMouseEvent", type=event, x=x, y=y,
                                        button="left", clickCount=1)

                def move(x, y):
                    browser.request("Input.dispatchMouseEvent", type="mouseMoved", x=x, y=y)

                def center(rect):
                    return rect["x"] + rect["width"] / 2, rect["y"] + rect["height"] / 2

                screenshot("base")
                result = {}
                for kind in MENUS:
                    trigger = base["triggers"][kind]
                    if not trigger["width"]:
                        result[kind] = {"hidden": True, "trigger": trigger}
                        continue
                    click(*center(trigger))
                    move(2, args.height - 2)
                    wait_for(browser, f"!document.querySelector('#menu').hidden && document.querySelector('[data-menu={kind}]').getAttribute('aria-expanded')==='true'",
                             f"real {kind} menu click")
                    opened = measure(kind)
                    if args.theme == "dark" and (opened["lens"] != "true"
                                                or "url(" not in opened["menu"]["backdropFilter"]):
                        raise RuntimeError("V41 live dark luma filter is inactive")
                    screenshot(f"{kind}-open")
                    regular = [r for r in opened["rows"] if "row" in r]
                    hover = next((r for r in regular if r["pressed"] == "true"), regular[0])
                    move(*center(hover["row"]))
                    wait_for(browser, f"document.querySelector('#menu button[data-action={hover['action']}]').matches(':hover')",
                             f"real {kind} row hover")
                    screenshot(f"{kind}-hover")
                    result[kind] = {"open": opened, "hovered": measure(kind),
                                    "hover_action": hover["action"]}
                    click(2, args.height - 2)
                    wait_for(browser, "!!document.querySelector('#menu').hidden", f"{kind} menu close")
                # Exercise the real radio and toggle, not synthetic aria attributes.
                if not result["view"].get("hidden"):
                    view_button = center(base["triggers"]["view"])
                    click(*view_button)
                    wait_for(browser, "!document.querySelector('#menu').hidden", "reopen View")
                    rows = {r["action"]: r for r in measure("view")["rows"] if "row" in r}
                    click(*center(rows["list"]["row"]))
                    wait_for(browser, "!!document.querySelector('#menu').hidden", "select List")
                    click(*view_button)
                    move(2, args.height - 2)
                    wait_for(browser, "!!document.querySelector('#menu [data-action=list][aria-pressed=true]')",
                             "real List check state")
                    screenshot("view-list")
                    result["view"]["list_selected"] = measure("view")
                    rows = {r["action"]: r for r in result["view"]["list_selected"]["rows"] if "row" in r}
                    click(*center(rows["panel-optics"]["row"]))
                    wait_for(browser, "!!document.querySelector('#menu').hidden", "toggle panel optics")
                    click(*view_button)
                    move(2, args.height - 2)
                    wait_for(browser, "!!document.querySelector('#menu [data-action=panel-optics][aria-pressed=false]')",
                             "real panel optics unchecked state")
                    screenshot("view-optics-off")
                    result["view"]["optics_off"] = measure("view")

                data = {"source": str(args.source), "theme": args.theme, "scale": args.scale,
                        "logical_size": [args.width, args.height], "physical_size": expected,
                        "app": base["app"], "menus": result}
                (args.out / "reference.json").write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n",
                                                         encoding="utf-8")
            finally:
                browser.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=SOURCE)
    parser.add_argument("--theme", choices=("light", "dark"), required=True)
    parser.add_argument("--width", type=int, default=1000)
    parser.add_argument("--height", type=int, default=670)
    parser.add_argument("--scale", type=int, choices=(1, 2), default=1)
    parser.add_argument("--backdrop", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    capture(parser.parse_args())


if __name__ == "__main__":
    main()
