#!/usr/bin/env python3
"""Capture empty and populated V41 Spotlight with Chromium on a supplied backdrop."""

import argparse
import base64
import json
from pathlib import Path
import tempfile

from v41_reference_capture import DevTools, SOURCE, fixture, png_size, wait_for


LAYOUT = r"""(() => {
  const root = document.querySelector('#astra-spotlight-modal');
  if (!root.open || root.dataset.motionState !== 'open' || root.dataset.resizing === 'true') return false;
  const results = root.querySelector('.astsp-result-area');
  const form = root.querySelector('.astsp-form');
  const checkLens = el => el.dataset.liveLens === 'ready' && getComputedStyle(el).backdropFilter.includes('url(');
  if (!checkLens(form)) return false;
  const expectedQuery = __QUERY__;
  const field = root.querySelector('.astsp-field');
  const openResults = results.dataset.folded === 'false';
  if (field.value !== expectedQuery || openResults !== Boolean(expectedQuery)) return false;
  if (openResults && !checkLens(results)) return false;

  function measure(el) {
    const r = el.getBoundingClientRect(), s = getComputedStyle(el);
    return {
      x:r.x, y:r.y, width:r.width, height:r.height, text:el.textContent.trim(),
      visible:s.visibility === 'visible' && s.display !== 'none',
      color:s.color, background:s.background, backdrop_filter:s.backdropFilter,
      border:s.border, radius:s.borderRadius, shadow:s.boxShadow, text_shadow:s.textShadow,
      padding:s.padding, gap:s.gap, font:s.fontFamily, font_size:s.fontSize,
      weight:s.fontWeight, line_height:s.lineHeight, letter_spacing:s.letterSpacing,
      opacity:s.opacity, margin_top:s.marginTop,
    };
  }

  const selectors = {
    panel:'#astra-spotlight-modal', form:'.astsp-form', field:'.astsp-field',
    search_icon:'.astsp-glass-icon', close:'.astsp-close', results:'.astsp-result-area',
    list:'#astra-spotlight-results', no_results:'.astsp-empty',
  };
  const rects = Object.fromEntries(Object.entries(selectors).map(([k,s]) => [k,measure(document.querySelector(s))]));
  rects.field.placeholder = field.placeholder;
  rects.field.placeholder_color = getComputedStyle(field,'::placeholder').color;
  const rows = [...results.querySelectorAll('.astsp-row')].map(row => ({
    row:measure(row), icon:measure(row.querySelector('.astsp-row-icon')),
    title:measure(row.querySelector('strong')), subtitle:measure(row.querySelector('small')),
    enter:measure(row.querySelector('.astsp-enter')),
    selected:row.getAttribute('aria-selected') === 'true',
  }));
  return {
    rects, rows, focused:document.activeElement === field, results_visible:openResults,
    form_lens:checkLens(form), results_lens:openResults && checkLens(results),
  };
})()"""


def capture(args):
    size = args.width * args.scale, args.height * args.scale
    backdrop = args.backdrop.read_bytes()
    if png_size(backdrop) != size:
        raise ValueError(f"--backdrop must be {size[0]}×{size[1]} physical pixels")
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-v41-spotlight-") as temp:
        stage = Path(temp)
        html = stage / "reference.html"
        source = fixture(args.source.read_text(encoding="utf-8"), args.theme, args.width, args.height)
        before, close, after = source.rpartition("</body>")
        # Hold a stable caret-blink frame, not a different font or focus state.
        html.write_text(
            before + "<style>#astra-spotlight-modal .astsp-field{caret-color:transparent!important}</style>"
            + close + after, encoding="utf-8",
        )
        (stage / "backdrop.png").write_bytes(backdrop)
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
                    "Emulation.setDeviceMetricsOverride", width=args.width, height=args.height,
                    deviceScaleFactor=args.scale, mobile=False,
                )
                browser.request(
                    "Emulation.setEmulatedMedia",
                    features=[{"name": "prefers-reduced-motion", "value": "reduce"}],
                )
                browser.request("Page.navigate", url=html.as_uri())
                wait_for(
                    browser, "document.readyState === 'complete' && !!window.astraSpotlight",
                    "V41 Spotlight initialization",
                )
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
                    (args.out / name).write_bytes(raw)

                screenshot("reference-base.png")
                for event in ("rawKeyDown", "keyUp"):
                    browser.request(
                        "Input.dispatchKeyEvent", type=event, code="Space", key=" ",
                        windowsVirtualKeyCode=32, nativeVirtualKeyCode=32, modifiers=2,
                    )
                empty = wait_for(browser, LAYOUT.replace("__QUERY__", '""'), "opened empty Spotlight lens")
                screenshot("reference-empty.png")
                browser.request("Input.insertText", text=args.query)
                populated = wait_for(
                    browser, LAYOUT.replace("__QUERY__", json.dumps(args.query)),
                    "populated Spotlight lenses",
                )
                if not populated["rows"]:
                    raise RuntimeError(f"No V41 results for query {args.query!r}")
                screenshot("reference-populated.png")
                (args.out / "reference.json").write_text(json.dumps({
                    "source": str(args.source), "logical_size": [args.width, args.height],
                    "physical_size": size, "scale": args.scale, "dpr": dpr,
                    "theme": args.theme, "query": args.query, "caret_hidden": True,
                    "empty": empty, "populated": populated,
                }, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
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
    parser.add_argument("--query", default="фай")
    args = parser.parse_args()
    if not (1 <= args.width <= 4096 and 1 <= args.height <= 4096):
        parser.error("logical width and height must be in 1–4096")
    if not args.query.strip():
        parser.error("--query must be nonempty")
    capture(args)


if __name__ == "__main__":
    main()
