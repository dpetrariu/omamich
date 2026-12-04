#!/usr/bin/env bash
# Put Omamich in the app launcher and the file manager's "Open with" list: its
# desktop entries and its icon, in the person's own data folder.
#
#   scripts/install-launcher.sh           add what is missing, update what is Omamich's
#   scripts/install-launcher.sh --remove  take away what is Omamich's
#
# A file already there is replaced, or removed, only if Omamich wrote it and
# nobody changed it since: its checksum is the one noted when it was written
# (in launcher.sha256, beside Omamich's other data), or it is byte for byte a
# version an earlier Omamich shipped (setup/shipped.sha256). Anything else is
# somebody's own file, an edited entry or another program's, and is left
# exactly as it is; the script says which files it kept.
#
# Prints "installed" (or "removed") when it changed something.
set -euo pipefail
project_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
apps="$data/applications"
icons="$data/icons/hicolor/scalable/apps"
record="$data/omamich/launcher.sha256"
shipped="$project_dir/setup/shipped.sha256"

remove=false
[[ "${1:-}" == --remove ]] && remove=true

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

sum() { sha256sum | cut -d' ' -f1; }

# FILE with every FROM replaced by TO, both taken literally.
swap() {
  local text
  text="$(cat "$1"; printf x)"
  text="${text%x}"
  printf '%s' "${text//"$2"/"$3"}"
}

# The checksum noted for TARGET when Omamich last wrote it.
noted() {
  [[ -f "$record" ]] || return 0
  TARGET="$1" awk 'substr($0, 67) == ENVIRON["TARGET"] && $1 ~ /^[0-9a-f]+$/ && length($1) == 64 { sum = $1 } END { print sum }' "$record"
}

# Note SUM for TARGET (no SUM: forget the target).
note() {
  local target="$1" value="${2:-}"
  [[ "$(noted "$target")" == "$value" ]] && return 0
  mkdir -p "$(dirname "$record")"
  {
    if [[ -f "$record" ]]; then TARGET="$target" awk 'substr($0, 67) != ENVIRON["TARGET"]' "$record"; fi
    if [[ -n "$value" ]]; then printf '%s  %s\n' "$value" "$target"; fi
  } > "$work/record"
  if [[ -s "$work/record" ]]; then
    cp "$work/record" "$record.new"
    mv -f "$record.new" "$record"
  else
    rm -f "$record"
  fi
}

# Did Omamich write TARGET, unchanged since? A file that cannot be read is
# not known to be ours, so it is not. The upload entry carries the path of
# the folder it was installed from, this one or an earlier one, so it is
# compared with that path put back to its placeholder.
ours() {
  local target="$1" have was
  [[ -f "$target" && ! -L "$target" && -r "$target" ]] || return 1
  have="$(sum < "$target")" || return 1
  [[ "$have" =~ ^[0-9a-f]{64}$ ]] || return 1
  was="$(noted "$target")" || return 1
  [[ -n "$was" && "$have" == "$was" ]] && return 0
  have="$(sed 's|^Exec=/.*/scripts/upload\.sh %F$|Exec=OMAMICH_DIR/scripts/upload.sh %F|' "$target" | sum)" || return 1
  grep -q "^$have  " "$shipped"
}

changed=false
kept=()

put() {  # put SOURCE TARGET
  local source="$1" target="$2" folder
  if [[ -e "$target" || -L "$target" ]]; then
    if [[ -f "$target" && ! -L "$target" ]] && cmp -s "$source" "$target"; then
      note "$target" "$(sum < "$source")"
      return 0
    fi
    ours "$target" || { kept+=("$target"); return 0; }
  fi
  folder="$(dirname "$target")"
  mkdir -p "$folder"
  install -m 644 "$source" "$folder/.$(basename "$target").new"
  mv -f "$folder/.$(basename "$target").new" "$target"
  note "$target" "$(sum < "$source")"
  changed=true
}

take() {  # take TARGET
  local target="$1"
  [[ -e "$target" || -L "$target" ]] || { note "$target"; return 0; }
  ours "$target" || { kept+=("$target"); return 0; }
  rm -f "$target"
  note "$target"
  changed=true
}

if $remove; then
  take "$apps/omamich.desktop"
  take "$apps/omamich-upload.desktop"
  take "$icons/omamich.svg"
else
  put "$project_dir/setup/omamich.desktop" "$apps/omamich.desktop"
  # NoDisplay and no default handler: it only adds an "Open with" choice.
  swap "$project_dir/setup/omamich-upload.desktop" OMAMICH_DIR "$project_dir" > "$work/omamich-upload.desktop"
  put "$work/omamich-upload.desktop" "$apps/omamich-upload.desktop"
  # The launcher finds the icon by name in the user icon theme.
  put "$project_dir/ui/assets/icon.svg" "$icons/omamich.svg"
fi

if $changed; then
  gtk-update-icon-cache -q -t "${icons%/scalable/apps}" 2>/dev/null || true
  update-desktop-database "$apps" 2>/dev/null || true
  $remove && echo removed || echo installed
fi
for target in "${kept[@]}"; do
  echo "Kept $target: it is not a file Omamich wrote, or it was changed since" >&2
done
exit 0
