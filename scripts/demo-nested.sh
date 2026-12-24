#!/usr/bin/env bash
# Development-only launcher: does not install, change, or replace the host session.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
exe="$PWD/target/debug/veyra-compositor"
[[ -x "$exe" ]] || { echo 'Build veyra-compositor first (see README.md).' >&2; exit 1; }
check=0
settings=0
notes=0
desktop=0
open_files=0
open_settings=0
for arg in "$@"; do
    case "$arg" in
        --check) check=1 ;;
        --settings) settings=1 ;;
        --notes) notes=1 ;;
        --desktop) desktop=1 ;;
        --open-files) open_files=1 ;;
        --open-settings) open_settings=1 ;;
        *) echo 'Usage: bash scripts/demo-nested.sh [--desktop [--open-files | --open-settings] | --settings [--notes] | --notes] [--check]' >&2; exit 2 ;;
    esac
done
if ((desktop && (settings || notes))); then
    echo 'Choose --desktop or specific app flags, not both.' >&2
    exit 2
fi
if (((open_files || open_settings) && !desktop)); then
    echo '--open-files and --open-settings require --desktop.' >&2
    exit 2
fi
if ((open_files && open_settings)); then
    echo 'Choose one startup application.' >&2
    exit 2
fi
native_apps=()
if ((settings)); then native_apps+=(veyra-settings); fi
if ((notes)); then native_apps+=(veyra-notes); fi
if ((desktop)); then native_apps=(veyra-settings veyra-notes veyra-files); fi
for app in "${native_apps[@]}"; do
    [[ -x "$PWD/target/debug/$app" ]] || { echo "Build $app first (see README.md)." >&2; exit 1; }
done
if ((!desktop && !settings && !notes)); then
    command -v zenity >/dev/null || { echo 'The optional demo needs the existing zenity program.' >&2; exit 1; }
