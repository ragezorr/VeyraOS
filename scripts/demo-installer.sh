#!/usr/bin/env bash
# Launch an isolated native installer preview. No real disk operations.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
theme="${1:-light}"
[[ "$theme" == light || "$theme" == dark ]] || { echo 'Usage: demo-installer.sh [light|dark]' >&2; exit 2; }
for exe in veyra-compositor veyra-installer;do [[ -x "target/debug/$exe" ]] || { echo "Build $exe first" >&2;exit 1;};done
# Resolve the already connected host socket before giving Veyra a private runtime.
host_display="${WAYLAND_DISPLAY:-}"
if [[ -n "$host_display" && "$host_display" != /* ]];then host_display="${XDG_RUNTIME_DIR:?}/$host_display";fi
if [[ -n "$host_display" ]];then [[ -S "$host_display" ]] || exit 1;fi
stage=$(mktemp -d /tmp/veyra-installer-demo.XXXXXX)
comp='';app=''
cleanup(){
  for pid in "$comp";do [[ -z "$pid" ]] || kill -TERM "$pid" 2>/dev/null || true;done
  wait 2>/dev/null || true
  # This directory was created exclusively for this launch; never touch user data.
  [[ "$stage" == /tmp/veyra-installer-demo.* && -d "$stage" && ! -L "$stage" ]] && rm -rf -- "$stage"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
mkdir -m 700 "$stage"/{runtime,home,config,data,cache}
printf '%s\n' "$theme" > "$stage/appearance"
envvars=(HOME="$stage/home" XDG_RUNTIME_DIR="$stage/runtime" XDG_CONFIG_HOME="$stage/config" XDG_DATA_HOME="$stage/data" XDG_CACHE_HOME="$stage/cache" TMPDIR="$stage" VEYRA_SYSTEM_CONTROLS=readonly VEYRA_SESSION_THEME_FILE="$stage/appearance" VEYRA_SYSTEM_THEME="$theme" VEYRA_DESKTOP_TRACE=1 DBUS_SESSION_BUS_ADDRESS="unix:path=$stage/no-bus" DBUS_SYSTEM_BUS_ADDRESS="unix:path=$stage/no-system-bus")
if [[ -n "$host_display" ]];then envvars+=(WAYLAND_DISPLAY="$host_display");fi
pack="$HOME/.local/share/veyra/icon-themes/colloid-ceac6608"
if [[ -d "$pack" && -O "$pack" ]];then envvars+=(VEYRA_COLLOID_ICON_THEME="$pack");fi
env -u WAYLAND_SOCKET -u WAYLAND_DEBUG -u VEYRA_TEST_XVFB -u VEYRA_CAPTURE_SIZE -u VEYRA_CAPTURE_OPEN "${envvars[@]}" "$PWD/target/debug/veyra-compositor" --desktop --open-installer >"$stage/compositor.log" 2>&1 & comp=$!
socket=''
for i in $(seq 1 120);do
 socket=$(sed -n 's/^VEYRA_WAYLAND_DISPLAY=//p' "$stage/compositor.log" | head -1)
 if [[ -n "$socket" && -S "$socket" ]] && grep -q 'desktop frame ready' "$stage/compositor.log";then break;fi
 kill -0 "$comp" 2>/dev/null || { cat "$stage/compositor.log";exit 1; }
 sleep .1
done
[[ "$socket" == "$stage/runtime/"* && -S "$socket" ]] || { echo "No private compositor socket";exit 1; }
# The compositor's authenticated child is the only registered installer.
# Use the trace receipt for the exact process; it is not launched a second time.
for i in $(seq 1 180);do
 app=$(sed -n 's/^installer registered pid=\([0-9]*\) start=.*/\1/p' "$stage/compositor.log"|head -1)
 if [[ -n "$app" ]] && grep -q 'installer step=Splash' "$stage/compositor.log" && grep -q 'dock external mapped id=local.veyra.Installer' "$stage/compositor.log";then
   echo "Veyra Installer running: compositor=$comp installer=$app"
   break
 fi
 kill -0 "$comp" 2>/dev/null || { cat "$stage/compositor.log";exit 1; }
 sleep .1
done
[[ -n "$app" ]] && grep -q 'dock external mapped id=local.veyra.Installer' "$stage/compositor.log" || { cat "$stage/compositor.log";exit 1; }
# App exit is reaped by Veyra; the live desktop stays open. Closing the
# nested compositor terminates the private preview. No signal to a stale PID.
app=''
wait "$comp"
comp=''
