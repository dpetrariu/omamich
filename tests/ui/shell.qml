import QtQuick
import Quickshell
import Quickshell.Io

// A stand-in Omarchy shell for the off-screen UI tests: it loads Omamich's
// real Service and App, hands them a minimal shell API, and exposes an IPC
// target the test script drives. Run only against the mock Immich.
ShellRoot {
  id: root

  readonly property string ui: Quickshell.env("OMAMICH_UI")
  readonly property var app: appLoader.item ? appLoader.item.inner : null
  readonly property var service: serviceLoader.item

  QtObject {
    id: shellApi
    function summon(id, payload) { if (appLoader.item) appLoader.item.open(payload); return true }
    function hide(id) { if (appLoader.item) appLoader.item.close(); return true }
    function toggle(id, payload) { return summon(id, payload) }
    function serviceFor(id) { return serviceLoader.item }
  }

  Loader {
    id: serviceLoader
    // The backend under test is handed over here, before the service starts.
    Component.onCompleted: setSource("file://" + root.ui + "/Service.qml", { developmentExecutable: Quickshell.env("OMAMICH_BIN") || "" })
    onLoaded: {
      item.shell = shellApi
      item.manifest = { id: "dpetrariu.omamich", version: Quickshell.env("OMAMICH_VERSION") || "test" }
    }
  }

  Loader {
    id: appLoader
    active: serviceLoader.status === Loader.Ready
    source: "file://" + root.ui + "/Panel.qml"
    onLoaded: {
      item.shell = shellApi
      item.manifest = { id: "dpetrariu.omamich" }
      item.service = serviceLoader.item
      item.open("{}")
    }
  }

  IpcHandler {
    target: "test"
    function ready(): string { return root.app && root.service && root.service.ready ? "yes" : "no" }
    function nav(id: string): string { return root.app.navigate(id) }
    // What a program outside can call on the panel: is NAME a function there?
    function panel(name: string): string { return typeof appLoader.item[name] }
    function key(id: string): string { root.app.runShortcut(id, id); return "ok" }
    function shot(path: string): string { return root.app.screenshot(path) }
    // Evaluate an expression with `app`, `service` and `hooks` in scope.
    function js(code: string): string {
      try {
        var f = new Function("app", "service", "hooks", "return (" + code + ")")
        var r = f(root.app, root.service, root.app ? root.app.testHooks : null)
        return typeof r === "object" ? JSON.stringify(r) : String(r)
      } catch (e) {
        return "error: " + e
      }
    }
  }
}
