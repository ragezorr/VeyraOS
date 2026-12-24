#!/usr/bin/env python3
"""Capture V41 Notification Center's fixture states on a supplied PNG backdrop."""

import argparse
import base64
import json
import os
import shlex
import subprocess
from pathlib import Path
import tempfile

from v41_reference_capture import DevTools, SOURCE, chromium, fixture, png_size, wait_for


FROZEN_INSTANT = "2026-12-21T12:34:00+02:00"
FROZEN_ZONE = "Europe/Kyiv"
FREEZE = """(() => {
  const NativeDate=Date, t=NativeDate.parse(FROZEN);
  if (window.__veyraFixtureTime === t) return;
  window.__veyraFixtureTime=t;
  window.Date = new Proxy(NativeDate,{
    apply:()=>new NativeDate(t).toString(),
    construct:(target,args)=>new target(...(args.length ? args : [t])),
    get:(target,key)=>key==='now' ? ()=>t : Reflect.get(target,key),
  });
})();""".replace("FROZEN", json.dumps(FROZEN_INSTANT))

MEASURE = """(() => {
  const root=document.querySelector('#astra-notifications');
  const banner=document.querySelector('#astra-n-banner');
  function measure(el,pseudo=null) {
    const {x,y,width,height}=el.getBoundingClientRect();
    const s=getComputedStyle(el,pseudo);
    return {x,y,width,height,text:pseudo ? "" : el.textContent.trim(),visible:!!(width && height) && s.visibility==='visible',
      color:s.color,background:s.background,backdrop_filter:s.backdropFilter,
      border:s.border,radius:s.borderRadius,shadow:s.boxShadow,text_shadow:s.textShadow,
      padding:s.padding,gap:s.gap,margin:s.margin,font:s.fontFamily,font_size:s.fontSize,
      weight:s.fontWeight,line_height:s.lineHeight,letter_spacing:s.letterSpacing,
      opacity:s.opacity,inset:s.inset};
  }
  const selectors={
    priority:'.an-priority',header:'.an-head',title:'.an-head h2',clear:'.an-clear-all',
    list:'.an-list',group:'.an-group',group_header:'.an-group-head',expand:'.an-expand',
    collapse:'[data-an-action=collapse]',empty:'.an-empty',widgets:'.an-widgets',
    calendar:'.an-widget:first-child',calendar_label:'.an-widget:first-child .an-widget-label',
    calendar_line:'.an-calendar-line',day_grid:'.an-days',today:'.an-today',
    clock_widget:'.an-clock-widget',clock_label:'.an-clock-widget .an-widget-label',
    clock_face:'.an-clock-face',clock_time:'.an-time',toolbar:'.an-toolbar',
    demo:'[data-an-action=demo]',
  };
  const rects=Object.fromEntries(Object.entries(selectors).flatMap(([k,s])=>{
    const el=root.querySelector(s); return el ? [[k,measure(el)]] : [];
  }));
  rects.panel=measure(root);
  rects.clock_trigger=measure(document.querySelector('#clock'));
  rects.banner=measure(banner);
  function card(el) {
    const sub={icon:'.an-icon',copy:'.an-copy',meta:'.an-meta',body:'.an-body',
               title:'.an-copy strong',time:'.an-meta time',dismiss:'.an-dismiss'};
    return {rect:measure(el),priority:el.classList.contains('an-important'),
      parts:Object.fromEntries(Object.entries(sub).flatMap(([k,s])=>{
        const node=el.querySelector(s); return node ? [[k,measure(node)]] : [];
      }))};
  }
  const stack=root.querySelector('.an-group[data-folded]');
  return {rects, folded:!!stack, cards:[...root.querySelectorAll('.an-card')].map(card),
    stack:stack ? {after:measure(stack,'::after'),before:measure(stack,'::before')} : null,
    region:measure(document.body,'::after'),
    banner_card:banner.querySelector('.an-card') ? card(banner.querySelector('.an-card')) : null,
    frozen_time:root.querySelector('.an-time').textContent,
    hover:matchMedia('(hover: hover)').matches, fine_pointer:matchMedia('(pointer: fine)').matches,
  };
})()"""


def open_desktop_chromium(stage, log):
    # Headless Chromium normally reports hover:none. Use Chromium’s genuine
    # fine mouse profile so V41 applies its own desktop CSS, not our override.
    real = chromium()
    wrapper = stage / "chromium-desktop"
    wrapper.write_text(
        "#!/bin/sh\nexec " + shlex.quote(real)
        + ' --blink-settings=primaryHoverType=2,availableHoverTypes=2,'
        + 'primaryPointerType=4,availablePointerTypes=4 "$@"\n'
    )
    wrapper.chmod(0o700)
    previous = os.environ.get("VEYRA_CHROMIUM")
    os.environ["VEYRA_CHROMIUM"] = str(wrapper)
    try:
        return DevTools(stage / "profile", log)
    finally:
        if previous is None:
            del os.environ["VEYRA_CHROMIUM"]
        else:
            os.environ["VEYRA_CHROMIUM"] = previous


