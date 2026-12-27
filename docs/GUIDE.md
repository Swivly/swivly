# Swivly user guide

Swivly is a small open source browser written in Rust. This guide shows how
to install it, make it your main browser, search the web, and move your
passwords and extensions from Chrome.

## Install Swivly

### From the Windows installer

1. Open the Swivly Releases page on GitHub and download
   `Swivly-Setup-0.1.0.exe`.
2. Run the file. Windows may ask if you trust it. The installer does not
   need admin rights.
3. Pick the Start menu and desktop shortcuts you want, then press Install.

Swivly installs in `%LOCALAPPDATA%\Programs\Swivly`. To remove Swivly:

1. Open **Start**, type Swivly, press the right mouse button on Swivly, and
   press **Uninstall**. Or open **Settings -> Apps -> Installed apps**
   (Windows 11) or **Settings -> Apps -> Apps & features** (Windows 10),
   find **Swivly**, press the menu button, and press **Uninstall**.
2. Follow the steps in the uninstall window.

Uninstalling removes the program, the shortcuts, and the default browser
entries. Your data in `%APPDATA%\Swivly\` stays when you uninstall.
Delete that folder yourself if you also want to remove your passwords,
extensions, and settings.

When you run a new Swivly installer, it updates the program and keeps your
data.

### From the source

1. Install Rust (stable) from https://rustup.rs.
2. On Windows, also install the Visual Studio Build Tools with the
   "Desktop development with C++" part.
3. Open a terminal and run:

   ```
   git clone https://github.com/Swivly/swivly.git
   cd swivly
   cargo run --release
   ```

The first build takes a few minutes. Swivly runs on Windows today. macOS
and Linux are not tested yet.

To make the installer yourself after you install NSIS:

```
cargo build --release
makensis /DAPP_VERSION=0.1.0 installer\swivly.nsi
```

The file `dist\Swivly-Setup-0.1.0.exe` is ready to run.

## Make Swivly your main browser

1. Open **Windows Settings -> Apps -> Default apps**.
2. Search for Swivly and open it.
3. Set Swivly as the default for **HTTP**, **HTTPS**, and **.html** files.
   You can also press **Set default** at the top of Default apps.

After that, a link you click in another app opens in the Swivly window
that is already open. If Swivly is not open, it starts with that page. If
Swivly is already open, the new start sends the link to the open window.

Swivly keeps your tabs and restores them on the next start.

## Move your passwords from Chrome, Edge, or Firefox

Swivly can import a password CSV file and fill the logins into login forms
on the same site. Swivly fills a saved login only on HTTPS pages and on
pages served by this computer (`localhost`, `127.0.0.1`, `::1`). It does
not fill passwords into plain HTTP pages on the network.

1. Export the passwords to a file:
   - **Chrome**: open `chrome://password-manager/settings`, press
     **Export passwords**, and save the file.
   - **Edge**: open `edge://password-manager/settings`, press
     **Export passwords**, and save the file.
   - **Firefox**: open `about:logins`, press the menu (three dots), then
     **Export logins**.
2. In Swivly, press Ctrl+, to open Settings and open **Passwords**.
3. Type the path to the file, for example
   `C:\Users\you\Downloads\passwords.csv`. If you leave the box empty,
   Swivly looks for `passwords.csv` in your Downloads folder.
4. Press **Import CSV**.
5. Delete the exported CSV file when you are done. It holds your
   passwords in plain text.

To fill a login, open the site in a new tab. Swivly fills the saved user
name and password into the login form. You can remove one password with
**Remove** or all of them with **Remove all passwords**.

Your passwords are saved in `passwords.json` in the Swivly data folder.
On Windows each password is locked to your Windows user account with
DPAPI. Other users and other programs cannot read it.

Saving new passwords while you log in is not added yet. Use the password
manager in Chrome, Edge, or Firefox to make a new export, then import the
file again. An entry with the same site and user name is updated.

## Move your Chrome and Edge extensions

Swivly runs Chrome and Edge extensions with the WebView2 extension engine.
Content scripts, background workers, storage, tabs, and messaging work.

1. Install the extensions you want in Chrome or Edge first. This also
   works for extensions from the Chrome Web Store.
2. In Swivly, press Ctrl+, to open Settings and open **Extensions**.
3. Press **Import Chrome and Edge extensions**. Swivly copies the
   installed extensions from Chrome, Edge, Brave, and Chromium on this
   computer into `%APPDATA%\Swivly\chrome-extensions`. This folder is
   separate from your own extensions and stays when you upgrade Swivly.
4. Turn each extension on or off with its checkbox. Restart Swivly to
   restart an extension.

To update an imported extension, update it in Chrome or Edge and press
**Import Chrome and Edge extensions** again. Swivly replaces the old copy
with the new version and keeps the extension data.

You can also add an extension from the Swivly extensions site at
https://extensions.swivly.cyou. Open the manager from Settings ->
Extensions -> **Open extension manager**. Press **Install** next to an
extension. Or press **Open extensions folder** and add your own folder
with a `manifest.json` inside. The folder is
`%APPDATA%\Swivly\extensions` on Windows.

### What extensions cannot do yet

- Show a toolbar popup. Swivly has no extension toolbar yet, so a popup
  that opens when you press the extension button does not show.
- Open an extension options page or a side panel.
- Block or change web requests with `webRequest`.

An extension can read and change every page on the sites it matches. Only
add extensions you trust.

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
