# Swivly

A small desktop browser written in Rust. It does not ship a browser engine.
It uses the webview that your system already has (WebView2 on Windows,
WebKit on macOS, WebKitGTK on Linux), so the download is small and pages
use the same renderer as other apps on your machine.

New to Swivly? Read the [user guide](docs/GUIDE.md). It shows how to
install Swivly, set it as your main browser, move your passwords and
extensions from Chrome, and search the web.

## What it does now

- Windows installer (per user, no admin rights) with Start menu and desktop
  shortcuts, an uninstaller, and entries so Windows lists Swivly as a
  default browser
- Links from other apps open in the open Swivly window
- Passwords: import a CSV from Chrome, Edge, or Firefox and fill logins on
  the same HTTPS site or localhost page. Plain HTTP pages never get a
  password. On Windows passwords are locked with DPAPI.
- Chrome and Edge extensions run in the WebView2 extension engine (content
  scripts, background workers, storage, tabs). Import installed extensions
  from Chrome or Edge in Settings -> Extensions.
- The Swivly icon shows on the Windows taskbar and in the window switcher
- Tabs with favicons: open, close, switch, middle-click to close
- Right-click a tab: duplicate, close, close others, close tabs to the right
- History page (Ctrl+H) with search and a clear button
- Downloads page (Ctrl+J) with the file path and an "Open Downloads folder" button
- Find on page bar (Ctrl+F): Enter for the next match, Shift+Enter for the
  one before, Esc to close
- Reopen a closed tab (Ctrl+Shift+T)
- Reorder tabs by dragging them in the tab strip
- Command bar (Ctrl+K): jump to a tab, search history and favorites, run
  actions, or type a new address
- Zoom per site (Ctrl+= bigger, Ctrl+- smaller, Ctrl+0 reset). The zoom is
  kept for each site.
- Export and import your settings and favorites (Settings -> Backup)
- Swivly account: the Account tab and account page say accounts are coming
  soon. The sync code and server are still in the repo for later.
- The session also saves when you open a page, so a crash keeps your tabs
- Address bar with a padlock icon, a favorites star, and search
- Favorites bar under the toolbar, and favorite tiles on the new tab page
- New tab page with a greeting, search box, and your favorite sites
- Home button, back, forward, reload, and a thin loading line while pages load
- `window.open` and `target="_blank"` open in a new tab
- Your open tabs come back on the next start
- Settings with tabs: Appearance (theme, background, accent color, corner
  radius), Browsing (search engine, home page, startup, favorites), Extensions,
  Account, and Advanced (own engine preview, backup, about)
- Settings and favorites are plain JSON files, so you can edit them by hand

Shortcuts: `Ctrl+T` new tab, `Ctrl+W` close tab, `Ctrl+Shift+T` reopen tab,
`Ctrl+L` address bar, `Ctrl+R` reload, `Ctrl+D` favorite, `Ctrl+Tab` next
tab, `Ctrl+F` find, `Ctrl+H` history, `Ctrl+J` downloads, `Ctrl+K` command
bar, `Ctrl+,` settings.
Zoom: `Ctrl+=`, `Ctrl+-`, `Ctrl+0`. Shortcuts work while you type in a
page or in a frame inside it. The built-in PDF viewer page does not pass
keys to Swivly, so click the toolbar or another tab to use them there.

## Install it

### Windows installer

Get `Swivly-Setup-0.1.0.exe` from the GitHub Releases page (or build it
below) and run it. It installs for your user in
`%LOCALAPPDATA%\Programs\Swivly`, with no admin rights. It adds a Start
menu shortcut, a desktop shortcut, an uninstaller, and the entries that
let Windows list Swivly in **Settings -> Apps -> Default apps**. Pick
Swivly as the default browser there.

To make the installer from the source, first build the app, then run NSIS:

```bat
cargo build --release
makensis /DAPP_VERSION=0.1.0 installer\swivly.nsi
```

The installer is written to `dist\Swivly-Setup-0.1.0.exe`. The GitHub
Actions workflow `.github/workflows/release.yml` does the same on Windows
and attaches the installer to a release when you push a tag like `v0.1.0`.