def capture(args):
    size = args.width * args.scale, args.height * args.scale
    bytes_in = args.backdrop.read_bytes()
    if png_size(bytes_in) != size:
        raise ValueError(f"--backdrop must be {size[0]}×{size[1]} physical pixels")
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-v41-notifications-") as temp:
        stage = Path(temp)
        html = stage / "reference.html"
        source = fixture(args.source.read_text(encoding="utf-8"), args.theme, args.width, args.height)
        begin, close, end = source.rpartition("</body>")
        html.write_text(begin + "<style>#clock{visibility:visible!important;opacity:0!important}</style>" + close + end)
        (stage / "backdrop.png").write_bytes(bytes_in)
        with (stage / "chromium.log").open("w+") as log:
            browser = open_desktop_chromium(stage, log)
            try:
                infos = browser.request("Target.getTargets")["targetInfos"]
                target = next(item["targetId"] for item in infos if item["type"] == "page")
                browser.session = browser.request(
                    "Target.attachToTarget", targetId=target, flatten=True,
                )["sessionId"]
                browser.request("Network.enable")
                browser.request("Network.setBlockedURLs", urls=["http://*", "https://*"])
                browser.request(
                    "Emulation.setDeviceMetricsOverride", width=args.width, height=args.height,
                    deviceScaleFactor=args.scale, mobile=False,
                )
                browser.request(
                    "Emulation.setEmulatedMedia",
                    features=[{"name": "prefers-reduced-motion", "value": "reduce"}],
                )
                browser.request("Emulation.setTimezoneOverride", timezoneId=FROZEN_ZONE)
                browser.request("Page.addScriptToEvaluateOnNewDocument", source=FREEZE)
                browser.request("Page.navigate", url=html.as_uri())
                wait_for(
                    browser, "document.readyState === 'complete' && !!document.querySelector('#clock[aria-controls=astra-notifications]')",
                    "V41 notification trigger",
                )
                # Also apply after navigation in case a browser configuration
                # omitted the pre-document hook; the freeze shim is idempotent.
                browser.evaluate(FREEZE)
                dpr = browser.evaluate("devicePixelRatio")
                if dpr != args.scale or browser.evaluate("document.documentElement.dataset.theme") != args.theme:
                    raise RuntimeError("Chromium did not use the requested DPR and theme")
                browser.evaluate(
                    "window.__backdrop = new Image(); window.__backdrop.src = 'backdrop.png'; true"
                )
                wait_for(browser, "__backdrop.complete && __backdrop.naturalWidth > 0", "PNG backdrop")

                def screenshot(name):
                    raw = base64.b64decode(browser.request(
                        "Page.captureScreenshot", format="png", fromSurface=True,
                        captureBeyondViewport=False,
                    )["data"])
                    if png_size(raw) != size:
                        raise RuntimeError(f"Wrong screenshot dimensions for {name}: {png_size(raw)}")
                    (args.out / f"reference-{name}.png").write_bytes(raw)

                def click(selector):
                    s = json.dumps(selector)
                    x, y = browser.evaluate(
                        f"(() => {{const r=document.querySelector({s}).getBoundingClientRect();"
                        "return [r.x+r.width/2,r.y+r.height/2]})()"
                    )
                    for event in ("mousePressed", "mouseReleased"):
                        browser.request(
                            "Input.dispatchMouseEvent", type=event, x=x, y=y, button="left", clickCount=1,
                        )
                    browser.request("Input.dispatchMouseEvent", type="mouseMoved", x=2, y=args.height-2)

                def state(name, condition):
                    wait_for(browser, condition, f"Notification Center state: {name}")
                    info = browser.evaluate(MEASURE)
                    if not (info["hover"] and info["fine_pointer"]):
                        raise RuntimeError("Chromium did not activate the desktop mouse profile")
                    if info["frozen_time"] != "12:34":
                        raise RuntimeError(f"Clock fixture wrong: {info['frozen_time']!r}")
                    screenshot(name)
                    return info

                screenshot("base")
                click("#clock")
                collapsed = state(
                    "collapsed",
                    "!!document.querySelector('#astra-notifications:not([hidden]) .an-group[data-folded] .an-card[data-n22-lens]')",
                )
                click("#astra-notifications [data-an-action=expand]")
                expanded = state(
                    "expanded",
                    "document.querySelectorAll('#astra-notifications .an-group:not([data-folded]) .an-card[data-n22-lens]').length===3",
                )
                click("#astra-notifications [data-an-action=clear-all]")
                cleared = state(
                    "cleared",
                    "!!document.querySelector('#astra-notifications .an-empty') && !!document.querySelector('#astra-notifications .an-priority .an-card')",
                )
                click("#astra-notifications [data-an-action=demo]")
                banner = state(
                    "banner",
                    "!!document.querySelector('#astra-n-banner:not([hidden]) .an-card[data-n22-lens]')",
                )
                (args.out / "reference.json").write_text(json.dumps({
                    "source":str(args.source), "logical_size":[args.width,args.height],
                    "physical_size":size, "scale":args.scale, "dpr":dpr, "theme":args.theme,
                    "frozen_widget_instant":FROZEN_INSTANT, "timezone":FROZEN_ZONE,
                    "pointer_profile":"Chromium desktop mouse",
                    "collapsed":collapsed, "expanded":expanded, "cleared":cleared, "banner":banner,
                }, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
            finally:
                # Ask Chromium to shut down all profile-writing processes before
                # unlinking the fresh temporary profile.
                browser.session = None
                try:
                    browser.request("Browser.close")
                except (RuntimeError, TimeoutError, BrokenPipeError):
                    pass
                # Let the browser complete its graceful close before the
                # generic helper would immediately terminate a live parent.
                try:
                    browser.process.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    pass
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
