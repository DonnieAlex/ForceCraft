#!/usr/bin/env bash
#
# Targeted checks for scripts/install-server-linux.sh uninstall and --keep-state
# behaviour. Live cases run inside a user namespace with stubbed systemctl,
# account and firewall commands so no real service, account, firewall rule or
# system directory is changed.

set -euo pipefail

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd "$SCRIPT_DIR/../.." && pwd)
INSTALLER=$REPO_ROOT/scripts/install-server-linux.sh

TMP_PARENT=${TMPDIR:-/tmp}
[[ $TMP_PARENT == /tmp/opencode* ]] && TMP_PARENT=/tmp
[[ -d $TMP_PARENT && -w $TMP_PARENT ]] || TMP_PARENT=/tmp
SANDBOX=$(mktemp -d "$TMP_PARENT/fc-server-install-test.XXXXXX")
cleanup() {
    rm -rf -- "$SANDBOX"
}
trap cleanup EXIT HUP INT TERM

PASS=0
FAIL=0

ok() {
    PASS=$((PASS + 1))
    printf 'ok - %s\n' "$*"
}

not_ok() {
    FAIL=$((FAIL + 1))
    printf 'not ok - %s\n' "$*" >&2
}

expect_contains() {
    local label=$1 file=$2 pattern=$3
    if grep -Fq -- "$pattern" "$file"; then
        ok "$label"
    else
        not_ok "$label (missing: $pattern)"
    fi
}

expect_absent() {
    local label=$1 path=$2
    if [[ -e $path || -L $path ]]; then
        not_ok "$label (exists: $path)"
    else
        ok "$label"
    fi
}

STUBS=$SANDBOX/bin
LIVE=$SANDBOX/live
PREFIX=$LIVE/prefix
CONFIG=$LIVE/etc/forcecraft
DATA=$LIVE/var/lib/forcecraft
UNITS=$LIVE/systemd
LOG=$SANDBOX/stub-calls.log
FW=$SANDBOX/firewall-rules
mkdir -p "$STUBS" "$LIVE/src"

cat >"$STUBS/systemctl" <<'EOF'
#!/usr/bin/env bash
printf 'systemctl %s\n' "$*" >>"$STUB_LOG"
exit 0
EOF

cat >"$STUBS/getent" <<'EOF'
#!/usr/bin/env bash
printf 'getent %s\n' "$*" >>"$STUB_LOG"
exit 1
EOF

cat >"$STUBS/id" <<'EOF'
#!/usr/bin/env bash
if [[ ${1:-} == -u && -n ${2:-} ]]; then
    printf 'id -u %s\n' "$2" >>"$STUB_LOG"
    exit 1
fi
exec /usr/bin/id "$@"
EOF

for cmd in groupadd useradd userdel groupdel chown; do
    cat >"$STUBS/$cmd" <<'EOF'
#!/usr/bin/env bash
printf '%s %s\n' "$(basename "$0")" "$*" >>"$STUB_LOG"
exit 0
EOF
done

cat >"$STUBS/install" <<'EOF'
#!/usr/bin/env bash
printf 'install %s\n' "$*" >>"$STUB_LOG"
args=()
while (($#)); do
    case $1 in
        -o|-g) shift 2 ;;
        *) args+=("$1"); shift ;;
    esac
done
exec /usr/bin/install "${args[@]}"
EOF

