# Omamich — working agreements

Omamich is an Immich client built as an Omarchy shell plugin, following the structure and interface principles of [Omamail](https://github.com/huacnlee/omamail) and the feature set of [Mimick](https://github.com/nicx17/mimick). Read `README.md` for what it does and `docs/ARCHITECTURE.md` for how the pieces fit before changing anything.

## Shape of the code

- `src/` — Rust backend, `omamich serve`, JSON-RPC 2.0 over stdin/stdout (one JSON object per line). `methods.rs` is the only method table; `library.rs` library calls; `local.rs` files on this computer; `media.rs` the token-guarded 127.0.0.1 media proxy; `sync/` folder sync; `immich/` the HTTP client.
- `ui/` — QML loaded by the Omarchy shell (Quickshell). `Service.qml` lives as long as the shell and owns the backend and shared state; `Panel.qml` is what the shell loads for the window: it holds `App.qml` and has only `open`, `close` and `navigate`, because the shell lets any program call a function of that item by name (so nothing that marks, plays or changes anything may ever be a function there); `App.qml` is the window and owns navigation, key context and every photo action; `views/` draw and report; `components/` are reusable; `lib/*.js` and `keys/Keymap.js` hold testable logic.
- `tests/` — `mock_immich.py` (in-memory Immich, `--seed` for a synthetic library), `sync_e2e.py`, `library_e2e.py`, `ui_e2e.py` (the real window off-screen), `ui_logic.js`, plus `tests/ui/shell.qml`, a stand-in shell for the UI test.

## Rules that protect people's photos

- **Never send a write to a real Immich server while developing or testing.** A configured key may have full permissions (the maintainer's does). Read-only `GET`s and searches against a real server are fine for checking API shapes; every change is tested against `tests/mock_immich.py`.
- **Never type synthetic keys into a window connected to a real library** (`wtype` and similar). Their keymap is not applied reliably; a test once sent `1` (rate) instead of `l`. Drive the window with `omarchy-shell shell call dpetrariu.omamich navigate <id>`, which refuses anything that changes the library, or use the off-screen harness.
- **Do not screenshot or drive the person's desktop while they are using it.** Prefer `tests/ui_e2e.py`, which renders off-screen.
- Sync deletion mirroring stays off by default and must keep its guards: skip unreadable folders and walks with errors; treat only `try_exists() == Ok(false)` as gone; refuse mass deletions (`mass_deletion`); key album snapshots by folder *and* album; forget records when a folder's path changes; wait (without holding a worker) until the folder's scans and uploads settle; restore an Immich asset found in the trash rather than linking to it. Every one of these has a regression test in `sync_e2e.py`.
- A file is never written over, and nothing is read without a limit. Album downloads go into a temporary file of their own (random name, made exclusively) and take the first free name with a move that cannot replace (`files::publish_unique`); the trash is entered the same way. A mirrored album removal trashes the local file only if it still has the size, date and SHA-1 recorded when it was downloaded (`downloaded_file`), and moves only that file: the move is checked by what arrived in the trash (`files::Seen`, `move_seen_noreplace`), and a file that took the name meanwhile goes back; and an album that answers empty where it held more than three photos trashes nothing (`album_emptied`). Every response body goes through `immich::read_body` (a byte limit and a deadline); downloads stop when the server goes quiet, sends more than it announced, or the drive drops below `SPACE_FLOOR`. `tests/sync_e2e.py` has a case for each guard; keep them when touching this code.
- Test processes get their own `OMAMICH_HOME` (config, data, cache, and no keyring) and `XDG_DATA_HOME` (desktop trash). Never run `omamich serve` against the real config in a test.
- Keys that change the library never auto-repeat (`changes: true` in `Keymap.js`); the confirm dialog focuses Cancel.

## Development loop

```bash
make test                       # everything: Rust, sync/library/UI end-to-end, UI logic
make install                    # rebuild bin/omamich (the plugin runs this binary)
./install.sh --build            # first time (and to update): build, link into Omarchy, enable, restart the shell
omarchy restart shell           # the shell caches QML; restart after UI edits
OMAMICH_UI_SHOTS=/tmp/shots python3 tests/ui_e2e.py target/debug/omamich   # keep screenshots
```

Rust comes from mise: prefix cargo with `mise exec rust@latest cmake@latest --` (or pass `CARGO=` to make).

- **Look at the screenshots** the UI test leaves in `$OMAMICH_UI_SHOTS`; passing assertions do not prove a view looks right (a favourite heart on every local file passed until someone looked).
- After a UI run, list the remaining warnings in the harness log (`/tmp/omamich-ui-*/qs.log`) and fix anything mentioning `omamich` — `ui_e2e.py` fails on TypeError, ReferenceError, "Unable to assign", "Cannot assign" and binding loops, but read the rest too.
- `qmllint -I /usr/lib/qt6/qml <file>` catches syntax errors before a slow UI run; unresolved `qs.*` imports are expected noise.
- `pkill -f <pattern>` matches the shell command running it; use a bracket (`pkill -f "[q]s -p ..."`) or `pkill -x`.
- Real-shell logs: `qs log -i "$(ls -t /run/user/$UID/quickshell/by-id/ | head -1)"`. Hyprland here takes Lua dispatchers: `hyprctl dispatch "hl.dsp.window.float({ action = 'on', window = 'address:0x…' })"`.

## QML pitfalls met here

- A child binding `theme: theme` binds to itself; App's Theme has id `appTheme`.
- An `id` shadows a property of the same name everywhere in that file: a `Component { id: albumPage }` made the `albumPage` property always set, so every photo menu offered "Use as album cover". Page components are `…PageView`.
- A `signal xChanged` clashes with property `x`'s change signal and stops the file loading; two functions with one name do too. The UI test catches both because the window never comes up.
- Name clashes with `QtQuick.Controls`: import it as `QQC`; our popup is `PopupMenu`, our modal is `Sheet`.
- A binding that can yield `undefined` for a bool leaves the property at its default (`visible` stays `true`): compare with `=== true`.
- Inside `onFooChanged`, other bindings that depend on `foo` may not have updated yet; compute from `foo` directly.
- Callbacks from `service.call` can arrive after a view is destroyed: every one starts with `if (!root) return`. Deferred work uses a child `Timer` (dies with the view), not `Qt.callLater(fn)`.
- Arrays passed through `var` signal arguments become sequences (`Array.isArray` is false); `var` properties keep real arrays.
- Quickshell windows take their size only at creation; off-screen tests use `app.narrowOverride` instead of resizing.

## Design principles (from Omamail)

- All colours and sizes come from the Omarchy theme through `components/Theme.qml`; secondary text mixes foreground toward background. Never convey state by colour alone.
- One key table (`keys/Keymap.js`) drives shortcuts, the status-bar hints and the `?` sheet. Text-entry contexts bind no bare letters.
- Actions that open another surface end in `...`. Labels say their real scope. Destructive actions use the urgent colour and confirm; reversible ones offer Undo.
- Untrusted text (server data, file names) renders as `Text.PlainText`. Ids are validated as UUIDs before reaching a URL; the API key never reaches QML.

## Releases and the backend binary

- The plugin runs `bin/omamich` only if it can account for it, and finds out **without running it**. `backend.sha256` holds two committed checksums per build: the release archive's and the binary's inside it. On start, and again before the backend is restarted after it stopped, `Service.qml` runs `scripts/fetch-backend.sh --check`, which compares `bin/omamich` with the binary's checksum and answers twice, with a line and a status that must agree: `omamich-backend: pinned <version>` and `0` (the pinned build), `omamich-backend: built-here` and `10` (a build made on this computer), `omamich-backend: absent` and `1` (missing or anything else: never executed; `scripts/fetch-backend.sh` downloads `omamich-<version>-linux-<arch>.tar.gz` from the `v<version>` release in its place). Anything else is a failure to find out and is treated as one: the script leaves only through `finish`, and a step that fails on the way (an unreadable file, a tool that stops) ends it with `70`, never with a status that reads as a yes. **The answer does not start the backend.** `Service.qml` and `Backend.qml` always start it through `scripts/fetch-backend.sh --run`, which makes the same comparison and `exec`s `bin/omamich` only when it holds (`97` otherwise), so a misread answer cannot run an unchecked file. The download is bounded first: at most 64 MiB (`OMAMICH_FETCH_MAX_BYTES`, enforced with curl's `--max-filesize` and a `ulimit -f` that also covers the `gh` fallback) and 300 seconds in total (`OMAMICH_FETCH_MAX_SECONDS`), and `Service.qml` stops a fetch still running 15 seconds past that. Then the archive must match its committed checksum and the binary in it the binary's (never the release's own `SHA256SUMS`, which whoever could replace the archive could replace too). The script never runs the backend. A version with no lines there is not downloaded.
- A build made here is recognised by `bin/.built-here`, which `make install` writes with the checksum of what it built; a backend that still matches it is asked for its version and never overwritten by the plugin (a `target/` folder means nothing any more). `OMAMICH_BIN` names a backend to run as it is, but only under the tests' shell (`tests/ui/shell.qml` hands it to the service as `developmentExecutable`); the installed plugin reads no environment variable that changes which backend runs. After changing Rust code, **`make install`**, not a bare `cargo build` plus copy, or the plugin will replace your binary with the release.
- `install.sh` installs packages (with `sudo`) only for `--build`. Without it, it installs the pinned prebuilt backend or stops; in a checkout whose backend was built there (the note still matches the binary) it rebuilds with the tools already present, or stops and says to pass `--build`. An update is all or nothing: the commit is fetched, its own `backend.sha256` read from it, and the backend downloaded into a temporary folder and compared with that pin by `install.sh` itself, all before the working tree moves; anything that fails later puts the previous commit back (or removes the folder a first install made). `tests/install_e2e.py` covers updates that fail before the code moves (an unpinned commit, a missing commit, a missing download) and a `--build` update whose build stops after writing into `bin/`: the backend and its `.built-here` note that were there are set aside before the build and come back with the commit. `make install` itself renames the new backend and its note into place, the old note removed first, so a build stopped half-way leaves a backend without a note (not run), never one with another's. `OMAMICH_DIR` naming some other git repository is refused: only a checkout whose `manifest.json` carries this plugin's id is ever moved. The README's install lines fetch `install.sh` from an exact commit, check its SHA-256 and pass that commit as `OMAMICH_COMMIT`; `scripts/install-lines.sh` writes them and `tests/install_e2e.py` checks they match the commit they name.
- Launcher files in the person's data folder (`omamich.desktop`, `omamich-upload.desktop`, the icon) go through `scripts/install-launcher.sh`, which replaces or removes a file only if Omamich wrote it and it is unchanged, judged on the file itself after it was taken out of its place with one rename (so an edit saved between the look and the write is never lost; a file that turns out not to be ours goes straight back), puts the new file only into a free name, and stages through folders it made itself (`mktemp -d`), never through a fixed name: its checksum is in `~/.local/share/omamich/launcher.sha256`, or it equals a version listed in `setup/shipped.sha256`. **When `setup/*.desktop` or `ui/assets/icon.svg` changes, add the new checksum to `setup/shipped.sha256`** (`tests/launcher_e2e.py` fails otherwise) and never remove a line.
- Cut a release with `scripts/release.sh X.Y.Z` from a clean, pushed `main`. It commits the version bump and pushes it as the tag `build-vX.Y.Z` only; `.github/workflows/release.yml` builds from that tag and attaches the archives to a **draft** release `vX.Y.Z`. The script then checks the archives, commits their checksums and the binaries' to `backend.sha256`, tags **that** commit `vX.Y.Z` (so the release tag holds the checksums of its own backends), writes the install lines naming that commit into `README.md` in a third commit, pushes the tag, publishes the draft, and pushes `main` last. `main` never names a version whose backend is not pinned (`scripts/release.sh --pin X.Y.Z` finishes an interrupted run). The workflow refuses a tag that disagrees with `Cargo.toml` or `manifest.json`, runs the unit tests, builds on `ubuntu-22.04` and `ubuntu-22.04-arm` (old glibc so the binaries run on any current Arch, and without a build cache); it never replaces a release that already exists, draft or published, so a fix ships as a new version. `ci.yml` runs on every push. Workflow actions are pinned to commit SHAs.

## How a feature is added

1. Backend method in `src/` with input validation, registered in `methods.rs`; unit tests for pure logic.
2. Mock support in `tests/mock_immich.py` that mirrors Immich's real behaviour (check the real API shape with a read-only call first).
3. A backend end-to-end check (`library_e2e.py` or `sync_e2e.py`), including refusals of bad input.
4. The UI, then a scenario in `ui_e2e.py` that drives it through `testHooks` and asserts on the mock's `/_state`.
5. `make test`, read the screenshots and the harness log, update `README.md`, commit with a message that says what changed and why.

For a wider change, get a fresh-eyes review from a separate agent focused on data loss, security and QML runtime errors; the first review here found two ways sync could have emptied a library.
