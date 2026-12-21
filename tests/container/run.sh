#!/usr/bin/env bash
# The only optional inputs are an engine name and pinned public images.
set -euo pipefail
umask 077
cd "$(dirname "$0")/../.."
exec python3 -B tests/container/run.py "${1:-docker}"
