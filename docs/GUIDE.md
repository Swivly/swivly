# Swivly user guide

Swivly is a small open source browser written in Rust. This guide shows how
to install it, search the web, and add extensions.

## Install Swivly

Swivly has no installer yet. You build it from the source.

1. Install Rust (stable) from https://rustup.rs.
2. On Windows, also install the Visual Studio Build Tools with the
   "Desktop development with C++" part.
3. Open a terminal and run:

   ```
   git clone https://github.com/Swivly/swivly.git
   cd swivly
   cargo run --release
   ```

The first build takes a few minutes. Later builds are quick. Swivly runs on
Windows today. macOS and Linux are not tested yet.

Swivly keeps your data in `%APPDATA%\Swivly\` on Windows. Your settings,
favorites, history, and extensions stay on your computer.

## Search the web

Type your words in the address bar and press Enter. Swivly uses Swivly
Search at https://search.swivly.cyou.

The search page shows:

- **Swivly AI**: a short answer above the results. Swivly AI reads the top
  results and writes the answer. If the answer is wrong, press **Report a
  bad answer** under it. This opens a new GitHub issue with the search
  words and the answer filled in.
- **From the Swivly list**: results from a small list of useful sites.
- **More results** or **Web results**: results from Wikipedia, DuckDuckGo
  instant answers, or Brave Search.

To change the search engine, press Ctrl+, to open Settings, open
**Browsing**, and pick a search engine.

## Add extensions

The easiest way to add an extension is from the extensions site.

1. Press Ctrl+, to open Settings and open the **Extensions** tab.
2. Press **Open extension manager**. The extensions site opens in a tab.
3. Look in **Available extensions** and press **Install** next to the one
   you want. Swivly downloads its zip file and unpacks it.
4. New tabs use the extension. Restart Swivly to load it in tabs that are
   already open.

You can also:

- Turn an installed extension on or off with its checkbox in the manager.
- Press **Open extensions folder** to see the extension folders. The folder
  is `%APPDATA%\Swivly\extensions` on Windows. Put a folder with a
  `manifest.json` there to add your own extension.
- Install a zip file from a web address or a path on your computer.
- Add another extension source in the manager or on the extensions site.

### What extensions can do

- Add styles (CSS) and run small scripts (JS) on the sites they match.
- Use a small part of the Chrome extension API: `chrome.storage`, basic
  `chrome.runtime`, `chrome.i18n.getMessage`, and `chrome.tabs.query`.
- Use a simple Swivly format with `js`, `css`, and `runAt` in the manifest.

### What extensions cannot do

- Install from the Chrome Web Store.
- Show a popup or an options page.
- Run a background service worker or control tabs.
- Block or change web requests.

An extension can read and change every page on the sites it matches. Only
add extensions you trust.

## Accounts

Accounts are coming soon. Sign up and sync are not open yet. Press
**Account** on the Swivly site to see the current message.

## Backup and settings

Open Settings (Ctrl+,) and pick **Advanced**. Press **Export** to save your
settings and favorites to one file. Press **Import** to load that file on
another computer.

## Shortcuts

| Keys | Action |
| --- | --- |
| Ctrl+T | New tab |
| Ctrl+W | Close tab |
| Ctrl+Shift+T | Open a closed tab again |
| Ctrl+L | Address bar |
| Ctrl+R | Reload the page |
| Ctrl+D | Add a favorite |
| Ctrl+F | Find words on the page |
| Ctrl+H | History |
| Ctrl+J | Downloads |
| Ctrl+K | Command bar |
| Ctrl+= / Ctrl+- / Ctrl+0 | Zoom in, zoom out, reset zoom |
| Ctrl+, | Settings |
