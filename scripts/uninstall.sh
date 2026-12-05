#!/usr/bin/env bash
# Remove Omamich from Omarchy. Your photos are untouched; they live in Immich.
#
#   scripts/uninstall.sh          keep settings, the sync index and the cache
#   scripts/uninstall.sh --purge  also delete those, and the API key
set -euo pipefail

purge=false
[[ "${1:-}" == "--purge" ]] && purge=true

project_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# Only absolute folders, as the backend reads them: a relative XDG_*_HOME is
# not where anything of Omamich's is, and must not aim the removal below at
# whatever folder this happens to run in.
config="${XDG_CONFIG_HOME:-}"; [[ "$config" == /* ]] || config="$HOME/.config"
data="${XDG_DATA_HOME:-}"; [[ "$data" == /* ]] || data="$HOME/.local/share"
cache="${XDG_CACHE_HOME:-}"; [[ "$cache" == /* ]] || cache="$HOME/.cache"

if command -v omarchy >/dev/null; then
  omarchy plugin disable dpetrariu.omamich >/dev/null 2>&1 || true
  omarchy plugin disable omamich >/dev/null 2>&1 || true
fi
# Only remove a plugin entry if it is a link (what install.sh makes), never a real folder.
# "omamich" is the id this plugin had before "dpetrariu.omamich".
for link in "$config/omarchy/plugins/dpetrariu.omamich" "$config/omarchy/plugins/omamich"; do
  if [[ -L "$link" ]]; then
    rm "$link"
  fi
done
# The launcher entries and the icon, unless they are files of the person's own.
"$project_dir/scripts/install-launcher.sh" --remove >/dev/null
command -v omarchy-shell >/dev/null && omarchy-shell shell rescanPlugins >/dev/null 2>&1 || true

if $purge; then
  for folder in "$config/omamich" "$data/omamich" "$cache/omamich"; do
    # Never the code itself, wherever it was cloned: not the folder that is
    # the checkout, and not one that holds it.
    real="$(readlink -m "$folder")" || continue
    [[ "$real" == "$project_dir" || "$project_dir" == "$real"/* ]] && continue
    rm -rf "$folder"
  done
  echo "Removed Omamich, its settings, sync index and cache."
  # The saved API key: said to be gone only if the keyring could be reached.
  if command -v secret-tool >/dev/null && secret-tool clear service omamich account api_key 2>/dev/null; then
    echo "The saved API key was removed from your keyring."
  else
    echo "The saved API key may still be in your keyring (secret-tool is missing or the keyring is locked); remove it in your keyring manager."
  fi
else
  echo "Removed Omamich from Omarchy. Settings are kept in $config/omamich; run with --purge to delete them."
fi
echo "The code is still in $project_dir; delete that folder too if you like."
echo "Restart the shell to finish: omarchy restart shell"
