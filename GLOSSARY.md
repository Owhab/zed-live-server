# Live Server Extension

A Zed extension that serves a project's HTML pages to the browser and refreshes them as files are saved.

## Language

**Live Server**:
The local web server the extension runs to show a project's pages in the browser.
_Avoid_: preview server, dev server

**Served Root**:
The folder whose contents the Live Server makes reachable, always the project root.
_Avoid_: web root, document root

**Open Action**:
The code action "Open with Live Server", which opens the current HTML file in the browser.
_Avoid_: context menu item, command, run

**Reload**:
The browser refreshing its view because a file under the Served Root was saved.
_Avoid_: hot reload, live preview