cat >"$STUBS/firewall-cmd" <<'EOF'
#!/usr/bin/env bash
printf 'firewall-cmd %s\n' "$*" >>"$STUB_LOG"
args=" $* "
if [[ $args == *' --add-port='* ]]; then
    port=${args#*--add-port=}
    port=${port%% *}
    printf '%s\n' "$port" >>"$STUB_FW"
elif [[ $args == *' --remove-port='* ]]; then
    port=${args#*--remove-port=}
    port=${port%% *}
    if [[ -f $STUB_FW ]]; then
        sed -i "\|^${port}\$|d" "$STUB_FW"
    fi
elif [[ $args == *' --query-port='* ]]; then
    port=${args#*--query-port=}
    port=${port%% *}
    [[ -f $STUB_FW ]] && grep -Fxq -- "$port" "$STUB_FW"
fi
exit 0
EOF

for cmd in systemctl getent id groupadd useradd userdel groupdel chown install firewall-cmd; do
    chmod +x "$STUBS/$cmd"
done

printf '#!/usr/bin/env bash\necho fake-server\n' >"$LIVE/src/forcecraft"
chmod +x "$LIVE/src/forcecraft"
printf 'cert-data\n' >"$LIVE/src/server-cert.pem"
printf 'key-data\n' >"$LIVE/src/server-key.pem"

COMMON_ARGS=(
    --source "$LIVE/src/forcecraft"
    --prefix "$PREFIX"
    --config-dir "$CONFIG"
    --data-dir "$DATA"
    --unit-dir "$UNITS"
    --user fcuser
    --group fcgroup
    --port 1789
)

stub_env() {
    printf '%s\n' \
        PATH="$STUBS:$PATH" \
        STUB_LOG="$LOG" \
        STUB_FW="$FW"
}

# --- Dry-run uninstall reports full cleanup without changing the host -------
: >"$LOG"
env $(stub_env) bash "$INSTALLER" --dry-run --uninstall "${COMMON_ARGS[@]}" \
    >"$SANDBOX/dry-uninstall.txt"
expect_contains "dry-run plans unit stop/disable" "$SANDBOX/dry-uninstall.txt" \
    "+ systemctl disable --now forcecraft"
expect_contains "dry-run plans unit removal" "$SANDBOX/dry-uninstall.txt" \
    "+ rm -f $UNITS/forcecraft.service"
expect_contains "dry-run plans firewall query" "$SANDBOX/dry-uninstall.txt" \
    "+ firewall-cmd --permanent --query-port=1789/tcp"
expect_contains "dry-run plans firewall removal" "$SANDBOX/dry-uninstall.txt" \
    "+ firewall-cmd --permanent --remove-port=1789/tcp"
expect_contains "dry-run plans binary removal" "$SANDBOX/dry-uninstall.txt" \
    "+ rm -f -- $PREFIX/bin/forcecraft"
expect_contains "dry-run plans config and data removal" "$SANDBOX/dry-uninstall.txt" \
    "+ rm -rf -- $CONFIG $DATA"
expect_contains "dry-run plans user removal" "$SANDBOX/dry-uninstall.txt" \
    "+ userdel fcuser"
expect_contains "dry-run plans group removal" "$SANDBOX/dry-uninstall.txt" \
    "+ groupdel fcgroup"
[[ ! -s $LOG ]] && ok "dry-run called no mutating stub" \
    || not_ok "dry-run called a mutating stub"

# --- Fail-closed options and paths -----------------------------------------
for bad_args in \
    "--keep-state" \
    "--purge" \
    "--data-dir /" \
    "--prefix /usr" \
    "--config-dir /etc" \
    "--unit-dir /etc" \
    "--bogus"
do
    # shellcheck disable=SC2086
    if env $(stub_env) bash "$INSTALLER" $bad_args >"$SANDBOX/refuse.out" 2>"$SANDBOX/refuse.err"; then
        not_ok "refused: $bad_args"
    else
        ok "refused: $bad_args"
    fi
done

# --- Live install and complete uninstall inside a user namespace -----------
if ! command -v unshare >/dev/null 2>&1; then
    not_ok "unshare not available for namespaced live checks"
else
    : >"$LOG"
    : >"$FW"
    if unshare -Ur env $(stub_env) bash "$INSTALLER" \
        "${COMMON_ARGS[@]}" \
        --ssl-cert "$LIVE/src/server-cert.pem" \
        --ssl-key "$LIVE/src/server-key.pem" \
        --open-firewall --no-start --no-enable >"$SANDBOX/install.txt" 2>&1; then
        ok "namespaced install completed"
    else
        not_ok "namespaced install failed"
        cat "$SANDBOX/install.txt" >&2
    fi
    [[ -x $PREFIX/bin/forcecraft ]] && ok "install wrote the binary" \
        || not_ok "install missed the binary"
    [[ -f $UNITS/forcecraft.service ]] && ok "install wrote the unit" \
        || not_ok "install missed the unit"
    [[ -f $CONFIG/forcecraft.env ]] && ok "install wrote the env file" \
        || not_ok "install missed the env file"
    [[ -d $DATA ]] && ok "install created the data dir" \
        || not_ok "install missed the data dir"
    [[ -f $CONFIG/server-cert.pem && -f $CONFIG/server-key.pem ]] \
        && ok "install wrote TLS files" || not_ok "install missed TLS files"
    grep -Fxq '1789/tcp' "$FW" && ok "install opened the firewall port" \
        || not_ok "install did not open the firewall port"

    # --purge is accepted for compatibility; full cleanup is the default.
    if unshare -Ur env $(stub_env) bash "$INSTALLER" \
        --uninstall --purge "${COMMON_ARGS[@]}" >"$SANDBOX/uninstall.txt" 2>&1; then
        ok "namespaced full uninstall with --purge completed"
    else
        not_ok "namespaced full uninstall failed"
        cat "$SANDBOX/uninstall.txt" >&2
    fi
    expect_contains "uninstall warns that --purge is redundant" \
        "$SANDBOX/uninstall.txt" "--purge is redundant"
    expect_contains "uninstall stopped/disabled the unit" "$LOG" \
        "systemctl disable --now forcecraft"
    expect_contains "uninstall removed the firewall rule" "$LOG" \
        "firewall-cmd --permanent --remove-port=1789/tcp"
    expect_contains "uninstall removed the service user" "$LOG" "userdel fcuser"
    expect_contains "uninstall removed the service group" "$LOG" "groupdel fcgroup"
    expect_absent "uninstall removed the unit" "$UNITS/forcecraft.service"
    expect_absent "uninstall removed the binary" "$PREFIX/bin/forcecraft"
    expect_absent "uninstall removed env and config dir" "$CONFIG"
    expect_absent "uninstall removed the data dir" "$DATA"
    [[ ! -s $FW ]] && ok "uninstall closed the firewall port" \
        || not_ok "uninstall left a firewall rule"

    # --keep-state retains data/config/env/TLS and the service account.
    : >"$LOG"
    : >"$FW"
    unshare -Ur env $(stub_env) bash "$INSTALLER" \
        "${COMMON_ARGS[@]}" \
        --ssl-cert "$LIVE/src/server-cert.pem" \
        --ssl-key "$LIVE/src/server-key.pem" \
        --open-firewall --no-start --no-enable >"$SANDBOX/install-keep.txt" 2>&1
    if unshare -Ur env $(stub_env) bash "$INSTALLER" \
        --uninstall --keep-state "${COMMON_ARGS[@]}" \
        >"$SANDBOX/uninstall-keep.txt" 2>&1; then
        ok "namespaced --keep-state uninstall completed"
    else
        not_ok "namespaced --keep-state uninstall failed"
        cat "$SANDBOX/uninstall-keep.txt" >&2
    fi
    expect_absent "--keep-state removed the unit" "$UNITS/forcecraft.service"
    expect_absent "--keep-state removed the binary" "$PREFIX/bin/forcecraft"
    [[ -f $CONFIG/forcecraft.env ]] && ok "--keep-state kept the env file" \
        || not_ok "--keep-state lost the env file"
    [[ -f $CONFIG/server-cert.pem && -f $CONFIG/server-key.pem ]] \
        && ok "--keep-state kept TLS files" || not_ok "--keep-state lost TLS files"
    [[ -d $DATA ]] && ok "--keep-state kept the data dir" \
        || not_ok "--keep-state lost the data dir"
    if grep -Eq '^(userdel|groupdel) ' "$LOG"; then
        not_ok "--keep-state removed the service account or group"
    else
        ok "--keep-state kept the service account and group"
    fi
    [[ ! -s $FW ]] && ok "--keep-state removed the firewall rule" \
        || not_ok "--keep-state left a firewall rule"

    # A subsequent plain uninstall finishes the cleanup.
    unshare -Ur env $(stub_env) bash "$INSTALLER" \
        --uninstall "${COMMON_ARGS[@]}" >"$SANDBOX/final-uninstall.txt" 2>&1
    expect_absent "final uninstall removed config dir" "$CONFIG"
    expect_absent "final uninstall removed data dir" "$DATA"
fi

printf '\n%d passed, %d failed\n' "$PASS" "$FAIL"
((FAIL == 0))
