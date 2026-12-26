# Swivly

A small desktop browser written in Rust. It does not ship a browser engine.
It uses the webview that your system already has (WebView2 on Windows,
WebKit on macOS, WebKitGTK on Linux), so the download is small and pages
use the same renderer as other apps on your machine.

## What it does now

- Tabs with favicons: open, close, switch, middle-click to close
- Address bar with a padlock icon, a favorites star, and search
- Favorites bar under the toolbar, and favorite tiles on the new tab page
- New tab page with a greeting, search box, and your favorite sites
- Home button, back, forward, reload, and a thin loading line while pages load
- `window.open` and `target="_blank"` open in a new tab
- Your open tabs come back on the next start
- Settings: Dark, Light, Forest, or a custom theme, accent color, corner
  radius, search engine, home page, session restore, and a favorites list
- Settings and favorites are plain JSON files, so you can edit them by hand

Shortcuts work on every page: `Ctrl+T` new tab, `Ctrl+W` close tab,
`Ctrl+L` address bar, `Ctrl+R` reload, `Ctrl+D` favorite, `Ctrl+Tab`
next tab, `Ctrl+,` settings.

## Run it

You need Rust (stable) and a C linker (on Windows: Visual Studio Build Tools).

```bash
cargo run --release
```

The first build downloads and compiles the dependencies. After that the
build is quick.

## Where things live

```
src/main.rs            window, tabs, settings, bookmarks, IPC
assets/ui/index.html   the browser UI: tabs, toolbar, favorites bar, new tab page, settings
assets/branding/       logo files
```

Tab pages are child webviews placed under the UI. The UI and the Rust side
talk over `window.ipc.postMessage` with small JSON messages, and Rust sends
state back with `window.__swivlyState(...)`. A small script injected into
each page forwards the keyboard shortcuts.

## Files in the app data folder

(Windows: `%APPDATA%\Swivly\`)

- `settings.json` — look and browser settings
- `bookmarks.json` — favorites (title and URL)
- `session.json` — open tabs from the last run

| Setting | Default | Notes |
| --- | --- | --- |
| `theme` | `graphite` | `graphite` (Dark), `paper` (Light), `forest`, `custom` |
| `accent` | `#4a9eff` | Any `#rrggbb` color |
| `radius` | `8` | Pixels, 0 to 20 |
| `customBg`, `customSurface`, `customText` | dark grays | Used by the `custom` theme |
| `searchEngine` | `bing` | `bing`, `duckduckgo`, `google`, `brave`, `startpage` |
| `homepage` | `newtab` | `newtab` or a URL |
| `restoreSession` | `true` | Reopen tabs on start |

## Window frame

The window has no system title bar. The tab strip is the top bar: drag it
to move the window, double-click it to maximize, and use the minimize,
maximize, and close buttons on the right. Drag any window edge or corner to
resize. Windows 11 Snap Layouts do not show on hover over the maximize
button yet.

## Not done yet

- No error page. When a page fails, WebView2 shows its own error screen.
- No history, downloads, tab context menu, or stop button yet.
- Tabs use the site's `favicon.ico`; sites that serve another icon fall back
  to a letter.
- Only tested on Windows.

## License

MIT. See [LICENSE](LICENSE).
