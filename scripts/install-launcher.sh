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
# Looking at a file and then replacing it are two steps, and somebody may save
# their own version in between. So a file is first taken out of its place with
# one rename, into a folder made for this run, and judged there: what was
# taken is what gets judged. If it turns out not to be Omamich's after all it
# goes straight back. The new file is then put in place only if the name is
# still free; a file that appeared there meanwhile is somebody's, and stays.
# Nothing is written through a name that could have been prepared by someone
# else: staging files live in folders this run created.
#
# Prints "installed" (or "removed") when it changed something.
set -euo pipefail
project_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
apps="$data/applications"
icons="$data/icons/hicolor/scalable/apps"
state="$data/omamich"
record="$state/launcher.sha256"
shipped="$project_dir/setup/shipped.sha256"

remove=false
[[ "${1:-}" == --remove ]] && remove=true

work="$(mktemp -d)"
privates=()
cleanup() {
  local folder
  rm -rf "$work"
  # Only what this run staged is deleted. A file taken out of its place goes
  # when it was judged Omamich's (see settle), or back; one that could do
  # neither stays in the folder, which is then left and named.
  for folder in "${privates[@]}"; do
    rm -f "$folder/new"
    rmdir "$folder" 2>/dev/null || echo "Left an earlier file in $folder" >&2
  done
}
trap cleanup EXIT

# One run at a time: the shell starting and an install must not take each
# other's files for somebody else's.
mkdir -p "$state"
if command -v flock >/dev/null && exec 9< "$state"; then
  flock -w 30 9 || true
fi

sum() { sha256sum | cut -d' ' -f1; }

# FILE with every FROM replaced by TO, both taken literally.
swap() {
  local text
  text="$(cat "$1"; printf x)"
  text="${text%x}"
  printf '%s' "${text//"$2"/"$3"}"
}

# A folder inside FOLDER that this run made, so nothing in it is anybody
# else's. On the same file system as FOLDER, so files move in and out of it
# with one rename.
private_in() {
  local folder="$1" made
  made="$(mktemp -d "$folder/.omamich-XXXXXXXX")"
  privates+=("$made")
  private="$made"
}

# The checksum noted for TARGET when Omamich last wrote it. A record that is
# a link is not one Omamich made, and notes nothing.
noted() {
  [[ -f "$record" && ! -L "$record" ]] || return 0
  TARGET="$1" awk 'substr($0, 67) == ENVIRON["TARGET"] && $1 ~ /^[0-9a-f]+$/ && length($1) == 64 { sum = $1 } END { print sum }' "$record"
}

# Note SUM for TARGET (no SUM: forget the target).
note() {
  local target="$1" value="${2:-}" private
  [[ "$(noted "$target")" == "$value" ]] && return 0
  {
    if [[ -f "$record" && ! -L "$record" ]]; then TARGET="$target" awk 'substr($0, 67) != ENVIRON["TARGET"]' "$record"; fi
    if [[ -n "$value" ]]; then printf '%s  %s\n' "$value" "$target"; fi
  } > "$work/record"
  if [[ -s "$work/record" ]]; then
    private_in "$state"
    install -m 644 "$work/record" "$private/record"
    mv -fT "$private/record" "$record"
  else
    rm -f "$record"
  fi
}

# Did Omamich write FILE, unchanged since? FILE is TARGET itself or what was
# just taken out of TARGET's place. A file that cannot be read is not known to
# be ours, so it is not. The upload entry carries the path of the folder it
# was installed from, this one or an earlier one, so it is compared with that
# path put back to its placeholder.
ours() {  # ours FILE TARGET
  local file="$1" target="$2" have was
  [[ -f "$file" && ! -L "$file" && -r "$file" ]] || return 1
  have="$(sum < "$file")" || return 1
  [[ "$have" =~ ^[0-9a-f]{64}$ ]] || return 1
  was="$(noted "$target")" || return 1
  [[ -n "$was" && "$have" == "$was" ]] && return 0
  have="$(sed 's|^Exec=/.*/scripts/upload\.sh %F$|Exec=OMAMICH_DIR/scripts/upload.sh %F|' "$file" | sum)" || return 1
  [[ "$have" =~ ^[0-9a-f]{64}$ ]] || return 1
  grep -q "^$have  " "$shipped"
}

