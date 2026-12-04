#!/usr/bin/env bash
#
# Validate the observability examples without a server, a fixed port or a
# writable system path. The collector self-test uses an ephemeral loopback
# port and a temporary directory.

set -euo pipefail
cd "$(dirname -- "${BASH_SOURCE[0]}")"

python3 - <<'PY'
from pathlib import Path

for name in ("audit-collector.py", "summarize-audit.py"):
    source = Path(name).read_text(encoding="utf-8")
    compile(source, name, "exec")
print("python syntax: ok")
PY

python3 -m json.tool audit-collector.json >/dev/null
echo "json: ok"

for file in \
    server-audit.env \
    server-audit-udp.env \
    server-audit-tcp.env \
    proxy-observability.env; do
    bash -n "$file"
done
echo "env files: ok"

python3 audit-collector.py --check --config audit-collector.json >/dev/null
echo "collector config: ok"

python3 audit-collector.py --self-test --protocol udp
python3 audit-collector.py --self-test --protocol tcp
python3 summarize-audit.py --self-test

echo "observability examples: ok"
