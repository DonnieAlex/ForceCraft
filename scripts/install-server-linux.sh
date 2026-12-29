#!/usr/bin/env bash
#
# Install the ForceCraft server as a systemd service on Linux.
#
# Linux x86_64 is the supported deployment target with the full platform
# artifact. This is the Linux installer shipped in the release tarball; the
# Windows server+CLI archive `forcecraft-windows-x86_64.zip` ships the separate
# PowerShell and cmd installers for Windows.
#
# This script is intended for a dedicated server host. It is idempotent for
# users, directories, binaries, and the unit file; an existing environment file
# is preserved unless --force is given. Use --dry-run to inspect every action
# without changing the host.
#
# --uninstall performs complete cleanup of what the install created: it stops
# and disables the service, removes the systemd unit, removes the firewall port
# rule when one is present, deletes the installed binary, environment file,
# installed TLS material, configuration directory and data directory, and
# removes the service user and group. --keep-state opts into retaining the
# state directories, their files and the service account for a later reinstall.
# --purge remains accepted for compatibility but is redundant. Uninstall refuses
# obviously unsafe directory roots such as /, /etc, /usr or /var/lib.
#
# Usage: scripts/install-server-linux.sh [options]
#
# Run with sudo (or as root) unless --dry-run is used.

set -euo pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd)
REPO_ROOT=$(cd -- "$SCRIPT_DIR/.." >/dev/null 2>&1 && pwd)

SERVICE_NAME=forcecraft
SERVICE_USER=forcecraft
SERVICE_GROUP=
DATA_DIR=/var/lib/forcecraft
CONFIG_DIR=/etc/forcecraft
UNIT_DIR=/etc/systemd/system
PREFIX=/usr/local
SOURCE=
PORT=1666
BIND_ADDR=127.0.0.1
SUPERUSER=admin
SSL_CERT=
SSL_KEY=
ADVERTISE_ADDR=
REPL_SECRET=
OPEN_FIREWALL=0
NO_START=0
NO_ENABLE=0
FORCE=0
DRY_RUN=0
UNINSTALL=0
PURGE=0
KEEP_STATE=0

usage() {
    cat <<'EOF'
Usage: scripts/install-server-linux.sh [options]

Install the ForceCraft server, its service account, state/config directories,
environment file, and systemd unit. Requires root unless --dry-run is used.

Options:
  --source PATH        forcecraft binary (default: target/release/forcecraft)
  --prefix PATH        installation prefix (default: /usr/local)
  --user NAME          service account (default: forcecraft)
  --group NAME         service group (default: same as --user)
  --data-dir PATH      state root (default: /var/lib/forcecraft)
  --config-dir PATH    configuration directory (default: /etc/forcecraft)
  --unit-dir PATH      systemd unit directory (default: /etc/systemd/system)
  --port PORT          TCP port (default: 1666)
  --bind ADDR          bind address (default: 127.0.0.1)
  --superuser NAME     initial super user (default: admin)
  --ssl-cert PATH      TLS certificate to install
  --ssl-key PATH       TLS private key to install
  --advertise ADDR     FORCECRAFT_ADVERTISE_ADDR value
  --repl-secret VALUE  FORCECRAFT_REPL_SECRET value
  --open-firewall      open the TCP port with firewalld or ufw
  --no-start           enable the service but do not start it now
  --no-enable          write the unit but do not enable or start it
  --force              overwrite an existing environment file
  --uninstall          stop/disable and remove the unit, firewall port, binary,
                       config/env/TLS files, data dir, service user and group
  --keep-state         with --uninstall, keep data, config/env, TLS files and
                       the service account/group for a later reinstall
  --purge              accepted for compatibility; --uninstall already removes
                       everything (only valid with --uninstall)
  --dry-run            print actions without changing the host
  -h, --help           show this help

Examples:
  sudo scripts/install-server-linux.sh --bind 0.0.0.0 --superuser admin
  sudo scripts/install-server-linux.sh --ssl-cert fullchain.pem --ssl-key privkey.pem
  scripts/install-server-linux.sh --dry-run --bind 0.0.0.0
  sudo scripts/install-server-linux.sh --uninstall
  sudo scripts/install-server-linux.sh --uninstall --keep-state
  scripts/install-server-linux.sh --dry-run --uninstall
EOF
}

