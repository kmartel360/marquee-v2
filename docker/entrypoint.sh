#!/bin/sh
set -eu

PUID="${PUID:-1000}"
PGID="${PGID:-1000}"
UMASK="${UMASK:-022}"
CONFIG_DIR="${CONFIG_DIR:-/config}"

case "$PUID" in
    ''|*[!0-9]*) echo "Invalid PUID: $PUID (expected non-negative integer)" >&2; exit 1 ;;
esac
case "$PGID" in
    ''|*[!0-9]*) echo "Invalid PGID: $PGID (expected non-negative integer)" >&2; exit 1 ;;
esac

umask "$UMASK"
mkdir -p "$CONFIG_DIR"

# If running as root, adjust marquee user/group to match PUID/PGID and drop privileges.
if [ "$(id -u)" = "0" ]; then
    if [ "$(id -g marquee)" != "$PGID" ]; then
        groupmod -o -g "$PGID" marquee
    fi
    if [ "$(id -u marquee)" != "$PUID" ]; then
        usermod -o -u "$PUID" marquee
    fi

    chown -R "$PUID:$PGID" "$CONFIG_DIR"
    exec gosu marquee:marquee /usr/local/bin/marquee "$@"
fi

exec /usr/local/bin/marquee "$@"
