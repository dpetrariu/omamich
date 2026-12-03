#!/usr/bin/env bash
# Download the prebuilt backend that matches this plugin's version into bin/.
#
#   scripts/fetch-backend.sh [VERSION]
#
# The archive must match the checksum committed in backend.sha256, not one
# fetched next to it: whoever could replace a release's files could replace its
# SHA256SUMS too, but not this repository's history. The binary must then report
# the expected version before it replaces bin/omamich.
#
# The download is bounded before anything is checked: it may not grow past
# OMAMICH_FETCH_MAX_BYTES (64 MiB; a release archive is about 5 MB) and the
# whole of it, retries and the GitHub CLI fallback included, may not take longer
# than OMAMICH_FETCH_MAX_SECONDS (300). A response that is too large or never
# ends is dropped there, not left to fill the temporary folder. Exit codes:
# 3 unsupported machine, 4 download failed (too large and too slow included),
# 5 checksum mismatch or no checksum, 6 wrong binary.
set -euo pipefail

dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
version="${1:-$(sed -n 's/^ *"version": *"\([^"]*\)".*/\1/p' "$dir/manifest.json" | head -1)}"
repo="${OMAMICH_GITHUB:-dpetrariu/omamich}"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "No valid version in manifest.json" >&2; exit 6; }

case "$(uname -m)" in
  x86_64|amd64) arch=x86_64 ;;
  aarch64|arm64) arch=aarch64 ;;
  *) echo "No prebuilt backend for $(uname -m); build it with ./install.sh --build" >&2; exit 3 ;;
esac

asset="omamich-$version-linux-$arch.tar.gz"
expected="$(awk -v asset="$asset" '$1 !~ /^#/ && $2 == asset { print $1 }' "$dir/backend.sha256" 2>/dev/null | head -1)"
if [[ ! "$expected" =~ ^[0-9a-f]{64}$ ]]; then
  echo "backend.sha256 has no checksum for $asset; build it with ./install.sh --build" >&2
  exit 5
fi
# OMAMICH_RELEASES_URL points at a mirror (or a test server) laid out like
# GitHub's: <url>/v<version>/<asset>.
base="${OMAMICH_RELEASES_URL:-https://github.com/$repo/releases/download}/v$version"
max_bytes="${OMAMICH_FETCH_MAX_BYTES:-67108864}"
max_seconds="${OMAMICH_FETCH_MAX_SECONDS:-300}"
[[ "$max_bytes" =~ ^[1-9][0-9]*$ && "$max_seconds" =~ ^[1-9][0-9]*$ ]] || { echo "OMAMICH_FETCH_MAX_BYTES and OMAMICH_FETCH_MAX_SECONDS must be whole numbers" >&2; exit 4; }

tmp="$(mktemp -d)"
child=""
trap 'rm -rf "$tmp"' EXIT
# The plugin's watchdog stops this script with SIGTERM: take the download down too.
trap '[[ -n "$child" ]] && kill "$child" 2>/dev/null; exit 4' TERM INT

# Run one download step inside what is left of the deadline and under a hard
# file-size limit, which holds whatever the tool is and whatever the server
# says about the length. Returns 124 when the time ran out.
bounded() {
  local left=$((max_seconds - SECONDS)) status=0
  ((left > 0)) || return 124
  (
    # Ignored, so a tool that reaches the limit gets a write error and exits
    # instead of being killed with a core dump.
    trap '' XFSZ
    ulimit -f $(((max_bytes + 1023) / 1024 + 1))
    exec timeout --kill-after=5 "$left" "$@"
  ) >/dev/null 2>&1 &
  child=$!
  wait "$child" || status=$?
  child=""
  ((status == 137)) && status=124
  return "$status"
}

too_large() {
  [[ -f "$tmp/$asset" ]] && (($(stat -c %s "$tmp/$asset") > max_bytes))
}

give_up() {
  echo "$1" >&2
  exit 4
}

status=0
bounded curl -fsL --retry 2 --connect-timeout 20 --max-filesize "$max_bytes" -o "$tmp/$asset" "$base/$asset" || status=$?
# 63: curl met its size limit. Past the hard limit the write fails instead, and
# the file left behind is larger than allowed.
if ((status == 63)) || too_large; then
  give_up "The download of $asset is larger than $((max_bytes / 1048576)) MiB; refusing it"
elif ((status == 124)); then
  give_up "The download of $asset took longer than $max_seconds seconds; giving up"
elif ((status != 0)); then
  rm -f "$tmp/$asset"
  # A private repository needs a signed-in GitHub CLI.
  status=4
  if [[ -z "${OMAMICH_RELEASES_URL:-}" ]] && command -v gh >/dev/null && bounded gh auth status; then
    status=0
    bounded gh release download "v$version" -R "$repo" -p "$asset" -D "$tmp" --clobber || status=$?
  fi
  if too_large; then
    give_up "The download of $asset is larger than $((max_bytes / 1048576)) MiB; refusing it"
  elif ((status == 124)) || ((SECONDS >= max_seconds)); then
    give_up "The download of $asset took longer than $max_seconds seconds; giving up"
  elif ((status != 0)) || [[ ! -f "$tmp/$asset" ]]; then
    give_up "Could not download $asset from $base"
  fi
fi

if ! printf '%s  %s\n' "$expected" "$asset" | (cd "$tmp" && sha256sum --check --quiet --strict - >/dev/null 2>&1); then
  echo "The download of $asset does not match the checksum in backend.sha256" >&2
  exit 5
fi

tar -xzf "$tmp/$asset" -C "$tmp" omamich
if ! "$tmp/omamich" version | grep -q "^omamich $version "; then
  echo "The downloaded backend is not version $version" >&2
  exit 6
fi

mkdir -p "$dir/bin"
install -m 755 "$tmp/omamich" "$dir/bin/.omamich.new"
mv -f "$dir/bin/.omamich.new" "$dir/bin/omamich"
echo "Installed the omamich $version backend ($arch)"
