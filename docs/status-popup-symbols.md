# Status popup symbols and truthful Control Center state

The existing menubar artwork remains the approved reference. The Wi-Fi
badge in its status popup now uses the canonical shared SVG master with
the same previous 14×10.7 logical projection, white ink and blue badge.
Automated raster comparison with the existing native helper found only
small antialias/compositing rounding: relative summed red-channel error
0.177% at 1× and 0.055% at 2×, confined to the glyph. Both theme materials,
layout and status handling remain unchanged.

The Battery status popup intentionally keeps the existing shared menubar
dynamic battery geometry: actual fill percent and the charging bolt's
isolated cutout. A generic outline-only category battery would discard
that information. Tests at both themes and 1×/2× verify the charging
difference is confined to the glyph and never erases the underlying
translucent popup coat.

Control Center may display only the actual verified active Wi-Fi row from
the existing compositor broker. The enabled/connected state and opaque
current key must match that active row, and the current radio refresh must
have completed. Labels are bounded and sanitized; the renderer elides
the text, never logs the network name, and falls back to real status when
it is unavailable. No extra scans, commands or permissions are added.

A failure shown in Control Center belongs to the initiating popup session.
The genuine error stays visible for that session until a successful
outcome for the same control; an unrelated Settings operation or completion
from a previously closed popup cannot leave a misleading error in a new
one. The worker's actual error/readback and Settings acknowledgment are
unchanged. The speaker mute state is authoritative readback, never inferred
from a provisional slider position.

A future expanded Sound selector should present the real verified output
catalog and current selected endpoint, and use the existing exact
OutputDevice action guarded by the presented generation and identity.
No inactive disclosure chevron, fabricated AirPlay target or dummy output
row is introduced as part of this visual change.

Private debug-only Xvfb visual fixtures: `VEYRA_CAPTURE_OPEN=wifi` uses a synthetic QA Network; `battery-charging` uses synthetic 74% charging, and `battery` synthetic discharging. The existing capture gate disables host power/network monitors; production never uses these fixture values.
