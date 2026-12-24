#!/usr/bin/env bash
# Launches a disposable notification bus and an ordinary nested Veyra window.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
for arg in "$@"; do
    case "$arg" in
        --open-files|--check) ;;
        *) echo 'Usage: bash scripts/demo-notifications.sh [--open-files] [--check]' >&2; exit 2 ;;
    esac
done
[[ -x /usr/bin/dbus-daemon ]] || { echo 'This demo requires the Arch dbus package.' >&2; exit 1; }

work=$(mktemp -d /tmp/veyra-notify.XXXXXX)
chmod 700 "$work"
server_pid=""
demo_pid=""
cleanup() {
    local pid
    for pid in "$demo_pid" "$server_pid"; do
        if [[ -n "$pid" ]]; then
            kill -TERM "$pid" 2>/dev/null || true
            wait "$pid" 2>/dev/null || true
        fi
    done
    rm -f -- "$work/bus" "$work/bus.conf" "$work/bus.log"
    rmdir -- "$work"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# No service directories, no activation environment, no host/session bus lookup.
address="unix:path=$work/bus"
cat > "$work/bus.conf" <<XML
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>$address</listen>
  <auth>EXTERNAL</auth>
  <limit name="max_message_size">65536</limit>
  <limit name="max_message_unix_fds">0</limit>
  <limit name="max_incoming_bytes">262144</limit>
  <limit name="max_outgoing_bytes">524288</limit>
  <policy context="default">
    <allow own="org.freedesktop.Notifications"/>
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
  </policy>
</busconfig>
XML
# An explicit listen address is also checked by the Rust service against the
# actual socket peer's command line, before registering or requesting a name.
env -u DBUS_SESSION_BUS_ADDRESS /usr/bin/dbus-daemon \
    --config-file="$work/bus.conf" --nofork --nopidfile --address="$address" \
    >"$work/bus.log" 2>&1 &
server_pid=$!
for ((i=0; i<60; i++)); do
    if [[ -S "$work/bus" ]]; then break; fi
    if ! kill -0 "$server_pid" 2>/dev/null; then break; fi
    sleep .05
done
if [[ ! -S "$work/bus" ]]; then
    cat -- "$work/bus.log" >&2
    echo 'Could not start the isolated Veyra notification bus.' >&2
    exit 1
fi
printf 'VEYRA_NOTIFICATION_DEMO_ADDRESS=%s\n' "$address"
env VEYRA_NOTIFICATIONS=isolated VEYRA_NOTIFICATION_BUS_DIR="$work" \
    DBUS_SESSION_BUS_ADDRESS="$address" \
    bash scripts/demo-nested.sh --desktop "$@" &
demo_pid=$!
status=0
wait "$demo_pid" || status=$?
demo_pid=""
exit "$status"
