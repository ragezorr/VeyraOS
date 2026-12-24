# Nested desktop workload: five windows

This benchmark exercises a real debug compositor and its actual Files, Notes and
Settings from the same binary directory. It also maps two disposable independent
Wayland applications via their pinned private catalogue entries, verifies the actual
launched process/executable and matches the mapped Dock events. The optional
`--unmanaged` scenario launches the two peers directly instead. It does not launch a user's installed applications or touch
their desktop, D-Bus, display settings, or real notes. The only optional external
input is a strictly read-only Colloid artwork directory.

Run from the project root with no concurrent builds, screen captures, or GPU
tests. For before/after comparisons, run serially on the same machine with identical
build flags, log level, artwork, logical output, Mesa driver and theme. Collect
one result per scale **and retain maxima and sample counts**; do not infer monitor
FPS from an offscreen software renderer.

```sh
# Set BIN to the directory containing all four matching veyra-* executables.
# Use an empty private output directory and the accepted, immutable artwork.
umask 077
OUT=$(mktemp -d)
for s in 1 2; do
    env VEYRA_TEST_XVFB=1 xvfb-run -a -s "-screen 0 $((800*s))x$((500*s))x24 -nolisten tcp" \
        python3 -B tests/desktop_workload_perf.py --scale "$s" --bin-dir "$BIN" \
        --out "$OUT/${s}x" --colloid "$PACK"
done
# Compare only like for like, separately for each scale:
python3 -B tests/desktop_workload_compare.py "$OLD/1x/metrics.json" "$NEW/1x/metrics.json"
```

## What is measured

* Both runs use an 800×500 **logical** desktop; native physical output is 800×500
  or 1600×1000. The program forces Mesa llvmpipe; this is a software pipeline,
  regardless of the shell's “glass gpu active” status for its GL shader.
* Selected native process launches and each of five mapped surfaces must be
  acknowledged. Colloid selection for all three built-ins is verified when
  enabled. D-Bus uses nonexistent private addresses; Settings uses synthetic
  data. The application switcher is opened with real XTest input, not a mock.
* After startup and a warm hover sweep: 4 seconds parked; three 2.4-second
  sinusoidal Dock sweeps (input every ~8 ms), 0.85 s parked between sweeps.
  Report actual presented-frame **start intervals** as emitted by the compositor
  and completed submits, not input events. Exclude only the first interval of
  each sweep because it spans the parked period. Slow stalls are not filtered out.
  The trace's “draw” value includes pre-submit work outside the timed shell
  update; “submit” includes returning from the backend. These are not GPU timers.
* CPU: Linux utime+stime deltas for the six observed processes, 100% = one core;
  Xvfb, sampler and unrelated processes are excluded. At 100 Hz, a 4 s sample
  resolves 0.25% of one core per process; a measured zero means no charged tick,
  not zero wakeups or permanent zero consumption. Clock/minute refresh can add a
  legitimate frame; zero idle frames is **not** a universal pass condition.
* Memory: resident size (RSS) and proportional share of resident memory (PSS),
  /proc/PID/smaps_rollup after warm-up and after sweeps; summed RSS double-counts
  shared pages. The already running user compositor is never disturbed and can
  legitimately share pages with the old binary; therefore PSS/RSS differences
  between versions alone are **not** a private-allocation regression. Record
  Private_Dirty as a second reading and repeat under stable conditions. For cache, the only reported observed bytes are private XDG disk
  files, including driver entries. These are not estimates of in-memory icon
  allocations. An unchanged short-term Private_Dirty set is not a leak test.
* Responsiveness: XTest Alt+Tab to first changed pixels in a fixed 20×14 logical
  center patch, with independent switcher-open/close checks. Nine samples; p95
  by nearest rank equals the maximum with n=9. This measures input+composition+
  X11/readback polling in this run, **not** input-to-photon on a physical monitor.
* Startup: elapsed process launch to compositor's first ready message in a clean
  private XDG cache. The ready message follows a successful submit; it is not an
  estimate of physical presentation. Winit's initial size (1000×670 logical)
  is resized after the first frame; report initial and steady dimensions separately.

## Interpretation

At 2×, full-target rendering can dominate the interval even if shell updates are
short. The default nested compositor uses the whole physical target as damage.
Do **not** simply substitute the Dock's bounds: previous framebuffer contents
are not guaranteed; a moving tooltip, refracted backdrop and newly exposed or
overlapping surfaces also require invalidation. A candidate fast path must track
buffer age, accumulate prior dirty regions, expand for blur/old and new bounds,
and fall back to full output if age is zero/unknown, on resize or scene changes.
Validate against full frame visual output on contrasting backgrounds, in both
themes and scales, across idle, input, overlap, live clients and transitions.

