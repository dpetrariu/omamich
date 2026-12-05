# Omamich

Your [Immich](https://immich.app) photo library in a native Omarchy window, plus Mimick-style folder sync. Omamich follows the active Omarchy theme, is keyboard-first, and lives in the shell like [Omamail](https://github.com/huacnlee/omamail): a service that keeps running, a bar icon, and a window you summon.

![Omamich's timeline: a week in Iceland, day by day](docs/images/photos.webp)

| | |
|---|---|
| ![A photo with its details: camera, place, album and tags](docs/images/viewer.webp) | ![Albums, each with its cover and dates](docs/images/albums.webp) |
| ![Places, one cover per city](docs/images/places.webp) | ![The plain grid, with the selected photo's details beside it](docs/images/grid.webp) |

<sub>The library in these screenshots is freely licensed photos from Wikimedia Commons, served by Omamich's test server; see [the photo credits](docs/images/CREDITS.md).</sub>

## What it does

- **Timeline** of the whole library, month by month, in justified rows with day headers. Months load as they come near the screen; a scrubber on the right jumps through the years. Libraries of 100,000+ photos scroll the same as small ones. The layout button in the header (**By day** or **Grid**) switches every photo page (Photos, Favourites, Archive, Trash, places, tags) between that and a plain grid of square tiles without day headers; the choice is remembered, and the + and − buttons set the tile size in both. **Details** (`i`, or the ⓘ button in the top bar) open beside any grid and follow the selected photo, without opening it.
- **Viewer** with zoom and pan (full size loads when you zoom in), video playback, live photos, slideshow, rating, and a details panel: date, file, camera and lens, place with a map link, people, albums, tags, description.
- **People** (rename, birthday, favourite, hide, merge, key photo: right-click one of their photos). In a photo's or video's details, point at a face to see its frame on the photo (Shift+F frames them all; on a video they are shown on the still Immich found them in) and click it to change who it is: only that face moves, to someone else or a new person, with Undo; or remove it from the person (someone you do not know), **Places**, **Explore** (people, places, your most used tags, search ideas), **Albums** (create, rename, describe, sort, cover, share with people as viewer or editor, public links, delete), **Partners** (share your library, show a partner's photos in your timeline), **Favourites**, **Tags** (a tree with photo counts; `Trips/2024` nests under `Trips`), **Folders** (the server's import folders), **Archive** and **Trash** (restore, empty). Pages turned off in your Immich account settings are hidden.
- **Search**: smart (CLIP), file name, description and text-in-photo (OCR), filtered by person, place, camera, dates, photos or videos, favourites and not-in-album, and sorted by relevance, date, name or type. Prefixes work in the search field: `file:IMG_2041`, `ocr:receipt`, `desc:holiday`. Enter in an empty field filters the whole library.
- **Actions** on a photo or a selection: favourite, archive, trash, delete permanently, add to album, tag, shared link, edit the date taken, download the original, or drag photos out of the window into a file manager. Undo for archive and trash.
- **Folder sync** like Mimick: watch folders, upload new photos and videos, skip what Immich already has (SHA-1 check), put each folder into an album or each subfolder into its own album, download an album into a folder, or both ways. Optional deletion mirroring in either direction (local deletes go to the Immich trash, album removals go to the desktop trash), with guards against unmounted drives and mass deletions. Pauses on metered connections, on battery and during quiet hours. Failed files can be retried or dismissed one by one; a diagnostics bundle leaves out everything private.
- **Uploading by hand** goes through a staging page: preview the files, see which Immich already has, pick the library, an album or a new album. Start it from the upload button, by dropping files on the window, or with "Open with → Upload to Immich" in the file manager.
- **On this computer**: the synced folders as files, each marked in Immich, waiting, only here, failed or skipped; sortable by sync state, viewable offline.
- **Back and Forward** through the pages you visited (Alt+Left/Right, mouse buttons), and a phone-width layout with tabs at the bottom.
- **Bar icon** with a dot while sync works and the urgent colour when it needs attention; desktop notifications for sync failures (or every batch).

## Install

You need [Omarchy](https://omarchy.org) 4 or later (Omamich is a plugin for its Quickshell-based shell) and an [Immich](https://immich.app) server. It runs on x86_64 and ARM.

<!-- install:begin -->
These lines install Omamich 0.1.11. They download the installer from one exact commit, check it against its checksum, and run it only if it matches:

```bash
curl -fsSL -o omamich-install.sh https://raw.githubusercontent.com/dpetrariu/omamich/ace05032e66e5712f05500a71612187e1b23a7c7/install.sh
echo "da661d6e43258692efe2d6e8666e95b0b515a98ebf8908a9a87ee408642320bf  omamich-install.sh" | sha256sum --check \
  && OMAMICH_COMMIT=ace05032e66e5712f05500a71612187e1b23a7c7 bash omamich-install.sh
```

Prefer to look first? Clone that same commit and run the installer from the checkout, which then installs from that folder:

```bash
git clone https://github.com/dpetrariu/omamich.git
cd omamich
git checkout --detach ace05032e66e5712f05500a71612187e1b23a7c7
./install.sh
```
<!-- install:end -->

The installer checks out that commit into `~/.local/share/omamich-plugin`, downloads the backend built for your machine, adds the plugin to Omarchy with its bar icon and an "Upload to Immich" entry for your file manager, and restarts the shell. The backend is used only if it matches the checksums committed in this repository, both the archive's and the binary's inside it; if none can be installed, the installer stops and says so. An update puts the whole new version together in a folder of its own and swaps it in only once it is complete, so one that stops, for whatever reason, leaves the version you had exactly as it was. The plugin's folder is the installer's own and the old one is removed whole on an update, so keep nothing of yours in it; one the installer can see is not as it left it (edited or added files, commits of your own) is not replaced: the installer says so and stops. Nothing is compiled and no package is installed unless you run it with `--build`, which builds the backend from source and installs a C compiler and Rust if they are missing (pacman then asks for your password). The one case apart: `./install.sh` run inside a checkout whose backend you built there yourself builds it again, with the tools already on the computer and without installing any.

Already have Omarchy's plugin manager in mind? `omarchy plugin add https://github.com/dpetrariu/omamich.git --enable` works too: the first time the shell loads the plugin, Omamich downloads its backend by itself (at most 64 MiB and five minutes; anything larger or slower is dropped before it is checked). The installer additionally sets up the launcher and file-manager entries.

On every start Omamich compares its backend with the committed checksum before running it. A backend that does not match, whether an older version or a file from somewhere else, is not run; the pinned build is downloaded in its place. (The one exception is a backend you built on this computer, with `install.sh --build` or `make install`: that is noted as your own build and runs as it is.) The check has to succeed to count: if the checksums cannot be read or compared, nothing is run.

The launcher entries and the icon go into `~/.local/share`. If files of your own already have those names, or you edited the ones Omamich put there, they are left as they are: Omamich updates and removes only files it wrote that have not changed since.

### First start

Click the photos icon in the bar. Enter your Immich address (for example `http://192.168.1.10:2283` or `https://photos.example.com`) and an API key: in Immich, click your profile picture → **Account Settings** → **API Keys** → **New API Key**. If [Mimick](https://github.com/nicx17/mimick) is set up on the computer, **Use Mimick's** takes over its server and key in one click. The key is stored in your keyring; on a computer without one, in a file only you can read under `~/.config/omamich`.

To open Omamich from the keyboard, add a binding to `~/.config/hypr/bindings.lua`:

```lua
o.bind("SUPER + SHIFT + I", "Omamich", "omarchy shell shell toggle dpetrariu.omamich '{}'")
```

Folder sync starts switched off; turn it on and add folders under **Folder sync**.

### Update

Run the install lines again, taken from the newest README: each release has its own, naming its commit. They move the same folder to that release, fetch its backend and restart the shell. In a checkout of your own, `git pull` and run `./install.sh`. If you installed with `omarchy plugin add`, `omarchy plugin update dpetrariu.omamich` works as well; the new backend is downloaded the next time the shell loads the plugin.

### Uninstall

```bash
~/.local/share/omamich-plugin/scripts/uninstall.sh          # keeps your settings
~/.local/share/omamich-plugin/scripts/uninstall.sh --purge  # also removes settings, cache and the saved key
```

Use the path of your checkout if you installed from one. Nothing in your Immich library is touched either way.

### API key permissions

`all` makes every feature work. For a read-only viewer, `user.read`, `asset.read`, `asset.view`, `asset.download`, `album.read`, `person.read`, `tag.read`, `userPreference.read`, `server.about` and `asset.statistics` are enough. Folder sync additionally needs `asset.upload`, `asset.update`, `album.create` and `albumAsset.create`. An action the key may not do says so instead of failing silently.

## Keys

Press `?` in the window for the full sheet. The essentials: `h j k l` move, `enter` view, `esc` back, `space` select, `f` favourite, `a` archive, `d` trash, `Shift+A` add to album, `t` tag, `s` share, `Shift+D` download, `i` details, `/` search, `Alt+1…0` sidebar sections, `Ctrl+,` settings, `Ctrl+Y` folder sync.

Scripts and keybindings can move around (never change anything) over IPC: `omarchy-shell shell call dpetrariu.omamich navigate next`, `… navigate go:people`, `… navigate search:sunset`.

## Development

Work from a checkout installed with `./install.sh`; the plugin is a link to it, so edits are live after `omarchy restart shell`.

```bash
make test        # Rust unit tests; sync, library and off-screen UI end-to-end tests against a mock Immich; UI logic tests
make install     # rebuild bin/omamich
omarchy restart shell   # the shell caches QML; restart it after UI edits
qs log -i "$(ls -t /run/user/$UID/quickshell/by-id/ | head -1)" -f | grep omamich
```

A backend built in the checkout with `make install` is treated as your own: the plugin uses it and never downloads one over it. `./install.sh --build` from a checkout builds from source; plain `./install.sh` there rebuilds with the tools you already have and never installs any.

Releases: `scripts/release.sh 0.2.0` bumps the version in `Cargo.toml` and `manifest.json`, tags and pushes the tag; the Release workflow tests, builds the x86_64 and ARM backends and attaches them to a draft release; the script checks them, commits their checksums to `backend.sha256`, pushes `main` and only then publishes the release. A published release is never replaced. CI runs the unit, sync, library and UI-logic tests on every push.

`OMAMICH_HOME=/tmp/x omamich serve` runs a backend with its own config, data and cache, and never touches the keyring. The end-to-end tests use this with `tests/mock_immich.py`, so they never touch a real library.

The README's screenshots are taken off-screen against the mock server, serving photos from Wikimedia Commons (licences checked, credits written):

```bash
python3 tools/showcase/fetch.py ~/.cache/omamich-showcase
python3 tools/showcase/screenshots.py target/debug/omamich ~/.cache/omamich-showcase docs/images
```

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for how the pieces fit.

## Credits and licence

Omamich's features follow [Mimick](https://github.com/nicx17/mimick) (GPL-3.0), and its structure and interface principles follow [Omamail](https://github.com/huacnlee/omamail) (MIT). Omamich is licensed under the GNU General Public License v3.0 or later.

The icon (`ui/assets/icon.svg`, and the mark in `ui/lib/Mark.js`) combines the `image-multiple-outline` glyph from [Material Design Icons](https://pictogrammers.com/library/mdi/) (Apache-2.0) with the [Immich logo](https://github.com/immich-app/immich/tree/main/design) from the Immich project. Not affiliated with Immich.
