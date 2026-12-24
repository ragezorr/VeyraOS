#!/usr/bin/env python3
"""Capture the immutable V41 File context popup using genuine right clicks."""

import argparse
import base64
import json
from pathlib import Path
import tempfile

from v41_notifications_capture import open_desktop_chromium
from v41_reference_capture import SOURCE, fixture, png_size, wait_for


NORMAL_FILE = "План релиза.txt"
EDGE_FILE = "README.txt"
MEASURE = """(() => {
 const p=document.querySelector('#astra-context-menu');
 const keys=['backgroundColor','backdropFilter','borderRadius','borderTop','borderRight',
   'borderBottom','borderLeft','boxShadow','color','fontFamily','fontSize','fontWeight',
   'letterSpacing','lineHeight','margin','padding','textShadow','gap','display','minHeight'];
 function m(el) {
   const {x,y,width,height}=el.getBoundingClientRect(),s=getComputedStyle(el);
   return {x,y,width,height,text:el.textContent.trim(),
     ...Object.fromEntries(keys.map(k=>[k,s[k]]))};
 }
 return {menu:m(p), kind:p.dataset.contextKind, hidden:p.hidden, label:p.getAttribute('aria-label'),
   selected:[...document.querySelectorAll('#files button[aria-selected=true], #files tr[aria-selected=true] button[data-i]')].map(b=>b.getAttribute('aria-label')),
   rows:[...p.children].map(b=>b.tagName==='HR'?{separator:m(b)}:{
     row:m(b),command:b.dataset.contextCommand,role:b.getAttribute('role'),
     current:b.dataset.current,checked:b.getAttribute('aria-checked'),hover:b.matches(':hover'),
   }),
   dpr:devicePixelRatio, pointer:matchMedia('(pointer:fine)').matches,
   hover_media:matchMedia('(hover:hover)').matches};
})()"""


