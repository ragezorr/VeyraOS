# Live native sliders

Settings and Control Center use one compositor-owned physical gesture lease.
The press starts at the actual pointer value, updates carry only the exact
leased audio/brightness kind and latest integer value, and release provides
the final requested value. The private Settings socket is versioned,
sequence-ordered and authenticated; a begin must match the **presented**
generation, endpoint capability and focused page. Continuing updates refer
to that single owner's lease rather than invalidating it when authoritative
readback increments a generation. No radio, mute, device selection or other
action can enter this protocol.

One worker handles all controls. There is precisely one coalescing mailbox,
not a pointer-event queue: latest value replaces the previous desired value,
only one setter is in flight, with at least 40ms between starts. Stationary
gestures don't repeat setters and time out after 30s inactivity. Release is
not a second redundant setter when its value is already confirmed. Actual
readback is published after each successful targeted write. Full catalogs
are reread at the terminal boundary (not on every motion), checking target
identity and actual observed result before the terminal acknowledgment.

The same verified PipeWire default node, daemon/socket and private identity
are checked immediately before each numeric volume setter; brightness uses
the same actual panel/inode/max value and exact active local logind session,
5% floor and confirmed hardware quantization. Endpoint/panel/session changes,
capability revocation, focus/route loss, resize, popup closure and stale
leases prevent undispatched writes. Cancellation never rolls back accepted
changes; an OS method already dispatched may complete and is reread.
On failure no retry or optimistic claim is made.

Speaker slider behavior is based on released macOS 27.3 pointer evidence:
setting zero mutes, an explicit move away from confirmed zero unmutes.
A manually muted speaker at a positive level remains muted on positive
adjustment (its alternative pointer behavior was not verified). Mic gain
never implicitly unmutes, and neither do polling, focus, endpoint selection
or the previous one-shot volume API.

The thumb/fill follows a *local provisional* pointer immediately; actual
hardware values remain independent and are replaced only by verified
readback. In Control Center the existing 4px rail/endpoints stay unchanged;
the 18×14 pill appears when hovering the whole Display/Sound tile, fades
over ~300ms, and is fully visible while dragged. It disappears at rest
outside the tile; no idle animation timer. Reduced motion is immediate.

Native getters were timed read-only, and setter/gesture tests use the
explicit isolated synthetic fixture. No real user audio, microphone,
brightness, network or other system setting was changed in implementation
or QA. Opt-in modes and previous one-shot network/device controls are retained.
