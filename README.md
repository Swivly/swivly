# Swivly

A small desktop browser written in Rust. It does not ship a browser engine.
It uses the webview that your system already has (WebView2 on Windows,
WebKit on macOS, WebKitGTK on Linux), so the download is small and pages
use the same renderer as other apps on your machine.

## What it does now

- The Swivly icon shows on the Windows taskbar and in the window switcher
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
| `background` | `aurora` | `aurora`, `waves`, `drift`, `none` (new tab page) |
| `searchEngine` | `bing` | `bing`, `duckduckgo`, `google`, `brave`, `startpage` |
| `homepage` | `newtab` | `newtab` or a URL |
| `restoreSession` | `true` | Reopen tabs on start |

## Own engine (preview)

Swivly has a small page renderer of its own in `src/engine.rs`. It does not
use WebView2 or any other webview. It has its own:

- HTML parser (tags, attributes, text, comments, common entities, simple
  auto-closing for p and li)
- CSS parser (class, id, tag, and descendant selectors; `<style>` and inline
  styles; color, background, font size and weight, italic, underline,
  text-align, margin, padding, border, display)
- layout (block flow, inline words with line wrap, lists, alignment)
- painter (draws the layout on a plain window; system text functions draw
  the letters)

Open it in Settings -> Own engine (preview):

- **Open demo page** loads a built-in test page (`assets/engine/demo.html`).
- **Open this tab in the engine** loads the URL of the current tab.

You can also start the engine from a terminal: `swivly --engine` opens the
demo page, and `swivly --engine https://example.com` opens that URL.

In the engine window, click links to move to another page and use the mouse
wheel to scroll. Pages are fetched over HTTP and HTTPS. Network access uses
the `ureq` library (not a webview).

What it does NOT do yet: JavaScript, images, tables, forms, `position`,
flexbox, grid, float, media queries, cookies, and tabs. It is a starting
point and will grow one part at a time. The normal Swivly tabs still use
WebView2 and work as before.

## Extensions

Extensions are plain folders in `%APPDATA%\Swivly\extensions\`. Each folder
has a `manifest.json` and its scripts:

```json
{
  "name": "Dark scrollbars",
  "version": "1.0",
  "description": "Makes scrollbars dark on every site.",
  "js": ["content.js"],
  "css": ["style.css"],
  "runAt": "end"
}
```

- `js` and `css` list files in the same folder. `css` is added to the page
  head when the page is ready. `js` runs as soon as the page starts, or on
  `DOMContentLoaded` when `runAt` is `end`.
- In Settings, turn each extension on or off with its checkbox, or press
  "Open extensions folder" to reach the folder.
- A change applies to new tabs. Restart Swivly to load it in tabs that are
  already open.
- These are simple content scripts. Chrome Web Store extensions do not work.
- An extension can read and change every page you open. Only add ones you
  trust.

## New tab background

Settings -> New tab background has four choices: Aurora (two soft color
blobs that slowly drift), Waves (a slow moving light band), Drift (small
dots moving up), and Plain. Animation stops if Windows "Show animations"
is off.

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