## Opt-in adaptive redraw

`VEYRA_PARTIAL_REDRAW=off` or an unset/unknown value selects full rendering.
`on` is the previous, explicitly enabled **correctness-gated** path: it can
repair a verified Dock, window move/resize, or animation from a real retained
back buffer. `auto` uses the **same GLES pass, scissor, artwork and optical
sampling**, with an additional cost gate. It cannot make an invalid candidate
eligible. All modes stay within a nested window; these switches do not start
a system session or change display settings.

The initial cost gate uses **physical** output pixels, not the desktop scale
label, GPU model, or an individual frame's measured duration. The starting
limits are based on the [five-window interaction measurements](benchmarks/2026-12-23-window-damage/README.md);
the limits themselves are not proof of acceleration elsewhere.

| Certified kind | Output below 1,000,000 px | Output at least 1,000,000 px |
|---|---:|---:|
| Dock hover/tooltip | at most 20% | at most 20% |
| Window move, minimize, animated resize or mixed Scale animations | at most 60% | at most 42% |
| One actual Scale restore | at most 60% | at most 52% |
| Client resize | at most 60% | at most 48% |

The initial 40% limit rejected every 2× resize in the [first adaptive
comparison](benchmarks/2026-12-23-adaptive-windows/README.md). The revised
resize and single-restore limits target those measured footprints; they do
not relax certification. The restore vote comes from the one actual restore
transition, not merely a growing window. A minimize, an animated maximize
or two simultaneous transitions still use the previous animation limit.
The adaptive trace labels this cost candidate `window-restore`; the actual
successful journal/submit path remains `window-animation`.

In every case the chosen rectangle must save at least 65,536 physical pixels.
Thresholds are inclusive. `auto` additionally declines scenes over 24 render
elements (including live thumbnails) and an undefined age or an age outside
1–3. Even ages 1–3 still require enough valid journal history. The older
`on` mode retains its original independent eight-entry history limit. The
new checks are deliberately conservative, not a general cost model.

The **candidate area** includes the previous and current physical extent,
any required previous-frame history and the Dock's source/overlay rectangle
if the live glass might be affected. If a cheap geometric lower bound already
exceeds the limit, `auto` skips the detailed snapshots and uses the normal
full pass. This is a negative test only. With no certificate, record that frame
as fully damaged; a following frame may need to reseed before partial redraw.
When an already certified region loses just the final cost vote, the submit
is full but the journal still records the smaller, proven *semantic* change.
This avoids unnecessarily invalidating subsequently rotated buffers. With a
stable Dock underlay, `auto` compares the original render-element properties
in place instead of cloning them each animation frame.

Every host invalidation, mode/scale/theme change, client popup lifecycle
change, uncertain content/stack transition or unknown optical dependency
takes the full path. Existing scene eligibility and fallback rules still
apply. In particular the cost gate never reduces blur quality, clips away
shadow extents, or reads an already drawn Dock as its own backdrop.

For diagnosis set `VEYRA_PERF_TRACE=1`. The post-submit `desktop damage`
line includes `mode`, actual `path`, `fallback`, `draw_px`, `submit_px`,
`output_px`, and `age`. For auto, `policy` distinguishes `accept`, `area`,
`complex`, `age`, or `uncertified`. `candidate_kind`, `candidate_px`, and
`candidate_scope` distinguish a cheap `lower` estimate from a `certified`
rectangle or `none`; **these are not pixels actually painted**. In an early
veto the age query may be skipped (`age=none`). `plan_us` times CPU-side frame
selection, including EGL age query when performed; it is **not** total frame
time, GPU time or input latency. `on` and `off` report a forced choice. Run
performance work without per-element text diagnostics (`VEYRA_WINDOW_POSE_TRACE=0`).
Always compare full/on/auto on the same binary/driver and report CPU, GPU,
response latency, and actual selected paths separately; a smaller damaged
area or higher acceptance rate is not an outcome metric by itself.


## Native window performance follow-up (2026-12-24)

See [the measured Veyra performance comparison](performance-final-20261224.md).
The default full renderer is unchanged; the new bounded shared glyph cache,
pixel transport, linear Notes wrapping and deadline pacing address client CPU
and timer overhead. The private headless hardware runner supports
`--presented-probes` for the full window workload as well as narrow retest.
Pass the optional workload flag `--presented-motion-samples` for a separate
consecutive-content-frame comparison during deterministic drags and resizes.
These sampled framebuffer transitions are not physical KMS/scanout times.
Run `tests/native_perf_pixel_gate.py` on authenticated Xvfb to compare matching
native binary folders (Files, Notes, Settings; both themes and scales).