changed=false
kept=()

# Put FILE (taken out of TARGET's place, and not ours after all) back. The
# name is normally still free; if somebody filled it meanwhile, their file
# stays and the one taken is kept beside it under a name of its own.
restore() {  # restore FILE TARGET
  local file="$1" target="$2" aside
  if ln -PT "$file" "$target" 2>/dev/null; then
    rm -f "$file"
    return 0
  fi
  if aside="$(mktemp "$target.kept.XXXXXX")" && mv -fT "$file" "$aside"; then
    echo "Kept a copy of the earlier $target as $aside" >&2
    return 0
  fi
  echo "The earlier $target is now $file" >&2
  return 1
}

# The file vacate took was Omamich's own and has been replaced or was to be
# removed: now it goes.
settle() {
  rm -f "$private/old"
}

# Take TARGET out of its place if it is Omamich's own, unchanged. Returns 0
# with the name free (the file taken is in $private/old, or there was none),
# 1 with TARGET kept where it is.
vacate() {  # vacate TARGET
  local target="$1"
  [[ -e "$target" || -L "$target" ]] || return 0
  # Looked at where it lies first, so somebody's own file is never moved.
  ours "$target" "$target" || return 1
  if ! mv -T "$target" "$private/old" 2>/dev/null; then
    # Gone since the look: the name is free. Still there: leave it.
    [[ -e "$target" || -L "$target" ]] && return 1
    return 0
  fi
  # Judged again now that it cannot be swapped under us.
  if ! ours "$private/old" "$target"; then
    restore "$private/old" "$target" || true
    return 1
  fi
  return 0
}

put() {  # put SOURCE TARGET
  local source="$1" target="$2" folder private want
  want="$(sum < "$source")"
  if [[ -f "$target" && ! -L "$target" ]] && cmp -s "$source" "$target"; then
    note "$target" "$want"
    return 0
  fi
  if [[ -e "$target" || -L "$target" ]]; then
    ours "$target" "$target" || { kept+=("$target"); return 0; }
  fi
  folder="$(dirname "$target")"
  mkdir -p "$folder"
  private_in "$folder"
  install -m 644 "$source" "$private/new"
  vacate "$target" || { kept+=("$target"); return 0; }
  # Only into a free name: a link to the staged file fails if anything is there.
  # Where the filesystem has no links, a move that does not replace.
  if ln -T "$private/new" "$target" 2>/dev/null \
    || { mv -nT "$private/new" "$target" 2>/dev/null && [[ ! -e "$private/new" ]]; }; then
    settle
    note "$target" "$want"
    changed=true
  else
    # The name was taken meanwhile, or nothing can be put there: the file
    # that was Omamich's goes back if the name is still free.
    [[ ! -e "$private/old" ]] || restore "$private/old" "$target" || true
    kept+=("$target")
  fi
}

take() {  # take TARGET
  local target="$1" private
  [[ -e "$target" || -L "$target" ]] || { note "$target"; return 0; }
  ours "$target" "$target" || { kept+=("$target"); return 0; }
  private_in "$(dirname "$target")"
  vacate "$target" || { kept+=("$target"); return 0; }
  settle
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
  # A path with a space or another character that means something in an Exec
  # line is quoted the way desktop entries ask for, so it stays one program.
  if [[ "$project_dir" =~ [^A-Za-z0-9_./@+,:-] ]]; then
    quoted="$project_dir/scripts/upload.sh"
    quoted="${quoted//\\/\\\\}"
    quoted="${quoted//\"/\\\"}"
    quoted="${quoted//\`/\\\`}"
    quoted="${quoted//\$/\\\$}"
    quoted="${quoted//%/%%}"
    while IFS= read -r line || [[ -n "$line" ]]; do
      [[ "$line" == Exec=* ]] && line="Exec=\"$quoted\" %F"
      printf '%s\n' "$line"
    done < "$work/omamich-upload.desktop" > "$work/quoted.desktop"
    mv "$work/quoted.desktop" "$work/omamich-upload.desktop"
  fi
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
# Nothing noted and nothing else of Omamich's there: no empty folder left behind.
$remove && rmdir "$state" 2>/dev/null || true
exit 0