def capture(args):
    expected = args.width * args.scale, args.height * args.scale
    backdrop = args.backdrop.read_bytes()
    if png_size(backdrop) != expected:
        raise ValueError(f"Expected {expected[0]}×{expected[1]} physical backdrop")
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-v41-file-context-",
                                     ignore_cleanup_errors=True) as temp:
        stage = Path(temp)
        source = args.source.read_text(encoding="utf-8")
        begin, close, end = fixture(source, args.theme, args.width, args.height).rpartition("</body>")
        html = stage / "reference.html"
        # The real window and its real seeded files must receive pointer input.
        # The supplied static PNG provides the pixels immediately behind the menu.
        html.write_text(begin + """
          <style>#files{visibility:visible!important;opacity:0!important}</style>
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
                wait_for(browser, "document.readyState==='complete' && !!document.querySelector('#content button[data-i]')",
                         "rendered V41 Finder file")
                browser.evaluate("window.__backdrop=new Image(); __backdrop.src='backdrop.png'; true")
                wait_for(browser, "__backdrop.complete && __backdrop.naturalWidth > 0", "background PNG")
                base = browser.evaluate(MEASURE)
                if base["dpr"] != args.scale or not base["pointer"] or not base["hover_media"]:
                    raise RuntimeError("Unexpected Chromium scale or pointer profile")

                def screenshot(tag):
                    value = browser.request("Page.captureScreenshot", format="png", fromSurface=True,
                                            captureBeyondViewport=False)["data"]
                    image = base64.b64decode(value)
                    if png_size(image) != expected:
                        raise RuntimeError(f"Wrong screenshot dimensions ({tag})")
                    (args.out / f"reference-{tag}.png").write_bytes(image)

                def click(x, y, button="left"):
                    for event in ("mousePressed", "mouseReleased"):
                        browser.request("Input.dispatchMouseEvent", type=event, x=x, y=y,
                                        button=button, clickCount=1)

                def move(x, y):
                    browser.request("Input.dispatchMouseEvent", type="mouseMoved", x=x, y=y)

                def center(rect):
                    return rect["x"] + rect["width"] / 2, rect["y"] + rect["height"] / 2

                def choose_point(mode, name, edge=False):
                    return browser.evaluate("""((name, mode, edge)=>{
                      const b=[...document.querySelectorAll('#content button[data-i]')]
                         .find(b=>b.getAttribute('aria-label')===name);
                      if (!b) throw Error('Missing seeded file: '+name);
                      b.scrollIntoView({block:edge?'end':'nearest',inline:'nearest'});
                      const node=mode==='list'?b.closest('tr'):b, r=node.getBoundingClientRect();
                      const frame=document.querySelector('#content').getBoundingClientRect();
                      const bound={left:Math.max(0,r.left,frame.left),top:Math.max(0,r.top,frame.top),
                        right:Math.min(innerWidth,r.right,frame.right),bottom:Math.min(innerHeight,r.bottom,frame.bottom)};
                      if(bound.right<=bound.left || bound.bottom<=bound.top) throw Error('File not visible');
                      const x=Math.floor(edge?bound.right-3:(bound.left+bound.right)/2);
                      const y=Math.floor(edge?bound.bottom-3:(bound.top+bound.bottom)/2);
                      const hit=document.elementFromPoint(x,y);
                      if(!hit||!node.contains(hit)) throw Error('Chosen pointer does not hit seeded file');
                      return {x,y,hit:hit.tagName,bounds:bound};
                    })(""" + json.dumps(name) + "," + json.dumps(mode) + "," + json.dumps(edge) + ")")

                def state(tag, mode, name, edge=False):
                    point = choose_point(mode, name, edge)
                    move(point["x"], point["y"])
                    click(point["x"], point["y"], "right")
                    wait_for(browser, """!document.querySelector('#astra-context-menu').hidden &&
                       document.querySelector('#astra-context-menu').dataset.contextKind==='file'""", tag)
                    opened = browser.evaluate(MEASURE)
                    if opened["selected"] != [name] or any(r.get("current") == "true" for r in opened["rows"]):
                        raise RuntimeError("The real file was not selected, or RMB incorrectly highlights a row")
                    menu = opened["menu"]
                    for axis, dimension, total in (("x", "width", args.width), ("y", "height", args.height)):
                        pos = round(max(7, min(point[axis], total - menu[dimension] - 7)))
                        if menu[axis] != pos:
                            raise RuntimeError(f"Incorrect V41 clamp on {axis}: {menu[axis]} vs {pos}")
                    compared = None
                    if args.compare_at is not None:
                        x, y = args.compare_at
                        if not (0 <= x <= args.width - menu["width"] and
                                0 <= y <= args.height - menu["height"]):
                            raise ValueError("--compare-at must keep the entire measured popup in viewport")
                        browser.evaluate(f"""(() => {{
                          const p=document.querySelector('#astra-context-menu');
                          p.style.left='{x}px';p.style.top='{y}px';return true;
                        }})()""")
                        compared = browser.evaluate(MEASURE)
                        if (compared["menu"]["x"], compared["menu"]["y"]) != (x, y):
                            raise RuntimeError("Browser comparison popup did not align")
                    screenshot(f"{tag}-open")
                    anchored = compared if compared is not None else opened
                    preview = next(r for r in anchored["rows"] if r.get("command") == "preview")
                    move(*center(preview["row"]))
                    wait_for(browser, """document.querySelector('#astra-context-menu button[data-context-command=preview]').dataset.current==='true'""",
                             f"{tag} hover")
                    screenshot(f"{tag}-hover")
                    hover = browser.evaluate(MEASURE)
                    click(2, args.height - 2)
                    wait_for(browser, "document.querySelector('#astra-context-menu').hidden", f"{tag} dismissed")
                    return {"file": name, "point": point, "open": opened,
                            "comparison_open": compared, "hover": hover}

                screenshot("base")
                results = {"grid": state("grid", "grid", NORMAL_FILE)}
                sel = '#files .views button[data-action=list]'
                r = browser.evaluate(f"document.querySelector({json.dumps(sel)}).getBoundingClientRect().toJSON()")
                click(*center(r))
                wait_for(browser, "!!document.querySelector('#content .listing [data-row]')", "real Files list switch")
                results["list"] = state("list", "list", NORMAL_FILE)
                if args.edge:
                    # Wider V41 windows allow real title-bar dragging. Move the
                    # actual click target near the lower viewport edge to exercise
                    # both clamps; compact V41 windows cannot be dragged.
                    if args.width > 700:
                        item = choose_point("list", EDGE_FILE, True)
                        bar = browser.evaluate("document.querySelector('#folder-name').getBoundingClientRect().toJSON()")
                        x, y = bar["x"] + bar["width"] / 2, bar["y"] + bar["height"] / 2
                        dy = max(0, args.height - 22 - item["y"])
                        browser.request("Input.dispatchMouseEvent", type="mousePressed", x=x, y=y,
                                        button="left", buttons=1, clickCount=1)
                        browser.request("Input.dispatchMouseEvent", type="mouseMoved", x=x, y=y + dy,
                                        button="left", buttons=1)
                        browser.request("Input.dispatchMouseEvent", type="mouseReleased", x=x, y=y + dy,
                                        button="left", buttons=0, clickCount=1)
                    results["edge"] = state("edge", "list", EDGE_FILE, True)
                    edge = results["edge"]
                    axes = [a for a in ("x", "y") if edge["open"]["menu"][a] != edge["point"][a]]
                    if not axes or (args.width > 700 and axes != ["x", "y"]):
                        raise RuntimeError("Edge scenario did not exercise clamping")
                data = {"source": str(args.source), "theme": args.theme, "scale": args.scale,
                        "logical_size": [args.width, args.height], "physical_size": expected,
                        "cases": results}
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
    parser.add_argument("--edge", action="store_true")
    parser.add_argument("--compare-at", metavar=("X","Y"), type=int, nargs=2,
                        help="Align screenshot to a native popup after recording the genuine V41 position")
    parser.add_argument("--out", type=Path, required=True)
    capture(parser.parse_args())


if __name__ == "__main__":
    main()