When Swivly is the default browser, a link clicked in another app opens in
the Swivly window that is already open. A second start sends the link to
that window.

### Run from the source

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
docs/GUIDE.md          the user guide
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
- `history.json` — visited pages (newest first, up to 300)
- `downloads.json` — recent downloads (up to 50)
- `zoom.json` — zoom level per site
- `backup.json` — written by Export, read by Import
- `passwords.json` — imported logins. On Windows the password field is
  locked to your user account with DPAPI. Other users and programs cannot
  read it.
- `webview2/` — WebView2 data (cookies, cache, and the extension list)
- `native-extensions.json` — which WebView2 profile extension belongs to
  which extension folder
- `extensions/` — your extension folders
- `chrome-extensions/` — copies of extensions imported from Chrome, Edge,
  Brave, and Chromium. Kept away from `extensions/` so upgrades keep them.
- `extensions.json` — which extensions are turned off
- `extension-sources.json` — the catalog source URLs (the Swivly catalog is the default)
- `account.json` — your account server, email, session token, and last sync time
  (your password is never saved)

| Setting | Default | Notes |
| --- | --- | --- |
| `theme` | `graphite` | `graphite` (Dark), `paper` (Light), `forest`, `custom` |
| `accent` | `#4a9eff` | Any `#rrggbb` color |
| `radius` | `8` | Pixels, 0 to 20 |
| `customBg`, `customSurface`, `customText` | dark grays | Used by the `custom` theme |
| `background` | `aurora` | `aurora`, `waves`, `drift`, `none` (new tab page) |
| `searchEngine` | `swivly` | `swivly`, `bing`, `duckduckgo`, `google`, `brave`, `startpage` |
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

It also reads `max-width` and `margin: auto`, so pages like example.com get
their centred column.

What it does NOT do yet: JavaScript, images, tables, forms, `position`,
flexbox, grid, float, media queries, cookies, `vh`/`vw` units, and tabs. It
is a starting point and will grow one part at a time. The normal Swivly
tabs still use WebView2 and work as before.

## Extensions

Extensions are plain folders in `%APPDATA%\Swivly\extensions\`.

**Search with Swivly Search.** Swivly uses https://search.swivly.cyou/?q= as
its default search engine. The site lives in `Swivly/swivly-search` and runs
on Cloudflare Workers. It checks a small Swivly site list first, then shows
web results. Swivly AI reads the top results and writes a short answer above
them using Cloudflare Workers AI. Change the engine in Settings -> Search
engine.

**Manage extensions on the extensions site.** All extension management
happens at https://extensions.swivly.cyou (also https://extensions.swivly.bond),
hosted on Cloudflare Pages from the `Swivly/swivly-extensions` repo. Open it
in Swivly from Settings -> Extensions -> **Open extension manager**. The page
talks to the browser in that tab and lets you:

- Turn installed extensions on or off and reload the list.
- Open the extensions folder.
- Install an extension from the catalog (Swivly downloads its zip and
  unpacks it into the extensions folder).
- Add or remove catalog sources (any URL that returns the same JSON format).
- Install a zip file from a URL or a path on this computer.

The catalog comes from the public repo
[Swivly/swivly-extensions-index](https://github.com/Swivly/swivly-extensions-index).
Anyone can send an extension, a zip link, or another catalog source there
with a pull request or an issue form. A GitHub Action checks each pull
request, and `sources.json` lists other catalogs that people can add in the
manager.

The catalog JSON format is:

```json
{
  "name": "Swivly Extensions",
  "extensions": [
    {
      "id": "dark-scrollbars",
      "name": "Dark scrollbars",
      "version": "1.0.0",
      "author": "Swivly",
      "description": "Makes scrollbars dark on every site.",
      "matches": ["<all_urls>"],
      "zip": "zips/dark-scrollbars-1.0.0.zip"
    }
  ]
}
```

`zip` can be a path in the same repo as the catalog, or a full `http(s)`
URL. A zip must have a `manifest.json` at the top, or inside one top folder.
An install replaces the folder with the same id. New tabs use it; restart
Swivly for tabs that are already open.

**Chrome and Edge extensions (unpacked).** Put an unpacked extension folder
(one with a Chrome `manifest.json`) in that folder. Swivly reads
`content_scripts`: `matches`, `js`, `css`, and `run_at` (`document_start`
runs at once; `document_end` and `document_idle` wait for the page to be
ready). Match patterns work for `<all_urls>`, `*://site.com/*`, and
`https://*.site.com/path*`.