die() {
    echo "install-server-linux: $*" >&2
    exit 1
}

run() {
    if ((DRY_RUN)); then
        printf '+'
        printf ' %q' "$@"
        printf '\n'
    else
        "$@"
    fi
}

write_file() {
    local path=$1 mode=$2 owner=$3 group=$4 content=$5
    if ((DRY_RUN)); then
        printf '+ write %q (mode %s, %s:%s) <<EOF\n' "$path" "$mode" "$owner" "$group"
        printf '%s\n' "$content" | sed 's/^/    /'
        printf 'EOF\n'
        return
    fi
    mkdir -p -- "$(dirname "$path")"
    printf '%s\n' "$content" >"$path"
    chown "$owner:$group" "$path"
    chmod "$mode" "$path"
}

need_value() {
    [[ $# -ge 2 && -n $2 ]] || die "$1 needs a value"
}

while (($#)); do
    case $1 in
        --source) need_value "$@"; SOURCE=$2; shift 2 ;;
        --prefix) need_value "$@"; PREFIX=$2; shift 2 ;;
        --user) need_value "$@"; SERVICE_USER=$2; shift 2 ;;
        --group) need_value "$@"; SERVICE_GROUP=$2; shift 2 ;;
        --data-dir) need_value "$@"; DATA_DIR=$2; shift 2 ;;
        --config-dir) need_value "$@"; CONFIG_DIR=$2; shift 2 ;;
        --unit-dir) need_value "$@"; UNIT_DIR=$2; shift 2 ;;
        --port) need_value "$@"; PORT=$2; shift 2 ;;
        --bind) need_value "$@"; BIND_ADDR=$2; shift 2 ;;
        --superuser) need_value "$@"; SUPERUSER=$2; shift 2 ;;
        --ssl-cert) need_value "$@"; SSL_CERT=$2; shift 2 ;;
        --ssl-key) need_value "$@"; SSL_KEY=$2; shift 2 ;;
        --advertise) need_value "$@"; ADVERTISE_ADDR=$2; shift 2 ;;
        --repl-secret) need_value "$@"; REPL_SECRET=$2; shift 2 ;;
        --open-firewall) OPEN_FIREWALL=1; shift ;;
        --no-start) NO_START=1; shift ;;
        --no-enable) NO_ENABLE=1; shift ;;
        --force) FORCE=1; shift ;;
        --uninstall) UNINSTALL=1; shift ;;
        --keep-state) KEEP_STATE=1; shift ;;
        --purge) PURGE=1; shift ;;
        --dry-run) DRY_RUN=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) die "unknown option: $1 (try --help)" ;;
    esac
done

if ((EUID != 0)) && ((!DRY_RUN)); then
    die "run as root (for example: sudo $0 ...)"
fi
if ((!DRY_RUN && !NO_ENABLE)) && ! command -v systemctl >/dev/null 2>&1; then
    die "systemctl not found; use --no-enable and install the unit manually"
fi
if ((OPEN_FIREWALL)) && ! command -v firewall-cmd >/dev/null 2>&1 && ! command -v ufw >/dev/null 2>&1; then
    die "--open-firewall requested but neither firewall-cmd nor ufw is available"
fi

if ((PURGE && !UNINSTALL)); then
    die "--purge is only valid with --uninstall"
fi
if ((KEEP_STATE && !UNINSTALL)); then
    die "--keep-state is only valid with --uninstall"
fi
if [[ -z $SERVICE_GROUP ]]; then
    SERVICE_GROUP=$SERVICE_USER
fi

