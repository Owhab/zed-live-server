# Trigger the Live Server through a language server code action

Zed extensions cannot add editor context menu items or run long-lived processes from their sandboxed code. We therefore ship a native Rust binary that acts as both a language server and the web server, and expose "Open with Live Server" as a code action, reachable from right-click → Show Code Actions or `Ctrl+.`. We rejected a `tasks.json` task (needs per-user setup) and forking Zed (a true top-level menu item, but users would need a custom build).
