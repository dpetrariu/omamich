import QtQuick
import Quickshell
import Quickshell.Io
import "backend"
import "lib/Format.js" as Format

// Lives as long as the shell does. Owns the backend process, the settings,
// folder-sync status and the library lists every view shares, so the window
// opens onto data it already has and sync runs while the window is shut.
Item {
  id: root

  visible: false
  width: 0
  height: 0

  // Injected by the shell. Settings arrive later from the bar widget.
  property var shell: null
  property var manifest: null
  property var pluginRegistry: null
  property var barWidgetRegistry: null

  readonly property string pluginDir: decodeURIComponent(String(Qt.resolvedUrl("..")).replace(/^file:\/\//, "")).replace(/\/$/, "")
  // Set only by the tests' own shell (tests/ui/shell.qml, from OMAMICH_BIN):
  // a backend to run as it is. The installed plugin reads no such setting
  // from anywhere, so nothing outside can switch the check below off.
  property string developmentExecutable: ""
  readonly property string executable: developmentExecutable || (pluginDir + "/bin/omamich")
  readonly property string version: manifest && manifest.version ? String(manifest.version) : "0.1.0"

  // ---------------------------------------------------------------- backend

  // The plugin runs only a backend it can account for, and finds out without
  // running it: scripts/fetch-backend.sh --check compares bin/omamich with the
  // checksum committed in backend.sha256 for this version. A missing file, an
  // older version or anything else is never executed; the pinned build is
  // downloaded in its place. The one exception is a build made on this
  // computer, which `make install` marks with its own checksum: that is the
  // person's own, is asked for its version and never replaced. OMAMICH_BIN
  // (tests, development) names a backend to run as it is.
  //
  // The check answers on two channels, a line of text and the exit status,
  // and is believed only when both say the same thing; a check that failed
  // to find out is a failure here, never a yes.
  //
  // And the answer is not what starts the backend. It only decides what this
  // file shows and whether to download. The backend is always started
  // through scripts/fetch-backend.sh --run, which makes the comparison itself
  // and runs bin/omamich only when it holds: on the first start, on every
  // restart after a crash, and for the version question to a build made here.
  readonly property bool developmentBinary: developmentExecutable !== ""
  readonly property string checkScript: pluginDir + "/scripts/fetch-backend.sh"
  // How bin/omamich is run: checked first, by the script, in one step.
  function checkedCommand(args) {
    return developmentBinary ? [executable].concat(args) : ["bash", checkScript, "--run"].concat(args)
  }
  property string backendState: "checking"   // checking | downloading | ready | failed | outdated
  property string backendMessage: ""
  property string binaryVersion: ""
  // bin/omamich is a build made on this computer (make install).
  property bool devCheckout: false
  // Set once a download has finished, so a backend that still does not match
  // afterwards is reported instead of downloaded again and again.
  property bool justFetched: false
  // The backend stopped and is due to start again once it has been checked.
  property bool restartPending: false
  readonly property bool binaryChecked: backendState !== "checking"
  readonly property bool binaryPresent: backendState === "ready"

  function checkBinary() {
    backendState = "checking"
    binaryVersion = ""
    // A Process whose program does not exist never reports an exit, so the
    // override is looked for before it is run; the check script is run by
    // bash, which is always there.
    if (developmentBinary) existsProbe.running = true
    else pinProbe.running = true
  }

  function fetchBinary() {
    backendState = "downloading"
    backendMessage = ""
    fetcher.running = true
  }

  // The backend may run: start it again if it was waiting for the check.
  function backendChecked() {
    if (!restartPending) return
    restartPending = false
    rustBackend.launch()
  }

  // scripts/fetch-backend.sh limits its own download to this many seconds
  // (and to a size). The watchdog below is the outer guard: if the script is
  // still running a little after that, it is stopped and the download fails.
  readonly property int fetchMaxSeconds: {
    var n = parseInt(Quickshell.env("OMAMICH_FETCH_MAX_SECONDS") || "", 10)
    return n > 0 ? n : 300
  }

  Timer {
    id: fetchWatchdog
    interval: (root.fetchMaxSeconds + 15) * 1000
    running: fetcher.running
    onTriggered: {
      root.backendMessage = "Downloading the backend took longer than " + root.fetchMaxSeconds + " seconds; giving up"
      root.backendState = "failed"
      fetcher.running = false
    }
  }

  // Is bin/omamich the build pinned for this version, or one made here? The
  // script reads the file and compares checksums; it runs nothing. Each
  // answer is a line and a status that must agree (see the script).
  Process {
    id: pinProbe
    property string answer: ""
    command: ["bash", root.checkScript, "--check", root.version]
    onStarted: answer = ""
    stdout: SplitParser {
      onRead: data => pinProbe.answer = String(data).trim()
    }
    stderr: SplitParser {
      onRead: data => root.backendMessage = String(data)
    }
    onExited: function(code) {
      var fetched = root.justFetched
      root.justFetched = false
      var said = pinProbe.answer
      pinProbe.answer = ""
      var pinned = code === 0 && said === "omamich-backend: pinned " + root.version
      var builtHere = code === 10 && said === "omamich-backend: built-here"
      var absent = code === 1 && said === "omamich-backend: absent"
      root.devCheckout = builtHere
      if (pinned) {
        root.binaryVersion = root.version
        root.backendMessage = ""
        root.backendState = "ready"
        root.backendChecked()
      } else if (builtHere) {
        versionProbe.running = true
      } else if (!absent) {
        // No checksum for this version, no build for this machine, or the
        // check itself failed. Nothing is run and nothing is downloaded.
        root.backendState = "failed"
        if (!root.backendMessage) root.backendMessage = "The backend could not be checked (" + code + ")"
      } else if (fetched) {
        root.backendState = "failed"
        root.backendMessage = "The downloaded backend does not match the checksum in backend.sha256"
      } else {
        root.fetchBinary()
      }
    }
  }

  // OMAMICH_BIN: is the file there at all?
  Process {
    id: existsProbe
    command: ["test", "-x", root.executable]
    onExited: function(code) {
      if (code === 0) {
        versionProbe.running = true
      } else {
        root.backendState = "failed"
        root.backendMessage = "OMAMICH_BIN does not exist: " + root.executable
      }
    }
  }

  // A build made here, or OMAMICH_BIN: ask it for its version. The build made
  // here is compared with its note once more by the script that runs it.
  Process {
    id: versionProbe
    command: root.checkedCommand(["version"])
    stdout: SplitParser {
      onRead: data => {
        var m = /^omamich (\S+) /.exec(String(data))
        if (m) root.binaryVersion = m[1]
      }
    }
    onExited: function(code) {
      if (root.developmentBinary) {
        root.backendState = code === 0 ? "ready" : "failed"
        root.backendMessage = code === 0 ? "" : "OMAMICH_BIN does not run: " + root.executable
      } else if (code === 0 && root.binaryVersion === root.version) {
        root.backendMessage = ""
        root.backendState = "ready"
      } else {
        // Say so, never replace it.
        root.backendState = code === 0 ? "outdated" : "failed"
        root.backendMessage = code === 0
          ? "The backend built here is " + root.binaryVersion + " but the plugin is " + root.version + "; run make install"
          : "The backend built here does not run; build it again: make install"
      }
      if (root.backendState !== "failed") root.backendChecked()
    }
  }

  Process {
    id: fetcher
    command: ["bash", root.checkScript, root.version]
    stderr: SplitParser {
      onRead: data => root.backendMessage = String(data)
    }
    onExited: function(code) {
      if (code === 0) {
        root.justFetched = true
        root.checkBinary()
        return
      }
      root.backendState = "failed"
      if (!root.backendMessage) root.backendMessage = "Downloading the backend failed (" + code + ")"
    }
  }

  readonly property alias backend: rustBackend
  Backend {
    id: rustBackend
    executable: root.backendState === "ready" || root.backendState === "outdated" ? root.executable : ""
    command: root.checkedCommand(["serve"])
    checkedRestarts: true
    // The backend stopped. Check the file again before it is run again.
    onRestartDue: {
      root.restartPending = true
      root.checkBinary()
    }
    onNotification: function(method, params) {
      if (method === "sync.changed") root.applySyncStatus(params)
      else if (method === "server.changed") root.refreshServer()
    }
  }
  readonly property bool ready: rustBackend.ready
  readonly property string mediaBase: rustBackend.info ? String(rustBackend.info.mediaBase) : ""

  function call(method, params, callback) {
    rustBackend.call(method, params || {}, callback)
  }

  onReadyChanged: if (ready) {
    loadSettings()
    refreshServer()
    refreshSync()
  }

  // ---------------------------------------------------------------- settings

  property var settings: ({})
  property bool hasKey: false
  property string keyStorage: ""
  property bool settingsLoaded: false
  readonly property bool configured: hasKey && !!settings && (!!settings.serverUrl || !!settings.externalUrl)
  readonly property var uiPrefs: settings && settings.ui ? settings.ui : ({})

  function applySettingsResponse(result) {
    if (!result) return
    settings = result.settings || ({})
    hasKey = result.hasKey === true
    keyStorage = String(result.keyStorage || "")
    settingsLoaded = true
  }

  function loadSettings() {
    call("settings.get", {}, function(result, error) {
      if (!error) root.applySettingsResponse(result)
    })
  }

  function updateSettings(patch, callback) {
    call("settings.update", { patch: patch }, function(result, error) {
      if (!error) root.applySettingsResponse(result)
      if (typeof callback === "function") callback(result, error)
    })
  }

  // Window preferences are saved a moment after the last change.
  property var pendingPrefs: ({})
  function setPref(key, value) {
    var next = Object.assign({}, pendingPrefs)
    next[key] = value
    pendingPrefs = next
    var merged = Object.assign({}, settings)
    merged.ui = Object.assign({}, uiPrefs)
    merged.ui[key] = value
    settings = merged
    prefTimer.restart()
  }
  function pref(key, fallback) {
    var value = uiPrefs[key]
    return value === undefined || value === null ? fallback : value
  }
  Timer {
    id: prefTimer
    interval: 600
    onTriggered: {
      var patch = root.pendingPrefs
      root.pendingPrefs = ({})
      root.call("settings.update", { patch: { ui: patch } }, function() {})
    }
  }

  // Bar widget settings travel through here, since the shell hands them to
  // the widget and not to the service.
  property var barSettings: ({})
  readonly property bool showBarIcon: barSettings.showBarIcon !== false
  readonly property string notifySync: String(barSettings.notifySync || "Errors only")
  function applySettings(values) {
    barSettings = values || ({})
  }

  // ---------------------------------------------------------------- server

  property var overview: null
  property var statistics: null
  property string serverError: ""
  property bool serverLoading: false
  readonly property var user: overview ? overview.user : null
  readonly property var features: overview && overview.features ? overview.features : ({})
  readonly property string serverVersion: overview ? String(overview.version || "") : ""
  readonly property string route: overview && overview.route ? String(overview.route.route || "") : ""
  readonly property bool online: overview !== null && serverError === ""

  function refreshServer() {
    loadSettings()
    if (!configuredGuess()) {
      overview = null
      return
    }
    serverLoading = true
    call("server.overview", {}, function(result, error) {
      root.serverLoading = false
      if (error) {
        root.serverError = error.message
        return
      }
      root.serverError = ""
      root.overview = result
      root.libraryRevision++
      root.refreshStatistics()
    })
  }

  // Settings may not have arrived yet; the backend knows whether it has a key.
  function configuredGuess() {
    return rustBackend.info ? rustBackend.info.hasKey !== false || hasKey : hasKey
  }

  function refreshStatistics() {
    call("server.statistics", {}, function(result, error) {
      if (!error) root.statistics = result
    })
  }

  // Bumped whenever the library changed underneath the views, so they reload.
  property int libraryRevision: 0
  function libraryChanged() {
    libraryRevision++
    refreshStatistics()
    albumsStale = true
  }

  // ---------------------------------------------------------------- shared lists

  property var albums: []
  property bool albumsLoading: false
  property bool albumsStale: true
  property string albumsError: ""
  function loadAlbums(force) {
    if (albumsLoading || (!force && !albumsStale)) return
    albumsLoading = true
    call("albums.list", {}, function(result, error) {
      root.albumsLoading = false
      root.albumsError = error ? error.message : ""
      if (!error) {
        root.albums = result
        root.albumsStale = false
      }
    })
  }

  property var people: []
  property int peopleTotal: 0
  property bool peopleLoading: false
  property bool peopleLoaded: false
  property string peopleError: ""
  function loadPeople(force) {
    if (peopleLoading || (peopleLoaded && !force)) return
    peopleLoading = true
    call("people.list", { withHidden: true }, function(result, error) {
      root.peopleLoading = false
      root.peopleError = error ? error.message : ""
      if (!error) {
        root.people = result.people
        root.peopleTotal = result.total
        root.peopleLoaded = true
      }
    })
  }
  function patchPerson(person) {
    var next = people.slice()
    for (var i = 0; i < next.length; i++) if (next[i].id === person.id) next[i] = person
    people = next
  }

  property var places: []
  property bool placesLoading: false
  property bool placesLoaded: false
  property string placesError: ""
  function loadPlaces(force) {
    if (placesLoading || (placesLoaded && !force)) return
    placesLoading = true
    call("places.list", {}, function(result, error) {
      root.placesLoading = false
      root.placesError = error ? error.message : ""
      if (!error) {
        root.places = result
        root.placesLoaded = true
      }
    })
  }

  property var tags: []
  property bool tagsLoading: false
  function loadTags() {
    if (tagsLoading) return
    tagsLoading = true
    call("tags.list", {}, function(result, error) {
      root.tagsLoading = false
      if (!error) root.tags = result
    })
  }

  // ---------------------------------------------------------------- media

  function thumbUrl(id, size, version) {
    if (!mediaBase || !id) return ""
    return mediaBase + "/thumb/" + id + "?size=" + (size || "thumbnail") + "&v=" + Format.versionOf(version)
  }
  function personUrl(id, version) {
    return mediaBase && id ? mediaBase + "/person/" + id + "?v=" + Format.versionOf(version) : ""
  }
  function avatarUrl(id) {
    return mediaBase && id ? mediaBase + "/avatar/" + id : ""
  }
  function videoUrl(id) {
    return mediaBase && id ? mediaBase + "/video/" + id : ""
  }
  function originalUrl(id) {
    return mediaBase && id ? mediaBase + "/original/" + id : ""
  }

  // ---------------------------------------------------------------- sync

  property var syncStatus: null
  readonly property string syncPhase: syncStatus ? String(syncStatus.phase) : "disabled"
  readonly property bool syncBusy: ["uploading", "downloading", "scanning", "queued"].indexOf(syncPhase) >= 0
  readonly property bool syncAttention: !!syncStatus && (syncStatus.failed > 0 || syncStatus.offline === true)
  readonly property string syncSummary: Format.syncSummary(syncStatus)
  property int lastNotifiedUploads: -1
  property int lastNotifiedFailures: -1

  function applySyncStatus(status) {
    var previous = syncStatus
    syncStatus = status
    maybeNotify(previous, status)
  }

  function refreshSync() {
    call("sync.status", {}, function(result, error) {
      if (!error) root.applySyncStatus(result)
    })
  }

  // A batch finished, or something failed: say so on the desktop, once.
  function maybeNotify(previous, status) {
    if (!status || notifySync === "Off") return
    var failed = Number(status.failedSession || 0)
    if (lastNotifiedFailures < 0) lastNotifiedFailures = failed
    if (failed > lastNotifiedFailures) {
      lastNotifiedFailures = failed
      // A fixed line: the error's own text can quote the server, and a
      // command line is readable by every account on this computer.
      notify("Omamich could not upload a file", "See Sync for details")
    }
    var uploads = Number(status.uploaded || 0) + Number(status.downloaded || 0)
    if (lastNotifiedUploads < 0) lastNotifiedUploads = uploads
    var settled = previous && previous.phase !== "idle" && status.phase === "idle"
    if (notifySync === "Every batch" && settled && uploads > lastNotifiedUploads) {
      var count = uploads - lastNotifiedUploads
      lastNotifiedUploads = uploads
      notify("Omamich synced " + count + (count === 1 ? " photo" : " photos"), "Your folders are up to date")
    }
    if (settled && uploads > lastNotifiedUploads) lastNotifiedUploads = uploads
    if (settled) libraryChanged()
  }

  function notify(title, body) {
    Quickshell.execDetached(["notify-send", "--app-name=Omamich", "--icon=image-multiple", "--", title, body])
  }

  // ---------------------------------------------------------------- window

  property bool windowOpen: false
  function openWindow(payload) {
    if (shell && typeof shell.summon === "function") shell.summon("dpetrariu.omamich", JSON.stringify(payload || {}))
  }

  // After the shell has handed over the manifest, which carries the version.
  Component.onCompleted: Qt.callLater(function() { root.checkBinary() })
  Component.onDestruction: rustBackend.shutdown()
}