# Fail closed on directory roots that must never be removed or overwritten by
# a mistyped option.
assert_safe_root() {
    local label=$1 raw=$2 canonical
    [[ $raw == /* ]] || die "$label must be an absolute path: $raw"
    [[ $raw != *$'\n'* && $raw != *$'\r'* ]] || die "$label contains a line break"
    [[ $raw != *'/..' && $raw != *'/../'* ]] || die "$label must not contain '..': $raw"
    canonical=$(realpath -m -- "$raw")
    case $canonical in
        /|/bin|/sbin|/lib|/lib64|/etc|/usr|/var|/var/lib|/home|/root|/opt|/tmp)
            die "refusing to use $label=$raw (unsafe root)" ;;
    esac
    printf '%s' "$canonical"
}

PREFIX=$(assert_safe_root '--prefix' "$PREFIX")
DATA_DIR=$(assert_safe_root '--data-dir' "$DATA_DIR")
CONFIG_DIR=$(assert_safe_root '--config-dir' "$CONFIG_DIR")
UNIT_DIR=$(assert_safe_root '--unit-dir' "$UNIT_DIR")
BIN_PATH=$PREFIX/bin/forcecraft
UNIT_PATH=$UNIT_DIR/$SERVICE_NAME.service
ENV_PATH=$CONFIG_DIR/forcecraft.env

firewall_remove_list() {
    local port=$1
    if command -v firewall-cmd >/dev/null 2>&1; then
        printf 'firewall-cmd --permanent --query-port=%s/tcp\n' "$port"
        printf 'firewall-cmd --permanent --remove-port=%s/tcp\n' "$port"
        printf 'firewall-cmd --reload\n'
    elif command -v ufw >/dev/null 2>&1; then
        printf 'ufw delete allow %s/tcp\n' "$port"
    fi
}

firewall_remove_port() {
    local port=$1 cmd
    if ((DRY_RUN)); then
        while IFS= read -r cmd; do
            [[ -n $cmd ]] && printf '+ %s\n' "$cmd"
        done < <(firewall_remove_list "$port")
        return 0
    fi
    if command -v firewall-cmd >/dev/null 2>&1; then
        if firewall-cmd --permanent --query-port="$port/tcp" >/dev/null 2>&1; then
            run firewall-cmd --permanent --remove-port="$port/tcp"
            run firewall-cmd --reload
        else
            echo "install-server-linux: no firewalld rule for $port/tcp"
        fi
    elif command -v ufw >/dev/null 2>&1; then
        if ufw status 2>/dev/null | grep -Fq "${port}/tcp"; then
            run ufw delete allow "$port/tcp"
        else
            echo "install-server-linux: no ufw rule for $port/tcp"
        fi
    fi
}

if ((UNINSTALL)); then
    # Inspect the environment file before deleting it so the firewall port and
    # installed TLS material are known even when --uninstall is run alone.
    FIREWALL_PORT=$PORT
    TLS_FILES=()
    if [[ -f $ENV_PATH ]]; then
        local_env_port=$(sed -n 's/^FORCECRAFT_PORT=//p' "$ENV_PATH" | tail -n 1)
        if [[ $local_env_port =~ ^[0-9]+$ ]] && ((local_env_port >= 1 && local_env_port <= 65535)); then
            FIREWALL_PORT=$local_env_port
        fi
        for key in FORCECRAFT_SSL_CERT FORCECRAFT_SSL_KEY; do
            value=$(sed -n "s/^${key}=//p" "$ENV_PATH" | tail -n 1)
            case $value in
                "$CONFIG_DIR"/*)
                    if [[ $value != *'/..'* ]]; then
                        TLS_FILES+=("$value")
                    fi ;;
                '') ;;
                *)
                    echo "install-server-linux: warning: ignoring $key outside $CONFIG_DIR: $value" >&2 ;;
            esac
        done
    fi
    echo "install-server-linux: uninstall unit=$SERVICE_NAME port=$FIREWALL_PORT keep-state=$KEEP_STATE dry-run=$DRY_RUN"
    if command -v systemctl >/dev/null 2>&1; then
        run systemctl disable --now "$SERVICE_NAME" || true
        if ((DRY_RUN)); then
            echo '+ systemctl daemon-reload'
            echo "+ systemctl reset-failed $SERVICE_NAME"
        else
            systemctl daemon-reload
            systemctl reset-failed "$SERVICE_NAME" >/dev/null 2>&1 || true
        fi
    fi
    if ((DRY_RUN)); then
        printf '+ rm -f %q\n' "$UNIT_PATH"
    else
        rm -f -- "$UNIT_PATH"
    fi
    firewall_remove_port "$FIREWALL_PORT"
    run rm -f -- "$BIN_PATH"
    if ((KEEP_STATE)); then
        echo "install-server-linux: kept state in $DATA_DIR and $CONFIG_DIR"
        echo "install-server-linux: kept service account $SERVICE_USER:$SERVICE_GROUP"
    else
        for tls_file in "${TLS_FILES[@]:-}"; do
            [[ -n $tls_file ]] && run rm -f -- "$tls_file"
        done
        run rm -rf -- "$CONFIG_DIR" "$DATA_DIR"
        if ! run userdel "$SERVICE_USER"; then
            echo "install-server-linux: warning: userdel $SERVICE_USER failed" >&2
        fi
        if ! run groupdel "$SERVICE_GROUP"; then
            echo "install-server-linux: warning: groupdel $SERVICE_GROUP failed" >&2
        fi
    fi
    if ((PURGE)); then
        echo "install-server-linux: --purge is redundant; --uninstall already performs full cleanup" >&2
    fi
    echo "install-server-linux: uninstalled $SERVICE_NAME (dry-run=$DRY_RUN)"
    exit 0
fi

if [[ -z $SOURCE ]]; then
    for candidate in "$SCRIPT_DIR/forcecraft" "$REPO_ROOT/target/release/forcecraft"; do
        if [[ -x $candidate ]]; then
            SOURCE=$candidate
            break
        fi
    done
fi
if [[ -z $SOURCE || ! -x $SOURCE ]]; then
    SOURCE=$(command -v forcecraft 2>/dev/null || true)
fi
[[ -n $SOURCE && -x $SOURCE ]] ||
    die "forcecraft binary not found; pass --source /path/to/forcecraft"
[[ $PORT =~ ^[0-9]+$ ]] && ((PORT >= 1 && PORT <= 65535)) ||
    die "--port must be an integer from 1 to 65535"
if [[ -n $SSL_CERT || -n $SSL_KEY ]]; then
    [[ -n $SSL_CERT && -n $SSL_KEY ]] ||
        die "--ssl-cert and --ssl-key must be supplied together"
    [[ -f $SSL_CERT ]] || die "TLS certificate not found: $SSL_CERT"
    [[ -f $SSL_KEY ]] || die "TLS private key not found: $SSL_KEY"
fi

CERT_DEST=$CONFIG_DIR/$(basename "$SSL_CERT")
KEY_DEST=$CONFIG_DIR/$(basename "$SSL_KEY")

echo "install-server-linux: source=$SOURCE"
echo "install-server-linux: service=$SERVICE_NAME user=$SERVICE_USER:$SERVICE_GROUP"
echo "install-server-linux: data=$DATA_DIR config=$CONFIG_DIR"

# An existing environment file is preserved unless --force is given. Point out
# requested values that will therefore be ignored instead of silently keeping
# a loopback-only or wrong-port service.
warn_preserved() {
    local key=$1 want=$2 have
    [[ -f $ENV_PATH && $FORCE -eq 0 ]] || return 0
    have=$(sed -n "s/^${key}=//p" "$ENV_PATH" | tail -n 1)
    if [[ -n $have && $have != "$want" ]]; then
        echo "install-server-linux: warning: ${key}=${have} in ${ENV_PATH}; requested '${want}' is NOT applied without --force" >&2
    fi
}
warn_preserved FORCECRAFT_BIND "$BIND_ADDR"
warn_preserved FORCECRAFT_PORT "$PORT"
warn_preserved FORCECRAFT_ROOT "$DATA_DIR"

# Service account and directories.
if ! getent group "$SERVICE_GROUP" >/dev/null 2>&1; then
    run groupadd --system "$SERVICE_GROUP"
else
    echo "install-server-linux: group $SERVICE_GROUP already exists"
fi
if ! id -u "$SERVICE_USER" >/dev/null 2>&1; then
    run useradd --system --gid "$SERVICE_GROUP" --home-dir "$DATA_DIR" \
        --shell /usr/sbin/nologin --no-create-home "$SERVICE_USER"
else
    echo "install-server-linux: user $SERVICE_USER already exists"
fi
run install -d -m 0700 -o "$SERVICE_USER" -g "$SERVICE_GROUP" "$DATA_DIR"
run install -d -m 0700 -o root -g root "$CONFIG_DIR"

# Binary, optional TLS material, and environment file.
if [[ -e $ENV_PATH && $FORCE -eq 0 && ( -n $SSL_CERT || -n $SSL_KEY ) ]]; then
    echo "install-server-linux: keeping existing $ENV_PATH; TLS options were not installed (use --force to rebuild it)" >&2
    SSL_CERT=
    SSL_KEY=
fi
run install -d -m 0755 -o root -g root "$PREFIX/bin"
if [[ $(readlink -f "$SOURCE") != $(readlink -f "$BIN_PATH" 2>/dev/null || true) ]]; then
    run install -m 0755 "$SOURCE" "$BIN_PATH"
else
    echo "install-server-linux: $BIN_PATH is already the source binary"
fi
if [[ -n $SSL_CERT ]]; then
    run install -m 0644 "$SSL_CERT" "$CERT_DEST"
    run install -m 0640 -g "$SERVICE_GROUP" "$SSL_KEY" "$KEY_DEST"
    run chown "root:$SERVICE_GROUP" "$KEY_DEST"
fi
if [[ -e $ENV_PATH && $FORCE -eq 0 ]]; then
    echo "install-server-linux: keeping existing $ENV_PATH (use --force to replace)"
else
    ENV_CONTENT="# ForceCraft server environment. Keep this file private.
FORCECRAFT_PORT=$PORT
FORCECRAFT_BIND=$BIND_ADDR
FORCECRAFT_ROOT=$DATA_DIR
FORCECRAFT_SUPERUSER=$SUPERUSER"
    [[ -n $ADVERTISE_ADDR ]] && ENV_CONTENT+=$'\n'"FORCECRAFT_ADVERTISE_ADDR=$ADVERTISE_ADDR"
    [[ -n $SSL_CERT ]] && ENV_CONTENT+=$'\n'"FORCECRAFT_SSL_CERT=$CERT_DEST"
    [[ -n $SSL_KEY ]] && ENV_CONTENT+=$'\n'"FORCECRAFT_SSL_KEY=$KEY_DEST"
    [[ -n $REPL_SECRET ]] && ENV_CONTENT+=$'\n'"FORCECRAFT_REPL_SECRET=$REPL_SECRET"
    write_file "$ENV_PATH" 0600 root root "$ENV_CONTENT"
fi

# systemd unit. Keep the hardening conservative; trusted server-side triggers
# may need extra ReadWritePaths entries for their own programs/data.
UNIT_CONTENT="[Unit]
Description=ForceCraft version-control server
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=$SERVICE_USER
Group=$SERVICE_GROUP
EnvironmentFile=$ENV_PATH
ExecStart=$BIN_PATH
WorkingDirectory=$DATA_DIR
Restart=on-failure
RestartSec=2
TimeoutStopSec=20
LimitNOFILE=65536
UMask=0077
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=$DATA_DIR

[Install]
WantedBy=multi-user.target"
write_file "$UNIT_PATH" 0644 root root "$UNIT_CONTENT"

if ((!NO_ENABLE)); then
    if ! command -v systemctl >/dev/null 2>&1; then
        die "systemctl not found; unit written to $UNIT_PATH (use --no-enable on non-systemd hosts)"
    fi
    run systemctl daemon-reload
    run systemctl enable "$SERVICE_NAME"
    if ((!NO_START)); then
        run systemctl restart "$SERVICE_NAME"
    fi
fi

if ((OPEN_FIREWALL)); then
    if command -v firewall-cmd >/dev/null 2>&1; then
        run firewall-cmd --permanent --add-port="$PORT/tcp"
        run firewall-cmd --reload
    elif command -v ufw >/dev/null 2>&1; then
        run ufw allow "$PORT/tcp"
    fi
fi

cat <<EOF

ForceCraft installed.
  binary:  $BIN_PATH
  env:     $ENV_PATH
  data:    $DATA_DIR
  unit:    $UNIT_PATH

Next steps:
  1. Review $ENV_PATH (TLS, bind address, super user, replication).
  2. Start or restart: systemctl restart $SERVICE_NAME
  3. Check status:     systemctl status $SERVICE_NAME --no-pager
  4. Check logs:       journalctl -u $SERVICE_NAME -n 100 --no-pager
  5. Set the super-user password with the official client before raising security.
EOF