fi
work=$(mktemp -d)
parent=""
clients=()
cleanup() {
    local pid
    for pid in "${clients[@]}"; do kill -TERM "$pid" 2>/dev/null || true; done
    if [[ -n "$parent" ]]; then kill -TERM "$parent" 2>/dev/null || true; fi
    wait 2>/dev/null || true
    rm -f -- "$work/stdout" "$work/stderr" "$work/veyra-settings.log" "$work/veyra-notes.log" "$work/appearance" "$work"/.veyra-theme-*
    if ((check && (notes || desktop))); then rm -rf -- "$work/check-data"; fi
    rmdir -- "$work"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
if ((desktop)); then
    launch_env=()
    # Interactive previews reuse the previously approved local Colloid pack.
    # Keep automated checks and explicit overrides (including "") unchanged.
    # The renderer still independently validates ownership, PNGs and keys.
    if ((!check)) && [[ ! ${VEYRA_COLLOID_ICON_THEME+x} ]]; then
        pack="${XDG_DATA_HOME:-$HOME/.local/share}/veyra/icon-themes/colloid-ceac6608"
        if [[ -d "$pack" && -O "$pack" ]]; then
            launch_env+=("VEYRA_COLLOID_ICON_THEME=$pack")
        fi
    fi
    launch_args=(--desktop)
    if ((open_files)); then launch_args+=(--open-files); fi
    if ((open_settings)); then launch_args+=(--open-settings); fi
    if ((check)); then
        mkdir -m 700 "$work/check-data"
        launch_env=("XDG_DATA_HOME=$work/check-data" "VEYRA_DESKTOP_TRACE=1")
    fi
    start_desktop() {
        # The environment capability and exact path belong only to this child.
        # A direct launch cannot request a supervisor restart.
        if ((check)); then
            env -u VEYRA_NESTED_SUPERVISOR VEYRA_SESSION_THEME_FILE="$work/appearance" "${launch_env[@]}" \
                "$exe" "${launch_args[@]}" >"$work/stdout" 2>"$work/stderr" &
        else
            env VEYRA_NESTED_SUPERVISOR=1 VEYRA_SESSION_THEME_FILE="$work/appearance" "${launch_env[@]}" \
                "$exe" "${launch_args[@]}" >"$work/stdout" 2>"$work/stderr" &
        fi
        parent=$!
    }
    start_desktop
else
    "$exe" >"$work/stdout" 2>"$work/stderr" &
    parent=$!
fi
wait_socket() {
    socket=""
    local line
    for ((i=0; i<80; i++)); do
        line=$(grep -m1 '^VEYRA_WAYLAND_DISPLAY=' "$work/stdout" || :)
        if [[ -n "$line" ]]; then socket=${line#*=}; break; fi
        if ! kill -0 "$parent" 2>/dev/null; then cat "$work/stderr" >&2; return 1; fi
        sleep .1
    done
    [[ -n "$socket" && -S "$socket" ]] || { cat "$work/stderr" >&2; return 1; }
}
wait_socket
print_logs() {
    local log
    cat "$work/stderr" >&2
    for log in "$work"/veyra-*.log; do
        if [[ -f "$log" ]]; then cat "$log" >&2; fi
    done
}
wait_mapped() {
    local expected="$1" mapped pid
    for ((i=0; i<50; i++)); do
        mapped=$(grep -c 'client surface mapped' "$work/stderr" || :)
        if ! kill -0 "$parent" 2>/dev/null; then print_logs; return 1; fi
        for pid in "${clients[@]}"; do
            if ! kill -0 "$pid" 2>/dev/null; then print_logs; return 1; fi
        done
        if ((mapped >= expected)); then return 0; fi
        sleep .1
    done
    print_logs
    echo 'Timed out waiting for Veyra clients to draw.' >&2
    return 1
}
if ((desktop)); then
    if ((check)); then
        for ((i=0; i<50; i++)); do
            if grep -qF 'desktop frame ready' "$work/stderr"; then break; fi
            if ! kill -0 "$parent" 2>/dev/null; then print_logs; exit 1; fi
            sleep .1
        done
        if ! grep -qF 'desktop frame ready' "$work/stderr"; then print_logs; exit 1; fi
    fi
    if ((check && (open_files || open_settings))); then wait_mapped 1; fi
elif ((settings || notes)); then
    for app in "${native_apps[@]}"; do
        private_data=()
        if ((check && notes)) && [[ "$app" == veyra-notes ]]; then
            mkdir -m 700 "$work/check-data"
            private_data=("XDG_DATA_HOME=$work/check-data")
        fi
        env -u WAYLAND_SOCKET -u DISPLAY WAYLAND_DISPLAY="$socket" VEYRA_SESSION_THEME_FILE="$work/appearance" "${private_data[@]}" \
          "$PWD/target/debug/$app" >"$work/$app.log" 2>&1 &
        clients+=("$!")
        wait_mapped "${#clients[@]}"
    done
else
    for letter in A B; do
        env -u WAYLAND_SOCKET WAYLAND_DISPLAY="$socket" GDK_BACKEND=wayland zenity --entry \
          --title="Veyra — окно $letter" --text="Два независимых Wayland-окна · Alt + перетаскивание" >/dev/null &
        clients+=("$!")
        sleep .25
    done
    if ((check)); then wait_mapped 2; fi
fi
if ((check)); then
    kill -TERM "$parent"
    wait "$parent"
    parent=""
    [[ ! -e "$socket" && ! -d "$(dirname -- "$socket")" ]]
    cat "$work/stderr"
    if ((desktop)); then
        echo 'PASS: nested Veyra desktop rendered and cleaned up.'
    elif ((settings || notes)); then
        echo "PASS: ${native_apps[*]} mapped in the nested session and its socket was removed on exit."
    else
        echo 'PASS: two native GTK windows mapped, nested socket cleaned on exit.'
    fi
else
    echo 'Veyra is running in its own window. Close that window to exit the demo.'
    while true; do
        result=0
        wait "$parent" || result=$?
        parent=""
        if ((desktop && result == 75)) && grep -qx 'VEYRA_NESTED_OUTCOME=restart' "$work/stdout"; then
            # The old private socket must be gone. Never restart on an
            # arbitrary error, signal, untrusted text alone, or host command.
            if [[ -e "$socket" || -d "$(dirname -- "$socket")" ]]; then
                echo 'Veyra nested restart refused: old private socket still exists.' >&2
                exit 1
            fi
            echo 'Veyra nested restart requested.' >&2
            cat "$work/stderr" >&2
            start_desktop
            wait_socket
            continue
        fi
        if ((result != 0)); then cat "$work/stderr" >&2; exit 1; fi
        break
    done
fi
