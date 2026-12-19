#!/usr/bin/env bash
set -euo pipefail
IFS=$'\n' read -r -d '' -a paths < <(printf '%s\0' "${NAUTILUS_SCRIPT_SELECTED_FILE_PATHS:-}") || true
args=()
for p in "${paths[@]}"; do
  [[ -n "$p" ]] && args+=("$p")
done
if [[ ${#args[@]} -gt 0 ]]; then
  exec velox copy "${args[@]}"
fi
