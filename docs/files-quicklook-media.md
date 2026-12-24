# Quick Look: verified PDF pages and video with timeline/audio

Files uses real contents of the selected observed local file. PDF/video
helpers run in the existing isolated sandbox. There is no network, document
URL, playlist, external resource lookup, shell command from a filename,
arbitrary helper search, or substitute generated content.

## PDF

- Actual page one initially; pointer Previous/Next and PgUp/PgDn navigate
  adjacent pages up to 512. A bounded 32px next-page probe confirms the
  availability conservatively. Page count and zoom/full-screen have not been
  implemented: the approved local Poppler pack has pdftoppm but not pdfinfo;
  no unverified executable or package is installed.
- Raster maximum dimension 1024. Thumbnail and prior image/text/ZIP paths
  remain bounded and retain existing behavior.

## Video

- MP4/MOV/M4V and MKV/WebM, allowlisted self-contained codecs, maximum file
  size 256 MiB. PDF cap remains 32 MiB.
- A bounded ffprobe subprocess obtains the container duration, first real
  video stream's average frame rate, and presence of an audio track. Strict
  compact output parsing accepts only expected numeric/stream fields, up to
  a 24-hour seek-start limit. Duration can be unknown for malformed or
  unsupported containers; the timeline then stays disabled rather than
  inventing a duration.
- Real duration bar shows current/end time; click or drag the thumb to seek
  to a millisecond timestamp (drag commits once on release). Left/Right or
  PgUp/PgDn step 5 seconds; Home/End go to timeline boundaries. End seeks
  within the last representable frame interval instead of after EOF.
- Play/Pause is the visible control or K. M/visible speaker toggles mute.
  The selected video is not audible while merely previewing a poster frame.
  When actively playing and unmuted, actual PCM from the selected local
  file's first audio stream is resampled to signed 16-bit little-endian
  stereo at 48 kHz. No music or other sound is created by this feature.
- Native motion samples real frames at the source average frame rate rounded
  to a practical integer, minimum 8 and maximum 24 FPS. Low-rate inputs
  repeat actual decoded frames (no interpolation); higher rates are reduced.
  Variable-frame-rate/exact fractional-rate playback is not implemented.
- Motion uses small independent isolated segments: 2 seconds at 8 FPS, or
  1 second above 8 FPS, max 24 frames, 480px side. Each checked segment
  carries its timestamp, next position and an optional same-source PCM
  buffer. The UI schedules by monotonic clock, queues at most 36 frames
  and one segment request in flight. If late, frames and corresponding
  PCM chunks are dropped together or playback waits for next decode.

## Safety and performance

- Input uses the existing observed Directory + Source identity and exact
  file stamp at open, after rendering, after probes/audio extraction and
  before publishing. The input is one read-only pinned inode, never a path
  reinterpreted by FFmpeg/Poppler. Symlinks/substituted entries/special
  files are rejected. Segments and audio are never stored or written back.
- All helpers share the existing read-only bubblewrap namespace, no network,
  fixed demuxers, codec whitelist, no external references, 2.4 s wall/2 CPU
  seconds, bounded allocation/pixels, and cancellation. Metadata stdout is
  max 16 KiB, single image stdout under 3.15 MiB, motion stdout max
  16,613,376 bytes (24 * (480*480*3 + 1024)). Each frame header/payload and
  complete sequence are checked; partial/extra/inconsistent frames fail.
  Actual PCM output is at most 384,000 bytes per 2 seconds, frame-aligned.
- Audio service is outside the media sandbox and receives only the checked
  raw bytes through a fixed trusted local paplay/pacat helper. It connects
  only to the same-UID verified /run/user/UID/pulse/native local socket, no
  inherited remote server, filename, command, device selection, volume
  changes or host configuration. PCM writes are nonblocking and time-bounded;
  queue at most two chunks of 125 ms each. Slow/unavailable output falls
  back to silent video (UI marks sound unavailable); no unbounded audio
  backlog. A/V timing uses short chunks and monotonic frame presentation,
  not a hardware-synchronised clock; exact lip sync is not claimed.
- Pause freezes the actual frame; resume starts from its displayed ms.
  EOF retains the final actual frame; Play restarts at zero. Closing,
  seeking, switching preview, muting or losing focus cancels stale work
  and drops/terminates the local audio helper. Old generations cannot publish.
- Isolated Xvfb tests never open the real audio server, even without the
  explicit test flag: live sound requires the real same-UID runtime path.
  The test sink accepts only bounded checked PCM and does not emit sound.

## Verified tests

Direct sandbox checks on disposable local synthetic frames:
- PDF pages 1/2 produced actual distinct 1024x683 rasters; page 3 absent.
- Video frame seeks and initial 8 FPS motion segments decoded actual
  distinct frames; EOF and malformed/oversize outputs rejected.
- 3-second 24fps MP4 with a literal silent AAC track reported exact 3000ms,
  24fps, audio present. At 1250ms, decoded 24 actual frames and exactly
  192,000 zero PCM bytes (one second, stereo 48kHz). No audio was played
  on the real host.
- Parser tests cover truncated/surplus/inconsistent frames, dimensions,
  count, invalid or excessive metadata values and bounded PCM submission.

Native final UI tests on private Xvfb, both light and dark themes:
`tests/quicklook_timeline_smoke.py` verified real 6000ms duration, exact 3s
midpoint click, drag commit once at ~1.25s, actual 24fps colored video
frames, checked silent PCM, mute suppressing further PCM, pause/resume,
Home/End actual boundary frames, Escape and unchanged fixture contents.
Captures and traces: `target/finder-final-timeline/{light,dark}`.

Run:
```
xvfb-run -a -s '-screen 0 1000x670x24' \
  env VEYRA_TEST_XVFB=1 python3 tests/quicklook_timeline_smoke.py
```

Prior native scripts also cover multiple PDF pages/seek/stale inode
(`quicklook_media_smoke.py`) and changing frames/pause/EOF/cancel
(`quicklook_motion_smoke.py`). Physical speakers and hardware-synchronised
A/V latency are not verified by these tests. This is a native bounded Quick
Look preview, not a complete general-purpose player or macOS parity claim.
