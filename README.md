# HTML Live Server for Zed

Serves your project on a local port and reloads the browser when you save.

## Install (dev extension)

1. Clone this repository. Building the extension needs Rust installed through `rustup`.
2. In Zed, run `zed: install dev extension` from the command palette and pick the folder.

The extension downloads the server from this repository's releases (Linux, macOS and Windows, x86_64 and aarch64). To use your own build instead, run `cargo install --path server`; an `html-live-server` on your `PATH` takes precedence.

## Use

Open an HTML file, right-click, choose **Show Code Actions** (or press `Ctrl+.`), then **Open with Live Server**. **Stop Live Server** appears in the same menu.

## Settings

```json
{
  "lsp": {
    "html-live-server": {
      "initialization_options": { "port": 5500, "network": false }
    }
  }
}
```

- `port`: first port to try. The next free one is used if it is busy.
- `network`: `true` lets other devices on your network reach the server. They can then read **every file in the project**.

Restart the language server after changing settings.