A small stand-in for `chrome.*` is added before extension code runs:
`chrome.storage.local` / `chrome.storage.sync` (`get`, `set`, `remove`, with
callback or Promise), `chrome.runtime` (`id`, `getURL`, `getManifest`,
`sendMessage` as a no-op, event stubs), `chrome.i18n.getMessage`, and
`chrome.tabs.query` (returns the current page). Storage lives in the page's
`localStorage` per site. `browser` is an alias for `chrome`.

**Chrome and Edge extensions run in WebView2.** WebView2 has its own
Chrome extension engine, and Swivly turns it on. Extensions with
`manifest_version` 2 or 3 run their content scripts, background workers,
`chrome.storage`, `chrome.tabs`, `chrome.runtime` messaging, and more.
Swivly keeps the list of WebView2 extensions in step with the extension
folders and the on/off boxes, so they stay on or off across restarts.

The Extensions tab in Settings has **Import Chrome and Edge extensions**.
It copies the unpacked extensions installed in Chrome, Edge, Brave, or
Chromium on this computer into `%APPDATA%\Swivly\chrome-extensions\` and
turns them on. Imported copies stay in that folder across upgrades. Press
the button again after an extension updates in Chrome: Swivly replaces the
old copy when the version changes, and the folder name stays the same so
WebView2 keeps the extension data. Restart Swivly to restart an extension.

These parts still do NOT work: the extension toolbar popup (Swivly has no
extension toolbar yet), the options page, the side panel, `webRequest`
blocking, and installing straight from the Chrome Web Store. For a Web
Store extension, install it in Chrome or Edge first and press **Import
Chrome and Edge extensions**.

**Own simple format.** You can also write a small extension like this:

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
  "Open extensions folder" to reach the folder. The list shows which sites
  each extension runs on.
- A change applies to new tabs. Restart Swivly to load it in tabs that are
  already open.
- An extension can read and change every page you open. Only add ones you
  trust.

## Account and sync

Accounts are coming soon. The account tab in Settings and the account page
at `/account/` show that message. The account service code is still in the
private repo [Swivly/swivly-site](https://github.com/Swivly/swivly-site): a
static site plus small API routes for Cloudflare Workers/Pages
(`functions/api/` and `worker.js`) and Vercel (`api/`). Data is stored in
Upstash Redis (free plan). The README in that repo has the deploy steps, the
API list, and the test command.

In Swivly, open Settings -> Account. The default account server is
`https://swivly.cyou`. Change it to your Cloudflare Pages or Vercel URL if
yours is different. Then sign up or log in with email and password. Press
**Sync now**:

- On a computer that has never synced, Sync now loads your saved data when
  the account has some. Otherwise it sends your local data.
- After that, Sync now sends local changes. If this computer has no changes
  and the account is newer, it loads the account data instead.
- The password is sent to the account server to make a session token, and
  is not saved on the computer. `account.json` holds the token.
- Synced data: settings, favorites, extension sources, and site zoom.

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
- No stop button.
- No tab dragging, tab groups, vertical tabs, or reader mode yet.
- No command bar or custom shortcut editor yet.
- No extension toolbar popup, options page, side panel, or webRequest
  blocking yet. Chrome Web Store extensions come in through the Chrome or
  Edge import.
- No JavaScript in the own engine yet.
- Tabs use the site's `favicon.ico`; sites that serve another icon fall back
  to a letter.
- Only tested on Windows.

## License

MIT. See [LICENSE](LICENSE).
