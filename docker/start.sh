#!/bin/bash
# Start a private display, the web page that shows it, and Lasercraft.
set -euo pipefail
umask 077

password="${LASERCRAFT_PASSWORD:-}"
unset LASERCRAFT_PASSWORD
if [ -n "${LASERCRAFT_PASSWORD_FILE:-}" ]; then
    password="$(<"$LASERCRAFT_PASSWORD_FILE")"
fi
# The hash reads at most 72 bytes.
length="$(printf %s "$password" | wc -c)"
if [ "$length" -lt 12 ] || [ "$length" -gt 72 ]; then
    echo "Set LASERCRAFT_PASSWORD or LASERCRAFT_PASSWORD_FILE to 12 to 72 characters." >&2
    exit 1
fi

for folder in /data /projects; do
    if ! [ -w "$folder" ]; then
        echo "$folder cannot be written: its folder must belong to user $(id -u)." >&2
        exit 1
    fi
done

export XDG_RUNTIME_DIR=/tmp/runtime
export XDG_CONFIG_HOME="$HOME/.config" XDG_DATA_HOME="$HOME/.local/share"
export XDG_STATE_HOME="$HOME/.local/state" XDG_CACHE_HOME=/tmp/cache
export XDG_CURRENT_DESKTOP=GTK DISPLAY=:1
rm -rf "$XDG_RUNTIME_DIR" /tmp/.X1-lock /tmp/.X11-unix/X1
mkdir -pm 1777 /tmp/.X11-unix
mkdir -p "$XDG_RUNTIME_DIR" "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$XDG_STATE_HOME" "$XDG_CACHE_HOME"
# File dialogs open in the projects folder.
[ -e "$XDG_CONFIG_HOME/user-dirs.dirs" ] ||
    echo 'XDG_DOCUMENTS_DIR="/projects"' >"$XDG_CONFIG_HOME/user-dirs.dirs"

# The screen has no password of its own (VNC's stops at 8 characters): it is
# only on a private socket, and the web page asks for the real one.
Xvnc :1 -rfbport -1 -rfbunixpath "$XDG_RUNTIME_DIR/vnc.sock" -rfbunixmode 0600 \
    -SecurityTypes None -AlwaysShared -nolisten tcp \
    -geometry "${LASERCRAFT_SIZE:-1600x900}" -depth 24 &
websockify --unix-listen="$XDG_RUNTIME_DIR/screen.sock" \
    --unix-target="$XDG_RUNTIME_DIR/vnc.sock" &
LASERCRAFT_HASH="$(caddy hash-password <<<"$password")" \
    LASERCRAFT_SESSION="$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')" \
    HOME=/tmp/caddy XDG_CONFIG_HOME=/tmp/caddy XDG_DATA_HOME=/tmp/caddy \
    caddy run --config /etc/lasercraft/Caddyfile &
unset password

for _ in $(seq 100); do
    [ -S /tmp/.X11-unix/X1 ] && break
    sleep 0.1
done
[ -S /tmp/.X11-unix/X1 ] || { echo "The display did not start." >&2; exit 1; }
# The browser sends characters, not keys, and the display adds those it lacks.
# The first key after a start is lost if it is one of them, so start with
# more of them; this layout has no dead keys.
setxkbmap -layout us -variant altgr-intl

eval "$(dbus-launch --sh-syntax)"
export DBUS_SESSION_BUS_ADDRESS
dbus-update-activation-environment DISPLAY XDG_CURRENT_DESKTOP XDG_RUNTIME_DIR \
    XDG_CONFIG_HOME XDG_DATA_HOME XDG_STATE_HOME XDG_CACHE_HOME HOME
openbox --config-file /etc/lasercraft/openbox.xml &
lasercraft "$@" &

# When Lasercraft or a part it needs ends, so does the container.
wait -n
