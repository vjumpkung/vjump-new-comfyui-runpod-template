#!/bin/bash
set -euo pipefail

echo "[start] manager"
exec vjump-manager serve
