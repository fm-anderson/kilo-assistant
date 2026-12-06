#!/bin/bash
set -euo pipefail
umask 077

case "$#:$*" in
    0:) ;;
    1:--help|1:-h)
        echo "Usage: sudo bash deploy/backup.sh"
        echo "Create a consistent snapshot; resume services only if previously running."
        exit 0
        ;;
    *) echo "Usage: sudo bash deploy/backup.sh" >&2; exit 2 ;;
esac

if [[ $EUID -ne 0 ]]; then
    echo "Run this script as root." >&2
    exit 1
fi

BACKUP_DIR=/var/backups/kilo/snapshots
STAMP=$(date -u +%Y%m%dT%H%M%SZ)
ARCHIVE="$BACKUP_DIR/kilo-$STAMP.tar.gz"
NAME=$(basename "$ARCHIVE")

install -d -o root -g root -m 0700 "$BACKUP_DIR"

exec 9>"$BACKUP_DIR/.backup.lock"
flock -n 9 || {
    echo "Another backup is running." >&2
    exit 1
}

if [[ -e "$ARCHIVE" || -e "$ARCHIVE.sha256" ]]; then
    echo "Snapshot already exists: $ARCHIVE" >&2
    exit 1
fi

WORK=$(mktemp -d "$BACKUP_DIR/.snapshot.XXXXXX")
RESTORE_SERVICES=0

cleanup() {
    local result=$?
    trap - EXIT
    trap '' INT TERM

    if [[ $RESTORE_SERVICES -eq 1 ]]; then
        echo "Restoring previously running services..."
        if ! systemctl start kilo-signal.service ||
           ! systemctl start kilo.service; then
            echo "Service recovery failed. Check both KILO services." >&2
            result=1
        fi
    fi

    rm -rf -- "$WORK" || result=1
    exit "$result"
}

trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

WAS_RUNNING=0
if systemctl is-active --quiet kilo.service &&
   systemctl is-active --quiet kilo-signal.service; then
    WAS_RUNNING=1
elif [[ $(systemctl is-active kilo.service) == inactive ]] &&
     [[ $(systemctl is-active kilo-signal.service) == inactive ]]; then
    WAS_RUNNING=0
else
    echo "Unexpected service state. Aborting backup." >&2
    exit 1
fi

for path in \
    /opt/kilo \
    /var/lib/kilo \
    /var/lib/kilo-signal \
    /etc/systemd/system/kilo.service \
    /etc/systemd/system/kilo-signal.service
do
    [[ -e "$path" ]] || {
        echo "Missing required path: $path" >&2
        exit 1
    }
done

{
    echo "KILO portable snapshot"
    echo "Backup format: 1"
    echo "Created: $(date -u -Iseconds)"
    echo "Architecture: $(uname -m)"
    echo "Kernel: $(uname -r)"

    echo
    echo "Application version:"
    sudo -u kilo sh -c \
        'cd /opt/kilo && ./kilo-assistant --version'

    echo
    echo "Signal CLI version:"
    /usr/local/bin/signal-cli --version

    echo
    echo "Application executable SHA-256:"
    sha256sum /opt/kilo/kilo-assistant

    echo
    echo "Operating system:"
    cat /etc/os-release
} > "$WORK/manifest.txt"

echo "Stopping services for consistent backup..."
RESTORE_SERVICES=$WAS_RUNNING
systemctl stop kilo.service
systemctl stop kilo-signal.service

[[ $(systemctl is-active kilo.service) == inactive ]]
[[ $(systemctl is-active kilo-signal.service) == inactive ]]

echo "Creating snapshot..."

tar -czf "$WORK/$NAME" \
    -C "$WORK" manifest.txt \
    -C / \
    opt/kilo \
    var/lib/kilo \
    var/lib/kilo-signal \
    etc/systemd/system/kilo.service \
    etc/systemd/system/kilo-signal.service

# Normal backups only need the services stopped during archive creation.
if [[ $RESTORE_SERVICES -eq 1 ]]; then
    echo "Restoring services..."
    systemctl start kilo-signal.service
    systemctl start kilo.service
    RESTORE_SERVICES=0
fi

echo "Verifying snapshot..."

gzip -t "$WORK/$NAME"
tar -tzf "$WORK/$NAME" > /dev/null

(
    cd "$WORK"
    sha256sum "$NAME" > "$NAME.sha256"
    sha256sum -c "$NAME.sha256"
)

chmod 0600 "$WORK/$NAME" "$WORK/$NAME.sha256"
mv "$WORK/$NAME" "$ARCHIVE"
mv "$WORK/$NAME.sha256" "$ARCHIVE.sha256"

echo
echo "Backup completed successfully."
ls -lh "$ARCHIVE" "$ARCHIVE.sha256"
