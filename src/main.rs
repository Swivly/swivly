// Swivly: a small browser built on the system webview (WebView2, WKWebView, WebKitGTK).
// The UI is one webview that fills the window. Each tab is a child webview
// placed below the browser chrome (tab strip, toolbar, favorites bar).
// Swivly also has its own small page engine (see engine.rs). It is a preview
// and opens in its own window.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod engine;

use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::window::{Icon, ResizeDirection, Window, WindowBuilder};
#[cfg(windows)]
use tao::platform::windows::WindowExtWindows;
#[cfg(windows)]
use windows_sys::Win32::Foundation::HWND;
#[cfg(windows)]
use windows_sys::Win32::Graphics::Gdi::{GetDC, ReleaseDC, ValidateRect};
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::{NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder};
#[cfg(windows)]
use wry::{WebViewBuilderExtWindows, WebViewExtWindows};

const APP_NAME: &str = "Swivly";
// Tab strip (38) + toolbar (50) + favorites bar (34), in logical pixels.
// Must match CHROME_HEIGHT in assets/ui/index.html.
const CHROME_HEIGHT: f64 = 122.0;
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const REPO_URL: &str = "https://github.com/Swivly/swivly";
// The extension catalog on GitHub. The site and this app pull from it.
const DEFAULT_EXTENSION_SOURCE: &str =
    "https://raw.githubusercontent.com/Swivly/swivly-extensions-index/main/extensions.json";
// Where the Swivly account site is hosted by default. Change it in Settings.
const DEFAULT_ACCOUNT_SERVER: &str = "https://swivly.cyou";
// The extensions site. Extension management lives there, and it talks to
// the app while it is open in a tab.
const EXTENSIONS_SITE: &str = "https://extensions.swivly.cyou/";
// Another Swivly window on this computer listens on this port. A link opened
// from another app goes to that window. A second start sends its URL there.
const INSTANCE_PORT: u16 = 48573;

const UI_HTML: &str = include_str!("../assets/ui/index.html");

// Runs in every tab page so Ctrl+T, Ctrl+W, Ctrl+L and friends work while
// a web page has focus. The keys send a small JSON command to Rust.
const SHORTCUT_SCRIPT: &str = r#"
(() => {
  if (window.__swivlyKeys) return;
  window.__swivlyKeys = true;
  // Keys pressed inside a child frame go to the top page, which talks to Rust.
  const isTop = window === window.top;
  const send = (msg) => {
    try {
      if (isTop && window.ipc && window.ipc.postMessage) {
        window.ipc.postMessage(JSON.stringify(msg));
      } else if (!isTop) {
        window.top.postMessage({ __swivlyKey: msg }, '*');
      }
    } catch (_) {}
  };
  if (isTop) {
    window.addEventListener('message', (e) => {
      if (e.data && e.data.__swivlyKey) send(e.data.__swivlyKey);
    });
  }
  window.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      send({ cmd: 'findOpen', open: false });
      return;
    }
    if (!(e.ctrlKey || e.metaKey) || e.altKey) return;
    const k = e.key.toLowerCase();
    let msg = null;
    if (k === 't' && e.shiftKey) msg = { cmd: 'reopenTab' };
    else if (k === 't') msg = { cmd: 'newTab' };
    else if (k === 'w') msg = { cmd: 'closeActive' };
    else if (k === 'l') msg = { cmd: 'focusAddress' };
    else if (k === 'r') msg = { cmd: 'reload' };
    else if (k === 'd') msg = { cmd: 'toggleBookmark' };
    else if (k === ',') msg = { cmd: 'settingsOpen', open: true };
    else if (k === 'h') msg = { cmd: 'historyOpen', open: true };
    else if (k === 'j') msg = { cmd: 'downloadsOpen', open: true };
    else if (k === 'f') msg = { cmd: 'findOpen', open: true };
    else if (k === '=' || k === '+') msg = { cmd: 'zoom', dir: 1 };
    else if (k === '-') msg = { cmd: 'zoom', dir: -1 };
    else if (k === '0') msg = { cmd: 'zoom', dir: 0 };
    else if (k === 'k') msg = { cmd: 'commandOpen', open: true };
    else if (k === 'tab') msg = e.shiftKey ? { cmd: 'prevTab' } : { cmd: 'nextTab' };
    if (msg) {
      e.preventDefault();
      send(msg);
    }
  }, true);
})();
"#;

// ---------------------------------------------------------------------------
// Settings and bookmarks
// ---------------------------------------------------------------------------

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Settings {
    theme: String,
    accent: String,
    radius: u32,
    custom_bg: String,
    custom_surface: String,
    custom_text: String,
    search_engine: String,
    homepage: String,
    restore_session: bool,
    background: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "graphite".into(),
            accent: "#4a9eff".into(),
            radius: 8,
            custom_bg: "#202020".into(),
            custom_surface: "#2b2b2b".into(),
            custom_text: "#f3f3f3".into(),
            search_engine: "swivly".into(),
            homepage: "newtab".into(),
            restore_session: true,
            background: "aurora".into(),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Bookmark {
    title: String,
    url: String,
}

#[derive(Clone, Serialize)]
struct ExtensionInfo {
    id: String,
    name: String,
    version: String,
    description: String,
    matches: Vec<String>,
    enabled: bool,
    native: bool,
}

// One extension in the list shown in Settings. It comes from a catalog source.
#[derive(Clone, Serialize)]
struct CatalogItem {
    id: String,
    name: String,
    version: String,
    author: String,
    description: String,
    matches: Vec<String>,
    zip: String,
    source: String,
    installed: bool,
}

// The JSON file a catalog source returns.
#[derive(Clone, Deserialize, Default)]
#[serde(default)]
struct Catalog {
    name: String,
    extensions: Vec<CatalogEntry>,
}

#[derive(Clone, Deserialize, Default)]
#[serde(default)]
struct CatalogEntry {
    id: String,
    name: String,
    version: String,
    author: String,
    description: String,
    matches: Vec<String>,
    zip: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct HistoryEntry {
    url: String,
    title: String,
    time: u64,
}

#[derive(Clone, Serialize, Deserialize)]
struct DownloadEntry {
    url: String,
    path: String,
    ok: bool,
    time: u64,
}

// The signed-in Swivly account. The password is never saved here, only the
// session token the account site returns.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Account {
    server: String,
    email: String,
    token: String,
    last_sync: u64,
    last_hash: String,
}

impl Default for Account {
    fn default() -> Self {
        Self {
            server: DEFAULT_ACCOUNT_SERVER.to_string(),
            email: String::new(),
            token: String::new(),
            last_sync: 0,
            last_hash: String::new(),
        }
    }
}

// The part of the browser data that goes to the account.
#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct SyncData {
    settings: Option<Settings>,
    bookmarks: Option<Vec<Bookmark>>,
    extension_sources: Option<Vec<String>>,
    zoom: Option<HashMap<String, f64>>,
}

#[derive(Debug, PartialEq)]
enum SyncDecision {
    UpToDate,
    Pull,
    Push,
}

#[derive(Debug)]
enum SyncOutcome {
    UpToDate,
    Pulled(Value, u64),
    Pushed(u64),
}

// One manifest format covers our own simple layout (js/css/runAt at top level)
// and the Chrome / Edge manifest (content_scripts with matches, js, css).
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct ExtensionManifest {
    name: String,
    version: String,
    description: String,
    js: Vec<String>,
    css: Vec<String>,
    #[serde(alias = "run_at")]
    run_at: String,
    #[serde(rename = "manifest_version", alias = "manifestVersion")]
    manifest_version: Option<u32>,
    #[serde(rename = "default_locale", alias = "defaultLocale")]
    default_locale: String,
    #[serde(rename = "content_scripts", alias = "contentScripts")]
    content_scripts: Vec<ContentScript>,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default, rename_all = "camelCase")]
struct ContentScript {
    matches: Vec<String>,
    js: Vec<String>,
    css: Vec<String>,
    #[serde(alias = "run_at")]
    run_at: String,
}

fn search_prefix(engine: &str) -> &'static str {
    match engine {
        "swivly" => "https://search.swivly.cyou/?q=",
        "duckduckgo" => "https://duckduckgo.com/?q=",
        "google" => "https://www.google.com/search?q=",
        "brave" => "https://search.brave.com/search?q=",
        "startpage" => "https://www.startpage.com/sp/search?query=",
        _ => "https://www.bing.com/search?q=",
    }
}

fn data_dir() -> PathBuf {
    if cfg!(windows) {
        if let Ok(appdata) = env::var("APPDATA") {
            return PathBuf::from(appdata).join(APP_NAME);
        }
    }
    if cfg!(target_os = "macos") {
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home).join("Library/Application Support").join(APP_NAME);
        }
    }
    if let Ok(xdg) = env::var("XDG_CONFIG_HOME") {
        return PathBuf::from(xdg).join("swivly");
    }
    PathBuf::from(env::var("HOME").unwrap_or_default()).join(".config/swivly")
}

// WebView2 keeps its own data (cookies, cache, extensions) here. All webviews
// share this folder, so all of them have the same options.
fn webview_data_dir() -> PathBuf {
    data_dir().join("webview2")
}

fn load_settings() -> Settings {
    fs::read_to_string(data_dir().join("settings.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_settings(settings: &Settings) {
    let dir = data_dir();
    let _ = fs::create_dir_all(&dir);
    if let Ok(text) = serde_json::to_string_pretty(settings) {
        let _ = fs::write(dir.join("settings.json"), text);
    }
}

fn load_bookmarks() -> Vec<Bookmark> {
    fs::read_to_string(data_dir().join("bookmarks.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_bookmarks(bookmarks: &[Bookmark]) {
    let dir = data_dir();
    let _ = fs::create_dir_all(&dir);
    if let Ok(text) = serde_json::to_string_pretty(bookmarks) {
        let _ = fs::write(dir.join("bookmarks.json"), text);
    }
}

fn load_session() -> Vec<String> {
    fs::read_to_string(data_dir().join("session.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.get("urls")?.as_array().cloned())
        .map(|urls| {
            urls.iter()
                .filter_map(|u| u.as_str())
                .filter(|u| is_web_url(u))
                .map(|u| u.to_string())
                .collect()
        })
        .unwrap_or_default()
}

// True for pages on the extensions site (extensions.swivly.cyou,
// extensions.swivly.bond, and any other extensions.<domain> host).
fn is_extension_manager_url(url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return false;
    };
    let host = rest
        .split(['/', ':', '?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    host.starts_with("extensions.") || host == "swivly-extensions.pages.dev"
}

fn is_web_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// The site name for per-site settings (no scheme, no www, no port).
fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit('@').next().unwrap_or(host);
    let host = host.split(':').next().unwrap_or(host);
    host.trim_start_matches("www.").to_ascii_lowercase()
}

fn load_history() -> Vec<HistoryEntry> {
    fs::read_to_string(data_dir().join("history.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_history(history: &[HistoryEntry]) {
    let dir = data_dir();
    let _ = fs::create_dir_all(&dir);
    if let Ok(text) = serde_json::to_string(history) {
        let _ = fs::write(dir.join("history.json"), text);
    }
}

fn load_downloads() -> Vec<DownloadEntry> {
    fs::read_to_string(data_dir().join("downloads.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_downloads(items: &[DownloadEntry]) {
    let dir = data_dir();
    let _ = fs::create_dir_all(&dir);
    if let Ok(text) = serde_json::to_string(items) {
        let _ = fs::write(dir.join("downloads.json"), text);
    }
}

fn load_zoom() -> HashMap<String, f64> {
    fs::read_to_string(data_dir().join("zoom.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_zoom(map: &HashMap<String, f64>) {
    let dir = data_dir();
    let _ = fs::create_dir_all(&dir);
    if let Ok(text) = serde_json::to_string(map) {
        let _ = fs::write(dir.join("zoom.json"), text);
    }
}

fn downloads_dir() -> PathBuf {
    #[cfg(windows)]
    if let Ok(profile) = env::var("USERPROFILE") {
        let p = PathBuf::from(profile).join("Downloads");
        if p.is_dir() {
            return p;
        }
    }
    if let Ok(home) = env::var("HOME") {
        let p = PathBuf::from(home).join("Downloads");
        if p.is_dir() {
            return p;
        }
    }
    data_dir()
}

// ---------------------------------------------------------------------------
// Extensions: plain folders under <data>/extensions with a manifest.json.
// Each extension can inject CSS and JS into every page.
// ---------------------------------------------------------------------------

fn extensions_dir() -> PathBuf {
    data_dir().join("extensions")
}

// Imported Chrome, Edge, Brave, and Chromium extensions get their own folder,
// away from the user's extension folders. The installer never touches it, so
// imported extensions stay across upgrades.
fn chrome_extensions_dir() -> PathBuf {
    data_dir().join("chrome-extensions")
}

// Folder ids for imported Chrome extensions look like "chrome-" plus the
// 32 letter Chrome extension id.
fn is_chrome_import_id(id: &str) -> bool {
    let Some(rest) = id.strip_prefix("chrome-") else {
        return false;
    };
    rest.len() == 32 && rest.chars().all(|c| ('a'..='p').contains(&c))
}

// Every extension folder as (folder id, path). User extensions come first.
fn extension_folders() -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for (root, imported) in [(extensions_dir(), false), (chrome_extensions_dir(), true)] {
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(id) = entry.file_name().to_str().map(|s| s.to_string()) else {
                continue;
            };
            if imported && !is_chrome_import_id(&id) {
                continue;
            }
            out.push((id, path));
        }
    }
    out
}

fn disabled_extension_ids() -> Vec<String> {
    fs::read_to_string(data_dir().join("extensions.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.get("disabled")?.as_array().cloned())
        .map(|ids| ids.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default()
}

fn save_disabled_extensions(disabled: &[String]) {
    let dir = data_dir();
    let _ = fs::create_dir_all(&dir);
    let _ = fs::write(
        dir.join("extensions.json"),
        serde_json::json!({ "disabled": disabled }).to_string(),
    );
}

// Catalog sources are JSON files that list extensions and their zip files.
// The file does not exist at first, so the Swivly catalog is the default.
fn load_extension_sources() -> Vec<String> {
    let found = fs::read_to_string(data_dir().join("extension-sources.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.get("sources")?.as_array().cloned());
    match found {
        Some(list) => list
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect(),
        None => vec![DEFAULT_EXTENSION_SOURCE.to_string()],
    }
}

fn save_extension_sources(sources: &[String]) {
    let dir = data_dir();
    let _ = fs::create_dir_all(&dir);
    let _ = fs::write(
        dir.join("extension-sources.json"),
        serde_json::json!({ "sources": sources }).to_string(),
    );
}

// Make a zip link in a catalog relative to the catalog URL.
fn resolve_url(base: &str, rel: &str) -> String {
    let rel = rel.trim();
    if is_web_url(rel) {
        return rel.to_string();
    }
    let base = base.split(['?', '#']).next().unwrap_or(base);
    let dir = base.rsplit_once('/').map(|(d, _)| d).unwrap_or(base);
    format!("{}/{}", dir, rel.trim_start_matches("./"))
}

fn http_get(url: &str) -> Result<Vec<u8>, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent(concat!("Swivly/", env!("CARGO_PKG_VERSION")))
        .redirects(5)
        .build();
    let resp = agent.get(url).call().map_err(|e| format!("{e}"))?;
    let mut bytes = Vec::new();
    resp.into_reader()
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{e}"))?;
    Ok(bytes)
}

// Read every catalog source. Bad sources do not stop the others.
fn fetch_catalog(sources: &[String]) -> (Vec<CatalogItem>, Vec<String>) {
    let installed: Vec<String> = scan_extensions().into_iter().map(|e| e.id).collect();
    let mut items = Vec::new();
    let mut errors = Vec::new();
    for source in sources {
        let bytes = match http_get(source) {
            Ok(bytes) => bytes,
            Err(err) => {
                errors.push(format!("{source}: {err}"));
                continue;
            }
        };
        let text = String::from_utf8_lossy(&bytes);
        let catalog = match serde_json::from_str::<Catalog>(&text) {
            Ok(catalog) => catalog,
            Err(err) => {
                errors.push(format!("{source}: not a valid catalog ({err})"));
                continue;
            }
        };
        for entry in catalog.extensions {
            let id = entry.id.trim().to_string();
            if id.is_empty() || entry.zip.trim().is_empty() {
                continue;
            }
            let zip = resolve_url(source, &entry.zip);
            items.push(CatalogItem {
                installed: installed.contains(&id),
                name: if entry.name.trim().is_empty() { id.clone() } else { entry.name },
                version: entry.version,
                author: entry.author,
                description: entry.description,
                matches: entry.matches,
                zip,
                source: source.clone(),
                id,
            });
        }
    }
    (items, errors)
}

// A folder name that is safe on Windows and on other systems.
fn safe_folder_id(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push('-');
        }
    }
    let out = out.trim_matches(['-', '.']).to_string();
    if out.is_empty() { String::from("extension") } else { out }
}

// Unpack an extension zip into <data>/extensions/<id>/. The zip may keep
// everything in one top folder. Returns the folder id that was used.
fn install_extension_zip(bytes: &[u8], fallback_id: &str) -> Result<String, String> {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("Bad zip file: {e}"))?;
    let mut names: Vec<String> = Vec::new();
    for i in 0..archive.len() {
        let file = archive
            .by_index(i)
            .map_err(|e| format!("Bad zip file: {e}"))?;
        names.push(file.name().to_string());
    }
    // Find the manifest. Use one at the top, else the one with the fewest folders.
    let manifest = names
        .iter()
        .filter(|n| n.rsplit('/').next() == Some("manifest.json"))
        .min_by_key(|n| n.matches('/').count())
        .cloned()
        .ok_or_else(|| String::from("The zip has no manifest.json."))?;
    let prefix = manifest
        .rsplit_once('/')
        .map(|(dir, _)| format!("{dir}/"))
        .unwrap_or_default();
    let mut manifest_text = String::new();
    archive
        .by_name(&manifest)
        .map_err(|e| format!("Bad zip file: {e}"))?
        .read_to_string(&mut manifest_text)
        .map_err(|e| format!("Bad zip file: {e}"))?;
    let manifest: ExtensionManifest = serde_json::from_str(&manifest_text)
        .map_err(|_| String::from("The manifest.json in the zip is not valid."))?;
    // Use the given id (a catalog id or a zip file name). If there is none,
    // use the extension name from the manifest.
    let mut id = if fallback_id.trim().is_empty() {
        String::new()
    } else {
        safe_folder_id(fallback_id)
    };
    if (id.is_empty() || id == "extension") && !manifest.name.trim().is_empty() {
        id = safe_folder_id(&manifest.name);
    }
    if id.is_empty() {
        id = String::from("extension");
    }
    let root = extensions_dir().join(&id);
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).map_err(|e| format!("Could not make the extension folder: {e}"))?;
    for name in &names {
        let Some(rel) = name.strip_prefix(&prefix) else {
            continue;
        };
        if rel.is_empty() || rel.ends_with('/') {
            continue;
        }
        // Only simple relative paths: no drive letters, no ".." and no backslash.
        let mut path = root.clone();
        let mut ok = true;
        for part in rel.split('/') {
            if part.is_empty() || part == "." || part == ".." || part.contains(':') || part.contains('\\') {
                ok = false;
                break;
            }
            path.push(part);
        }
        if !ok {
            continue;
        }
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut file = archive
            .by_name(name)
            .map_err(|e| format!("Bad zip file: {e}"))?;
        let mut data = Vec::new();
        file.read_to_end(&mut data)
            .map_err(|e| format!("Bad zip file: {e}"))?;
        fs::write(&path, &data)
            .map_err(|e| format!("Could not write {}: {e}", path.display()))?;
    }
    Ok(id)
}

// Read a zip from a web URL or from a path on this computer.
fn read_zip_source(text: &str) -> Result<(Vec<u8>, String), String> {
    let text = text.trim();
    if is_web_url(text) {
        let bytes = http_get(text)?;
        return Ok((bytes, String::new()));
    }
    let path = PathBuf::from(text);
    let bytes = fs::read(&path).map_err(|e| format!("Could not read {text}: {e}"))?;
    Ok((bytes, String::new()))
}

// ---------------------------------------------------------------------------
// Passwords
// ---------------------------------------------------------------------------

#[derive(Clone, Serialize, Deserialize)]
struct PasswordEntry {
    id: String,
    name: String,
    url: String,
    host: String,
    username: String,
    secret: String,
}

#[derive(Clone, Serialize)]
struct PasswordInfo {
    id: String,
    name: String,
    host: String,
    username: String,
}

fn load_passwords() -> Vec<PasswordEntry> {
    fs::read_to_string(data_dir().join("passwords.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_passwords(items: &[PasswordEntry]) {
    let dir = data_dir();
    let _ = fs::create_dir_all(&dir);
    if let Ok(text) = serde_json::to_string_pretty(items) {
        let _ = fs::write(dir.join("passwords.json"), text);
    }
}

fn password_infos(items: &[PasswordEntry]) -> Vec<PasswordInfo> {
    items
        .iter()
        .map(|p| PasswordInfo {
            id: p.id.clone(),
            name: p.name.clone(),
            host: p.host.clone(),
            username: p.username.clone(),
        })
        .collect()
}

fn new_password_id(n: usize) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("pw-{nanos}-{n}")
}

fn b64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        out.push(TABLE[(b[0] >> 2) as usize] as char);
        out.push(TABLE[(((b[0] & 0x03) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(((b[1] & 0x0f) << 2) | (b[2] >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(b[2] & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn b64_decode(text: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let bytes: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.len() % 4 != 0 {
        return None;
    }
    let mut out = Vec::new();
    for chunk in bytes.chunks(4) {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2])?;
            out.push(((b & 0x0f) << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3])?;
                out.push(((c & 0x03) << 6) | d);
            }
        }
    }
    Some(out)
}

// Lock a password to the current Windows user with DPAPI. Other programs and
// other users cannot read it.
#[cfg(windows)]
fn protect_secret(plain: &str) -> String {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CRYPT_INTEGER_BLOB};
    unsafe {
        let bytes = plain.as_bytes();
        let input = CRYPT_INTEGER_BLOB {
            cbData: bytes.len() as u32,
            pbData: bytes.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        let ok = CryptProtectData(
            &input,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            &mut output,
        );
        if ok == 0 || output.pbData.is_null() {
            return format!("plain:{plain}");
        }
        let data = std::slice::from_raw_parts(output.pbData, output.cbData as usize);
        let text = format!("dpapi:{}", b64_encode(data));
        LocalFree(output.pbData as _);
        text
    }
}

#[cfg(windows)]
fn unprotect_secret(secret: &str) -> String {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptUnprotectData, CRYPT_INTEGER_BLOB};
    if let Some(rest) = secret.strip_prefix("plain:") {
        return rest.to_string();
    }
    let Some(rest) = secret.strip_prefix("dpapi:") else {
        return String::new();
    };
    let Some(data) = b64_decode(rest) else {
        return String::new();
    };
    unsafe {
        let input = CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        let ok = CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            &mut output,
        );
        if ok == 0 || output.pbData.is_null() {
            return String::new();
        }
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize);
        let text = String::from_utf8_lossy(bytes).into_owned();
        LocalFree(output.pbData as _);
        text
    }
}

#[cfg(not(windows))]
fn protect_secret(plain: &str) -> String {
    format!("plain:{plain}")
}

#[cfg(not(windows))]
fn unprotect_secret(secret: &str) -> String {
    secret.strip_prefix("plain:").unwrap_or(secret).to_string()
}

// Read CSV text with quoted fields. Handles commas, quotes, and newlines in
// quotes, as Chrome, Edge, and Firefox exports use.
fn parse_csv_rows(text: &str) -> Vec<Vec<String>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else if ch == '"' {
            in_quotes = true;
        } else if ch == ',' {
            row.push(std::mem::take(&mut field));
        } else if ch == '\n' {
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
        } else if ch != '\r' {
            field.push(ch);
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.into_iter()
        .filter(|r| !(r.len() == 1 && r[0].trim().is_empty()))
        .collect()
}

// Parse a password CSV from Chrome, Edge, or Firefox. The secret field holds
// the plain password; the caller locks it before saving.
fn parse_password_csv(text: &str) -> Vec<PasswordEntry> {
    let rows = parse_csv_rows(text);
    let Some(first) = rows.first() else {
        return Vec::new();
    };
    let header: Vec<String> = first.iter().map(|h| h.trim().to_ascii_lowercase()).collect();
    let has_header = header
        .iter()
        .any(|h| h == "url" || h == "username" || h == "password");
    let find = |names: &[&str]| header.iter().position(|h| names.contains(&h.as_str()));
    let (url_col, user_col, pass_col, name_col) = if has_header {
        let url = find(&["url", "origin", "login_uri"]).unwrap_or(0);
        let user = find(&["username", "login_username"]).unwrap_or(1);
        let pass = find(&["password", "login_password"]).unwrap_or(2);
        (url, user, pass, find(&["name"]))
    } else {
        (1, 2, 3, Some(0))
    };
    let mut out = Vec::new();
    for (i, row) in rows.iter().skip(if has_header { 1 } else { 0 }).enumerate() {
        let Some(url) = row.get(url_col).map(|s| s.trim().to_string()) else {
            continue;
        };
        if !is_web_url(&url) {
            continue;
        }
        let host = host_of(&url);
        if host.is_empty() {
            continue;
        }
        let Some(password) = row.get(pass_col).cloned() else {
            continue;
        };
        let username = row.get(user_col).map(|s| s.trim().to_string()).unwrap_or_default();
        if username.is_empty() && password.is_empty() {
            continue;
        }
        let name = name_col
            .and_then(|c| row.get(c))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| host.clone());
        out.push(PasswordEntry {
            id: format!("pw-{i}"),
            name,
            url,
            host,
            username,
            secret: password,
        });
    }
    out
}

// Pages that may get a saved password: HTTPS, or a page served by this
// computer. Plain HTTP pages on the network never get a password.
const PASSWORD_LOCAL_HOSTS: [&str; 3] = ["localhost", "127.0.0.1", "::1"];

// Build the autofill script for the saved logins (site -> (user, password)).
fn password_script_for(by_host: &HashMap<String, Vec<(String, String)>>) -> String {
    if by_host.is_empty() {
        return String::new();
    }
    let data = serde_json::to_string(by_host).unwrap_or_default();
    let local = serde_json::to_string(&PASSWORD_LOCAL_HOSTS).unwrap_or_else(|_| "[]".into());
    let mut js = String::from("(function () {\n  try {\n    var saved = ");
    js.push_str(&data);
    js.push_str(";\n    var localHosts = ");
    js.push_str(&local);
    js.push_str(
        r#";
    var proto = (location.protocol || '').toLowerCase();
    var host = (location.hostname || '').toLowerCase().replace(/^www\./, '').replace(/^\[|\]$/g, '');
    if (proto !== 'https:' && localHosts.indexOf(host) === -1) return;
    var entries = saved[host];
    if (!entries || !entries.length) return;
    function setVal(el, value) {
      try {
        var setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
        setter.call(el, value);
      } catch (e) { el.value = value; }
      el.dispatchEvent(new Event('input', { bubbles: true }));
      el.dispatchEvent(new Event('change', { bubbles: true }));
    }
    function visible(el) { return !!(el.offsetWidth || el.offsetHeight || el.getClientRects().length); }
    function fill() {
      try {
        var passes = document.querySelectorAll('input[type="password"]');
        for (var p = 0; p < passes.length; p++) {
          var pass = passes[p];
          if (pass.value || pass.disabled || pass.readOnly || !visible(pass)) continue;
          var scope = pass.form || document;
          var inputs = Array.prototype.slice.call(scope.querySelectorAll('input'));
          var idx = inputs.indexOf(pass);
          var user = null;
          for (var i = idx - 1; i >= 0; i--) {
            var t = (inputs[i].type || 'text').toLowerCase();
            if ((t === 'text' || t === 'email' || t === 'tel') && !inputs[i].value && visible(inputs[i])) { user = inputs[i]; break; }
          }
          var pick = entries[0];
          if (user) {
            for (var k = 0; k < entries.length; k++) {
              if (entries[k][0] && entries[k][0] === user.value) { pick = entries[k]; break; }
            }
          }
          if (user && !user.value && pick[0]) setVal(user, pick[0]);
          if (pick[1]) setVal(pass, pick[1]);
          return;
        }
      } catch (e) {}
    }
    [0, 400, 1200, 2500].forEach(function (ms) { setTimeout(fill, ms); });
    document.addEventListener('DOMContentLoaded', fill);
  } catch (e) {}
})();"#,
    );
    js
}

// A small script for each tab: fill a saved login into the login form on the
// same site. It only runs when the site has a saved password.
fn password_script() -> String {
    let items = load_passwords();
    let mut by_host: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for item in &items {
        let password = unprotect_secret(&item.secret);
        if password.is_empty() || item.host.is_empty() {
            continue;
        }
        by_host
            .entry(item.host.clone())
            .or_default()
            .push((item.username.clone(), password));
    }
    password_script_for(&by_host)
}

// ---------------------------------------------------------------------------
// Chrome and Edge extensions
// ---------------------------------------------------------------------------

// Replace __MSG_name__ in a manifest with the text from _locales. Chrome and
// Edge store extension names this way.
fn resolve_message(folder: &Path, text: &str, default_locale: &str) -> String {
    if !text.contains("__MSG_") {
        return text.to_string();
    }
    let locales_dir = folder.join("_locales");
    let mut candidates = Vec::new();
    if !default_locale.trim().is_empty() {
        candidates.push(default_locale.trim().to_string());
    }
    candidates.push(String::from("en"));
    candidates.push(String::from("en_US"));
    if let Ok(entries) = fs::read_dir(&locales_dir) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                if !candidates.iter().any(|c| c == name) {
                    candidates.push(name.to_string());
                }
            }
        }
    }
    let mut messages: HashMap<String, String> = HashMap::new();
    for loc in candidates {
        let Ok(raw) = fs::read_to_string(locales_dir.join(&loc).join("messages.json")) else {
            continue;
        };
        let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        for (key, item) in map {
            if let Some(msg) = item.get("message").and_then(|m| m.as_str()) {
                messages
                    .entry(key.to_ascii_lowercase())
                    .or_insert_with(|| msg.to_string());
            }
        }
        if !messages.is_empty() {
            break;
        }
    }
    if messages.is_empty() {
        return text.to_string();
    }
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("__MSG_") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 6..];
        if let Some(end) = after.find("__") {
            let key = after[..end].to_ascii_lowercase();
            match messages.get(&key) {
                Some(msg) => out.push_str(msg),
                None => {
                    out.push_str("__MSG_");
                    out.push_str(&after[..end]);
                    out.push_str("__");
                }
            }
            rest = &after[end + 2..];
        } else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

// The Chromium browsers that keep unpacked extension folders on Windows.
fn chrome_extension_dirs() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    #[cfg(windows)]
    if let Ok(local) = env::var("LOCALAPPDATA") {
        let base = PathBuf::from(local);
        for vendor in [
            "Google/Chrome/User Data",
            "Microsoft/Edge/User Data",
            "BraveSoftware/Brave-Browser/User Data",
            "Chromium/User Data",
        ] {
            let Ok(entries) = fs::read_dir(base.join(vendor)) else {
                continue;
            };
            for entry in entries.flatten() {
                let ext_root = entry.path().join("Extensions");
                if ext_root.is_dir() {
                    roots.push(ext_root);
                }
            }
        }
    }
    roots
}

fn copy_dir_all(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let to = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_all(&entry.path(), &to)?;
        } else if file_type.is_file() {
            fs::copy(entry.path(), &to)?;
        }
    }
    Ok(())
}

fn moved_chrome_path() -> PathBuf {
    data_dir().join("chrome-extensions-moved.json")
}

// Move copies from older builds (extensions/chrome-<id>) into the separate
// imported extensions folder. Returns the ids that moved so WebView2 can
// load them again from the new path.
fn migrate_legacy_chrome_extensions() -> Vec<String> {
    let legacy_root = extensions_dir();
    let new_root = chrome_extensions_dir();
    let mut moved = Vec::new();
    let Ok(entries) = fs::read_dir(&legacy_root) else {
        return moved;
    };
    for entry in entries.flatten() {
        let Some(id) = entry.file_name().to_str().map(|s| s.to_string()) else {
            continue;
        };
        if !is_chrome_import_id(&id) || !entry.path().is_dir() {
            continue;
        }
        let dest = new_root.join(&id);
        if dest.join("manifest.json").is_file() {
            let _ = fs::remove_dir_all(entry.path());
            continue;
        }
        if fs::create_dir_all(&new_root).is_err() {
            continue;
        }
        if fs::rename(entry.path(), &dest).is_ok()
            || (copy_dir_all(&entry.path(), &dest).is_ok()
                && fs::remove_dir_all(entry.path()).is_ok())
        {
            moved.push(id);
        }
    }
    if !moved.is_empty() {
        let mut all: Vec<String> = fs::read_to_string(moved_chrome_path())
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        for id in &moved {
            if !all.contains(id) {
                all.push(id.clone());
            }
        }
        if let Ok(text) = serde_json::to_string(&all) {
            let _ = fs::write(moved_chrome_path(), text);
        }
    }
    moved
}

// Copy installed Chrome, Edge, Brave, and Chromium extensions into Swivly's
// own imported extensions folder. A newer version in Chrome replaces the old
// copy. The folder name stays the same, so WebView2 keeps the extension data.
// Returns the number of extensions copied or updated.
fn import_chrome_extensions() -> Result<usize, String> {
    migrate_legacy_chrome_extensions();
    let dest_root = chrome_extensions_dir();
    fs::create_dir_all(&dest_root).map_err(|e| format!("{e}"))?;
    if let Ok(entries) = fs::read_dir(&dest_root) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                if name.ends_with(".new") || name.ends_with(".old") {
                    let _ = fs::remove_dir_all(entry.path());
                }
            }
        }
    }
    let mut changed = 0usize;
    for root in chrome_extension_dirs() {
        let Ok(ids) = fs::read_dir(&root) else {
            continue;
        };
        for id_entry in ids.flatten() {
            let Ok(id_name) = id_entry.file_name().into_string() else {
                continue;
            };
            if id_name.trim().is_empty() {
                continue;
            }
            let Ok(versions) = fs::read_dir(id_entry.path()) else {
                continue;
            };
            let mut version_dirs: Vec<PathBuf> = versions
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir() && p.join("manifest.json").is_file())
                .collect();
            version_dirs.sort();
            let Some(src) = version_dirs.pop() else {
                continue;
            };
            let Ok(text) = fs::read_to_string(src.join("manifest.json")) else {
                continue;
            };
            let Ok(manifest) = serde_json::from_str::<ExtensionManifest>(&text) else {
                continue;
            };
            if manifest.manifest_version.is_none() {
                continue;
            }
            let folder_id = format!("chrome-{}", safe_folder_id(&id_name));
            let dest = dest_root.join(&folder_id);
            if dest.join("manifest.json").is_file() {
                let old_version = fs::read_to_string(dest.join("manifest.json"))
                    .ok()
                    .and_then(|old| serde_json::from_str::<ExtensionManifest>(&old).ok())
                    .map(|old| old.version)
                    .unwrap_or_default();
                if old_version == manifest.version {
                    continue;
                }
            }
            let temp = dest_root.join(format!("{folder_id}.new"));
            let backup = dest_root.join(format!("{folder_id}.old"));
            let _ = fs::remove_dir_all(&temp);
            let _ = fs::remove_dir_all(&backup);
            if copy_dir_all(&src, &temp).is_err() {
                let _ = fs::remove_dir_all(&temp);
                continue;
            }
            let had_dest = dest.exists();
            if had_dest && fs::rename(&dest, &backup).is_err() {
                let _ = fs::remove_dir_all(&temp);
                continue;
            }
            if fs::rename(&temp, &dest).is_err() {
                let _ = fs::remove_dir_all(&temp);
                if had_dest {
                    let _ = fs::rename(&backup, &dest);
                }
                continue;
            }
            let _ = fs::remove_dir_all(&backup);
            changed += 1;
        }
    }
    Ok(changed)
}

// WebView2 runs Chrome and Edge extensions itself: content scripts, background
// workers, storage, and tabs are handled by the engine. This keeps the
// extensions in the WebView2 profile in step with the folders in the Swivly
// data folder and with the on/off boxes.
#[cfg(windows)]
mod native_ext {
    use super::*;
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2BrowserExtension, ICoreWebView2Profile7, ICoreWebView2_13,
    };
    use webview2_com::{
        take_pwstr, wait_with_pump, BrowserExtensionEnableCompletedHandler,
        BrowserExtensionRemoveCompletedHandler, ProfileAddBrowserExtensionCompletedHandler,
        ProfileGetBrowserExtensionsCompletedHandler,
    };
    use windows_core::{Interface, HSTRING, PWSTR};

    struct ProfileExt {
        id: String,
        name: String,
        enabled: bool,
        obj: ICoreWebView2BrowserExtension,
    }

    fn map_path() -> PathBuf {
        data_dir().join("native-extensions.json")
    }

    fn load_map() -> HashMap<String, String> {
        fs::read_to_string(map_path())
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn save_map(map: &HashMap<String, String>) {
        let dir = data_dir();
        let _ = fs::create_dir_all(&dir);
        if let Ok(text) = serde_json::to_string_pretty(map) {
            let _ = fs::write(map_path(), text);
        }
    }

    fn profile_of(webview: &WebView) -> Result<ICoreWebView2Profile7, String> {
        let wv = webview.webview();
        let profile = unsafe {
            wv.cast::<ICoreWebView2_13>()
                .map_err(|e| format!("{e}"))?
                .Profile()
                .map_err(|e| format!("{e}"))?
        };
        profile.cast::<ICoreWebView2Profile7>().map_err(|e| format!("{e}"))
    }

    fn list_extensions(profile: &ICoreWebView2Profile7) -> Result<Vec<ProfileExt>, String> {
        let (tx, rx) = std::sync::mpsc::channel();
        let handler = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |result, list| {
            let value = match (result, list) {
                (Ok(()), Some(list)) => Ok(list),
                (Err(err), _) => Err(format!("{err}")),
                _ => Err(String::from("WebView2 did not return an extension list")),
            };
            let _ = tx.send(value);
            Ok(())
        }));
        unsafe {
            profile
                .GetBrowserExtensions(&handler)
                .map_err(|e| format!("{e}"))?;
        }
        let list = wait_with_pump(rx)
            .map_err(|e| format!("{e}"))?
            .map_err(|e| e.to_string())?;
        let mut count = 0u32;
        unsafe {
            list.Count(&mut count).map_err(|e| format!("{e}"))?;
        }
        let mut out = Vec::new();
        for i in 0..count {
            let Ok(obj) = (unsafe { list.GetValueAtIndex(i) }) else {
                continue;
            };
            let mut id = PWSTR::null();
            let mut name = PWSTR::null();
            let mut enabled = windows_core::BOOL(0);
            unsafe {
                let _ = obj.Id(&mut id);
                let _ = obj.Name(&mut name);
                let _ = obj.IsEnabled(&mut enabled);
            }
            out.push(ProfileExt {
                id: take_pwstr(id),
                name: take_pwstr(name),
                enabled: enabled.as_bool(),
                obj,
            });
        }
        Ok(out)
    }

    fn add_extension(profile: &ICoreWebView2Profile7, path: &Path) -> Result<(), String> {
        let (tx, rx) = std::sync::mpsc::channel();
        let handler = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |result, _ext| {
            let value = match result {
                Ok(()) => Ok(()),
                Err(err) => Err(format!("{err}")),
            };
            let _ = tx.send(value);
            Ok(())
        }));
        let path_hs = HSTRING::from(path);
        unsafe {
            profile
                .AddBrowserExtension(&path_hs, &handler)
                .map_err(|e| format!("{e}"))?;
        }
        wait_with_pump(rx)
            .map_err(|e| format!("{e}"))?
            .map_err(|e| e.to_string())
    }

    fn enable_extension(obj: &ICoreWebView2BrowserExtension, enabled: bool) -> Result<(), String> {
        let (tx, rx) = std::sync::mpsc::channel();
        let handler = BrowserExtensionEnableCompletedHandler::create(Box::new(move |result| {
            let value = match result {
                Ok(()) => Ok(()),
                Err(err) => Err(format!("{err}")),
            };
            let _ = tx.send(value);
            Ok(())
        }));
        unsafe {
            obj.Enable(enabled, &handler).map_err(|e| format!("{e}"))?;
        }
        wait_with_pump(rx)
            .map_err(|e| format!("{e}"))?
            .map_err(|e| e.to_string())
    }

    fn remove_extension(obj: &ICoreWebView2BrowserExtension) -> Result<(), String> {
        let (tx, rx) = std::sync::mpsc::channel();
        let handler = BrowserExtensionRemoveCompletedHandler::create(Box::new(move |result| {
            let value = match result {
                Ok(()) => Ok(()),
                Err(err) => Err(format!("{err}")),
            };
            let _ = tx.send(value);
            Ok(())
        }));
        unsafe {
            obj.Remove(&handler).map_err(|e| format!("{e}"))?;
        }
        wait_with_pump(rx)
            .map_err(|e| format!("{e}"))?
            .map_err(|e| e.to_string())
    }

    fn sync_inner(webview: &WebView) -> Result<(), String> {
        let profile = profile_of(webview)?;
        let disabled = disabled_extension_ids();
        let paths: HashMap<String, PathBuf> = extension_folders().into_iter().collect();
        let folders: Vec<(String, PathBuf, String)> = scan_extensions()
            .into_iter()
            .filter(|e| e.native)
            .filter_map(|e| {
                paths
                    .get(&e.id)
                    .map(|path| (e.id.clone(), path.clone(), e.name.clone()))
            })
            .collect();
        let mut map = load_map();
        let mut list = list_extensions(&profile)?;

        // Extensions whose folder moved need a fresh add from the new path.
        let moved_path = moved_chrome_path();
        if moved_path.is_file() {
            let moved: Vec<String> = fs::read_to_string(&moved_path)
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default();
            let _ = fs::remove_file(&moved_path);
            for folder_id in moved {
                let mapped = map.remove(&folder_id);
                let name = folders
                    .iter()
                    .find(|f| f.0 == folder_id)
                    .map(|f| f.2.clone());
                let stale: Vec<usize> = list
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| {
                        Some(&e.id) == mapped.as_ref()
                            || (mapped.is_none()
                                && name.as_deref() == Some(e.name.as_str())
                                && !map.values().any(|v| v == &e.id))
                    })
                    .map(|(i, _)| i)
                    .collect();
                for i in stale.into_iter().rev() {
                    let ext = list.remove(i);
                    let _ = remove_extension(&ext.obj);
                }
            }
        }

        // Drop profile extensions whose folder is gone, and stale map entries.
        let folder_ids: HashSet<String> = folders.iter().map(|f| f.0.clone()).collect();
        let mut kept = HashMap::new();
        for (folder_id, webview_id) in map.drain() {
            if folder_ids.contains(&folder_id) {
                kept.insert(folder_id, webview_id);
            } else if let Some(ext) = list.iter().find(|e| e.id == webview_id) {
                let _ = remove_extension(&ext.obj);
            }
        }
        map = kept;
        map.retain(|_, webview_id| list.iter().any(|e| &e.id == webview_id));

        for (folder_id, path, name) in folders {
            let enabled = !disabled.contains(&folder_id);
            if !map.contains_key(&folder_id) {
                let known: HashSet<String> = map.values().cloned().collect();
                let existing = list
                    .iter()
                    .find(|e| !known.contains(&e.id) && e.name == name)
                    .map(|e| e.id.clone());
                let webview_id = match existing {
                    Some(id) => Some(id),
                    None => {
                        let before: HashSet<String> = list.iter().map(|e| e.id.clone()).collect();
                        add_extension(&profile, &path)?;
                        list = list_extensions(&profile)?;
                        list.iter()
                            .find(|e| !before.contains(&e.id))
                            .or_else(|| list.iter().find(|e| !known.contains(&e.id) && e.name == name))
                            .map(|e| e.id.clone())
                    }
                };
                if let Some(id) = webview_id {
                    map.insert(folder_id.clone(), id);
                }
            }
            if !list.iter().any(|e| Some(&e.id) == map.get(&folder_id)) {
                list = list_extensions(&profile)?;
            }
            if let Some(ext) = list.iter().find(|e| Some(&e.id) == map.get(&folder_id)) {
                if ext.enabled != enabled {
                    let _ = enable_extension(&ext.obj, enabled);
                }
            }
        }
        save_map(&map);
        Ok(())
    }

    pub fn sync_native_extensions(webview: &WebView) {
        if let Err(err) = sync_inner(webview) {
            eprintln!("Swivly: could not update Chrome extensions: {err}");
        }
    }
}

#[cfg(not(windows))]
mod native_ext {
    use super::*;
    pub fn sync_native_extensions(_webview: &WebView) {}
}

// ---------------------------------------------------------------------------
// Account: sign up, log in, and sync data with the Swivly account site.
// ---------------------------------------------------------------------------

fn load_account() -> Account {
    fs::read_to_string(data_dir().join("account.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_account(account: &Account) {
    let dir = data_dir();
    let _ = fs::create_dir_all(&dir);
    if let Ok(text) = serde_json::to_string_pretty(account) {
        let _ = fs::write(dir.join("account.json"), text);
    }
}

fn api_url(server: &str, path: &str) -> String {
    format!("{}/{path}", server.trim().trim_end_matches('/'))
}

// Send a JSON request to the account API. Errors carry the API's plain message.
fn api_request(
    method: &str,
    url: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> Result<Value, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent(concat!("Swivly/", env!("CARGO_PKG_VERSION")))
        .build();
    let mut req = agent.request(method, url);
    if let Some(token) = token {
        req = req.set("Authorization", &format!("Bearer {token}"));
    }
    let result = match body {
        Some(value) => req.set("Content-Type", "application/json").send_json(value),
        None => req.call(),
    };
    match result {
        Ok(resp) => resp
            .into_json::<Value>()
            .map_err(|e| format!("Bad reply from the account server: {e}")),
        Err(ureq::Error::Status(code, resp)) => {
            let text = resp.into_string().unwrap_or_default();
            let message = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v.get("error").and_then(|m| m.as_str()).map(|s| s.to_string()))
                .unwrap_or_else(|| format!("Account server error {code}"));
            Err(message)
        }
        Err(err) => Err(format!("Could not reach the account server: {err}")),
    }
}

// A small stable hash so local data can be compared with what was last synced.
fn hash_text(text: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for byte in text.bytes() {
        h ^= byte as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

// Pull when this device has never synced and the account has data, or when the
// account is newer and this device has no local changes. Else push.
fn sync_decision(
    last_hash: &str,
    local_hash: &str,
    has_server_data: bool,
    server_updated: u64,
    last_sync: u64,
) -> SyncDecision {
    let local_dirty = last_hash != local_hash;
    if last_hash.is_empty() && has_server_data {
        return SyncDecision::Pull;
    }
    if local_dirty || !has_server_data {
        return SyncDecision::Push;
    }
    if server_updated > last_sync {
        return SyncDecision::Pull;
    }
    SyncDecision::UpToDate
}

fn sync_now(account: &Account, snapshot: &Value, local_hash: &str) -> Result<SyncOutcome, String> {
    let url = api_url(&account.server, "api/sync");
    let reply = api_request("GET", &url, Some(&account.token), None)?;
    let server_data = reply.get("data").cloned().unwrap_or(Value::Null);
    let server_updated = reply.get("updatedAt").and_then(|v| v.as_u64()).unwrap_or(0);
    let has_server_data = server_data.is_object();
    match sync_decision(
        &account.last_hash,
        local_hash,
        has_server_data,
        server_updated,
        account.last_sync,
    ) {
        SyncDecision::UpToDate => Ok(SyncOutcome::UpToDate),
        SyncDecision::Pull => Ok(SyncOutcome::Pulled(server_data, server_updated)),
        SyncDecision::Push => {
            let body = serde_json::json!({ "data": snapshot });
            let saved = api_request("PUT", &url, Some(&account.token), Some(body))?;
            let updated = saved
                .get("updatedAt")
                .and_then(|v| v.as_u64())
                .unwrap_or_else(now_secs);
            Ok(SyncOutcome::Pushed(updated))
        }
    }
}

fn scan_extensions() -> Vec<ExtensionInfo> {
    let disabled = disabled_extension_ids();
    let mut list = Vec::new();
    for (id, folder) in extension_folders() {
        let Ok(text) = fs::read_to_string(folder.join("manifest.json")) else {
            continue;
        };
        let Ok(manifest) = serde_json::from_str::<ExtensionManifest>(&text) else {
            continue;
        };
        let mut matches: Vec<String> = Vec::new();
        for cs in &manifest.content_scripts {
            matches.extend(cs.matches.iter().cloned());
        }
        let name = resolve_message(&folder, &manifest.name, &manifest.default_locale);
        list.push(ExtensionInfo {
            enabled: !disabled.contains(&id),
            name: if name.trim().is_empty() { id.clone() } else { name },
            version: manifest.version,
            description: manifest.description,
            matches,
            native: manifest.manifest_version.is_some(),
            id,
        });
    }
    list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    list
}

// Small stand-in for the chrome.* API so simple Chrome and Edge extensions
// can use storage and runtime calls. Storage is kept in the page's own
// localStorage. It is not the full API set of Chrome.
const CHROME_SHIM: &str = r#"(function () {
  var c = window.chrome = window.chrome || {};
  if (!c.runtime) c.runtime = {};
  if (!c.runtime.id) c.runtime.id = 'swivly-extension';
  if (!c.runtime.getURL) c.runtime.getURL = function (p) { return p; };
  if (!c.runtime.getManifest) c.runtime.getManifest = function () { return {}; };
  if (!c.runtime.sendMessage) c.runtime.sendMessage = function () {};
  if (!c.runtime.onMessage) c.runtime.onMessage = { addListener: function () {} };
  if (!c.runtime.onInstalled) c.runtime.onInstalled = { addListener: function () {} };
  if (!c.runtime.lastError) c.runtime.lastError = undefined;
  if (!c.storage) c.storage = {};
  function swivlyArea(prefix) {
    return {
      get: function (keys, cb) {
        var out = {};
        try {
          if (keys === null || keys === undefined) {
            for (var i = 0; i < localStorage.length; i++) {
              var k = localStorage.key(i);
              if (k && k.indexOf(prefix) === 0) { try { out[k.slice(prefix.length)] = JSON.parse(localStorage.getItem(k)); } catch (e) {} }
            }
          } else if (typeof keys === 'string') {
            var s = localStorage.getItem(prefix + keys);
            out[keys] = s === null ? undefined : JSON.parse(s);
          } else if (Array.isArray(keys)) {
            keys.forEach(function (k) { var s = localStorage.getItem(prefix + k); if (s !== null) out[k] = JSON.parse(s); });
          } else if (typeof keys === 'object') {
            Object.keys(keys).forEach(function (k) { var s = localStorage.getItem(prefix + k); out[k] = s === null ? keys[k] : JSON.parse(s); });
          }
        } catch (e) {}
        if (cb) { cb(out); return; }
        return Promise.resolve(out);
      },
      set: function (items, cb) {
        try { Object.keys(items).forEach(function (k) { localStorage.setItem(prefix + k, JSON.stringify(items[k])); }); } catch (e) {}
        if (cb) { cb(); return; }
        return Promise.resolve();
      },
      remove: function (keys, cb) {
        (Array.isArray(keys) ? keys : [keys]).forEach(function (k) { try { localStorage.removeItem(prefix + k); } catch (e) {} });
        if (cb) cb();
        return Promise.resolve();
      }
    };
  }
  if (!c.storage.local) c.storage.local = swivlyArea('swivly-ext:');
  if (!c.storage.sync) c.storage.sync = swivlyArea('swivly-ext-sync:');
  if (!c.i18n) c.i18n = { getMessage: function () { return ''; }, getUILanguage: function () { return 'en'; } };
  if (!c.tabs) c.tabs = {};
  if (!c.tabs.query) c.tabs.query = function (q, cb) { var r = [{ url: location.href, title: document.title, active: true }]; if (cb) cb(r); };
  if (!window.browser) window.browser = c;
})();
"#;

fn escape_regex(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if "\\.+*?()|[]{}^$".contains(ch) {
            out.push('\\');
        }
        out.push(ch.to_ascii_lowercase());
    }
    out
}

fn wildcard_regex(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if ch == '*' {
            out.push_str(".*");
        } else {
            if "\\.+*?()|[]{}^$".contains(ch) {
                out.push('\\');
            }
            out.push(ch.to_ascii_lowercase());
        }
    }
    out
}

// Turn a Chrome match pattern into a regex source. Handles <all_urls>,
// *://host/*, and https://*.example.com/path*.
fn match_pattern_regex(pattern: &str) -> Option<String> {
    let p = pattern.trim().to_ascii_lowercase();
    if p.is_empty() {
        return None;
    }
    if p == "<all_urls>" {
        return Some("^(https?|file)://".to_string());
    }
    let (scheme, rest) = p.split_once("://")?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let scheme_re = if scheme == "*" { "https?".to_string() } else { escape_regex(scheme) };
    let host_re = if host == "*" || host.is_empty() {
        "[^/]+".to_string()
    } else if let Some(suffix) = host.strip_prefix("*.") {
        format!("([^/]+\\.)*{}", escape_regex(suffix))
    } else {
        escape_regex(host)
    };
    Some(format!("^{scheme_re}://{host_re}/{}", wildcard_regex(path)))
}

fn read_extension_file(folder: &std::path::Path, rel: &str) -> String {
    let rel = rel.trim_start_matches('/');
    fs::read_to_string(folder.join(rel)).unwrap_or_default()
}

// Build the script injected into every tab page: each enabled extension's
// CSS is added to the page head, then its JS runs. Chrome and Edge unpacked
// extensions use content_scripts with matches; our simple format uses js/css.
fn extensions_script() -> String {
    let disabled = disabled_extension_ids();
    let mut script = String::new();
    for (id, folder) in extension_folders() {
        if disabled.contains(&id) {
            continue;
        }
        let Ok(text) = fs::read_to_string(folder.join("manifest.json")) else {
            continue;
        };
        let Ok(manifest) = serde_json::from_str::<ExtensionManifest>(&text) else {
            continue;
        };
        // Chrome and Edge extensions run in WebView2 itself, not through this
        // simple content script injector. Only Swivly's own simple format goes here.
        if manifest.manifest_version.is_some() {
            continue;
        }

        // Each block is (match patterns, run_at, js, css).
        let mut blocks: Vec<(Vec<String>, String, String, String)> = Vec::new();
        if !manifest.js.is_empty() || !manifest.css.is_empty() {
            let js = manifest.js.iter().map(|f| read_extension_file(&folder, f)).collect::<Vec<_>>().join("\n");
            let css = manifest.css.iter().map(|f| read_extension_file(&folder, f)).collect::<Vec<_>>().join("\n");
            blocks.push((Vec::new(), manifest.run_at.clone(), js, css));
        }
        for cs in &manifest.content_scripts {
            let js = cs.js.iter().map(|f| read_extension_file(&folder, f)).collect::<Vec<_>>().join("\n");
            let css = cs.css.iter().map(|f| read_extension_file(&folder, f)).collect::<Vec<_>>().join("\n");
            if js.is_empty() && css.is_empty() {
                continue;
            }
            blocks.push((cs.matches.clone(), cs.run_at.clone(), js, css));
        }

        for (matches, run_at, js, css) in blocks {
            if js.trim().is_empty() && css.trim().is_empty() {
                continue;
            }
            let regexes: Vec<String> = matches
                .iter()
                .filter_map(|m| match_pattern_regex(m))
                .map(|r| format!("new RegExp({})", serde_json::to_string(&r).unwrap_or_default()))
                .collect();
            let match_check = if regexes.is_empty() {
                String::new()
            } else {
                format!("var pats = [{}]; if (!pats.some(function (r) {{ return r.test(location.href.toLowerCase()); }})) return;", regexes.join(", "))
            };
            let id_json = serde_json::to_string(&format!("swivly-ext-{id}")).unwrap_or_else(|_| "\"swivly-ext\"".into());
            let css_json = serde_json::to_string(&css).unwrap_or_else(|_| "\"\"".into());
            let inject_css = format!(
                "function swivlyAddCss() {{ try {{ if ({css_json} && document.head && !document.getElementById({id_json})) {{ var st = document.createElement('style'); st.id = {id_json}; st.textContent = {css_json}; document.head.appendChild(st); }} }} catch (e) {{}} }}\nif (document.readyState === 'loading') {{ document.addEventListener('DOMContentLoaded', swivlyAddCss); }} else {{ swivlyAddCss(); }}"
            );
            let late = matches!(run_at.as_str(), "end" | "document_end" | "document_idle");
            let js_wrapped = if late {
                format!("document.addEventListener('DOMContentLoaded', function () {{\n{js}\n}});")
            } else {
                js.clone()
            };
            script.push_str(&format!(
                "/* extension: {id} */\n(function () {{\n{match_check}\n{CHROME_SHIM}\n{inject_css}\ntry {{\n{js_wrapped}\n}} catch (e) {{ console.error('Swivly extension {id}:', e); }}\n}})();\n"
            ));
        }
    }
    script
}

fn open_folder(path: &std::path::Path) {
    let _ = fs::create_dir_all(path);
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer").arg(path).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

fn load_window_icon() -> Option<Icon> {
    let bytes = include_bytes!("../assets/branding/swivly-pfp.png");
    let decoder = png::Decoder::new(Cursor::new(bytes));
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let data = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for px in data.chunks_exact(3) {
                out.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
            out
        }
        _ => return None,
    };
    Icon::from_rgba(rgba, info.width, info.height).ok()
}

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(tag = "cmd", rename_all = "camelCase")]
enum Command {
    Ready,
    NewTab { url: Option<String> },
    CloseTab { id: u32 },
    CloseActive,
    ActivateTab { id: u32 },
    NextTab,
    PrevTab,
    Navigate { text: String },
    Back,
    Forward,
    Reload,
    Home,
    FocusContent,
    FocusAddress,
    ToggleBookmark,
    RemoveBookmark { url: String },
    SettingsOpen { open: bool },
    SetSettings { settings: Value },
    OpenRepo,
    DragWindow,
    ResizeWindow { dir: String },
    MinimizeWindow,
    ToggleMaximize,
    CloseWindow,
    ToggleExtension { id: String, enabled: bool },
    ReloadExtensions,
    OpenExtensionsFolder,
    OpenExtensionsSite,
    RefreshCatalog,
    AddExtensionSource { url: String },
    RemoveExtensionSource { url: String },
    InstallExtension { id: String, zip: String },
    InstallExtensionZip { path: String },
    OpenEngineDemo,
    OpenEngineTab,
    HistoryOpen { open: bool },
    ClearHistory,
    DownloadsOpen { open: bool },
    ClearDownloads,
    OpenDownloadsFolder,
    ReopenTab,
    DuplicateTab { id: u32 },
    CloseOtherTabs { id: u32 },
    CloseTabsToRight { id: u32 },
    FindOpen { open: bool },
    FindInPage { text: String, forward: bool },
    Zoom { dir: i32 },
    MenuOpen { open: bool },
    ExportData,
    ImportData,
    AccountAuth { mode: String, server: String, email: String, password: String },
    AccountLogOut,
    AccountSync,
    OpenAccountPage { server: String },
    CommandOpen { open: bool },
    MoveTab { id: u32, target: u32, after: bool },
    ImportPasswords { path: String },
    DeletePassword { id: String },
    ClearPasswords,
    ImportChromeExtensions,
}

enum UserEvent {
    Command(Command),
    TabTitle(u32, String),
    TabUrl(u32, String),
    TabLoad(u32, bool),
    NewWindow(u32, String),
    OpenEngine { url: Option<String> },
    EngineLoaded { url: String, result: Result<String, String> },
    DownloadDone(String, Option<String>, bool),
    CatalogLoaded(Vec<CatalogItem>, Vec<String>),
    ExtensionInstalled(String, Result<String, String>),
    AccountAuthed(Result<(String, String, String), String>),
    AccountSynced(Result<SyncOutcome, String>, String),
    ChromeExtensionsImported(Result<usize, String>),
    OpenUrl(String),
}

// ---------------------------------------------------------------------------
// App state
// ---------------------------------------------------------------------------

struct Tab {
    id: u32,
    webview: WebView,
    url: String,
    title: String,
    loading: bool,
}

struct App {
    window: Window,
    ui: WebView,
    tabs: Vec<Tab>,
    next_id: u32,
    active: Option<u32>,
    settings_open: bool,
    settings: Settings,
    bookmarks: Vec<Bookmark>,
    extensions: Vec<ExtensionInfo>,
    extension_sources: Vec<String>,
    catalog: Vec<CatalogItem>,
    extension_message: String,
    account: Account,
    account_message: String,
    password_message: String,
    command_open: bool,
    engine: Option<EngineWindow>,
    history: Vec<HistoryEntry>,
    history_open: bool,
    downloads: Vec<DownloadEntry>,
    downloads_open: bool,
    find_open: bool,
    menu_open: bool,
    closed_tabs: Vec<String>,
    zoom: HashMap<String, f64>,
    proxy: EventLoopProxy<UserEvent>,
    quit: bool,
    last_maximized: bool,
}

impl App {
    fn scale(&self) -> f64 {
        self.window.scale_factor()
    }

    fn logical_size(&self) -> (f64, f64) {
        let size = self.window.inner_size();
        let scale = self.scale();
        (size.width as f64 / scale, size.height as f64 / scale)
    }

    fn page_bounds(&self) -> Rect {
        let (width, height) = self.logical_size();
        // The find bar sits in a thin strip between the chrome and the page.
        let top = CHROME_HEIGHT + if self.find_open { 40.0 } else { 0.0 };
        Rect {
            position: LogicalPosition::new(0.0, top).into(),
            size: LogicalSize::new(width, (height - top).max(0.0)).into(),
        }
    }

    fn page_visible(&self) -> bool {
        !self.settings_open
            && !self.history_open
            && !self.downloads_open
            && !self.menu_open
            && !self.command_open
    }

    fn full_bounds(&self) -> Rect {
        let (width, height) = self.logical_size();
        Rect {
            position: LogicalPosition::new(0.0, 0.0).into(),
            size: LogicalSize::new(width, height).into(),
        }
    }

    fn has_page(tab: &Tab) -> bool {
        !tab.url.is_empty()
    }

    // Show the active page under the chrome, or leave the area to the UI.
    fn layout(&self) {
        let _ = self.ui.set_bounds(self.full_bounds());
        let page = self.page_bounds();
        for tab in &self.tabs {
            let _ = tab.webview.set_bounds(Rect {
                position: page.position,
                size: page.size,
            });
            let visible = self.active == Some(tab.id) && self.page_visible() && Self::has_page(tab);
            let _ = tab.webview.set_visible(visible);
        }
    }

    fn active_tab(&self) -> Option<&Tab> {
        self.tabs.iter().find(|tab| Some(tab.id) == self.active)
    }

    fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        let active = self.active;
        self.tabs.iter_mut().find(|tab| Some(tab.id) == active)
    }

    fn focus_active(&self) {
        match self.active_tab() {
            Some(tab) if self.page_visible() && Self::has_page(tab) => {
                let _ = tab.webview.focus();
            }
            _ => {
                let _ = self.ui.focus();
            }
        }
    }

    fn focus_address(&self) {
        let _ = self.ui.focus();
        let _ = self
            .ui
            .evaluate_script("window.__swivlyFocusAddress && window.__swivlyFocusAddress()");
    }

    fn state_json(&self) -> Value {
        let tabs: Vec<Value> = self
            .tabs
            .iter()
            .map(|tab| {
                serde_json::json!({
                    "id": tab.id,
                    "title": tab.title,
                    "url": tab.url,
                    "loading": tab.loading,
                    "canGoBack": tab.webview.can_go_back().unwrap_or(false),
                    "canGoForward": tab.webview.can_go_forward().unwrap_or(false),
                })
            })
            .collect();
        serde_json::json!({
            "tabs": tabs,
            "activeId": self.active,
            "settingsOpen": self.settings_open,
            "settings": self.settings,
            "bookmarks": self.bookmarks,
            "extensions": self.extensions,
            "extensionSources": self.extension_sources,
            "catalog": self.catalog,
            "extensionMessage": self.extension_message,
            "account": {
                "server": self.account.server,
                "email": self.account.email,
                "signedIn": !self.account.token.is_empty(),
                "lastSync": self.account.last_sync,
            },
            "accountMessage": self.account_message,
            "passwords": password_infos(&load_passwords()),
            "passwordMessage": self.password_message,
            "commandOpen": self.command_open,
            "history": self.history,
            "historyOpen": self.history_open,
            "downloads": self.downloads,
            "downloadsOpen": self.downloads_open,
            "findOpen": self.find_open,
            "menuOpen": self.menu_open,
            "zoom": self
                .active_tab()
                .map(|t| self.zoom.get(&host_of(&t.url)).copied().unwrap_or(1.0))
                .unwrap_or(1.0),
            "maximized": self.window.is_maximized(),
            "version": APP_VERSION,
        })
    }

    // The smaller state sent to the extensions site's manager page.
    fn extension_state_json(&self) -> Value {
        serde_json::json!({
            "extensions": self.extensions,
            "extensionSources": self.extension_sources,
            "catalog": self.catalog,
            "extensionMessage": self.extension_message,
            "extensionsSite": EXTENSIONS_SITE,
            "version": APP_VERSION,
        })
    }

    fn broadcast(&self) {
        let state = self.state_json().to_string();
        let _ = self
            .ui
            .evaluate_script(&format!("window.__swivlyState && window.__swivlyState({state})"));
        // The extensions site manages extensions, so it gets its own state too.
        let ext_state = self.extension_state_json().to_string();
        let script =
            format!("window.__swivlyState && window.__swivlyState({ext_state})");
        for tab in &self.tabs {
            if is_extension_manager_url(&tab.url) {
                let _ = tab.webview.evaluate_script(&script);
            }
        }
    }

    // -----------------------------------------------------------------------
    // Tabs
    // -----------------------------------------------------------------------

    fn create_tab(&mut self, url: Option<String>, activate: bool) {
        let id = self.next_id;
        self.next_id += 1;

        let proxy = self.proxy.clone();
        let nav_proxy = proxy.clone();
        let load_proxy = proxy.clone();
        let title_proxy = proxy.clone();
        let popup_proxy = proxy.clone();
        let keys_proxy = proxy.clone();
        let download_proxy = proxy.clone();

        let mut web_context = WebContext::new(Some(webview_data_dir()));
        let builder = WebViewBuilder::new_with_web_context(&mut web_context);
        #[cfg(windows)]
        let builder = builder.with_browser_extensions_enabled(true);
        let init_script = format!("{SHORTCUT_SCRIPT}\n{}\n{}", password_script(), extensions_script());
        let builder = builder
            .with_bounds(self.page_bounds())
            .with_visible(false)
            .with_devtools(cfg!(debug_assertions))
            .with_initialization_script(init_script)
            .with_document_title_changed_handler(move |title| {
                let _ = title_proxy.send_event(UserEvent::TabTitle(id, title));
            })
            .with_navigation_handler(move |url| {
                let _ = nav_proxy.send_event(UserEvent::TabUrl(id, url));
                true
            })
            .with_on_page_load_handler(move |event, _url| {
                let started = matches!(event, PageLoadEvent::Started);
                let _ = load_proxy.send_event(UserEvent::TabLoad(id, started));
            })
            .with_new_window_req_handler(move |url, _features| {
                let _ = popup_proxy.send_event(UserEvent::NewWindow(id, url));
                NewWindowResponse::Deny
            })
            .with_download_completed_handler(move |url, path, ok| {
                let _ = download_proxy.send_event(UserEvent::DownloadDone(
                    url,
                    path.map(|p| p.to_string_lossy().into_owned()),
                    ok,
                ));
            })
            .with_ipc_handler(move |request| {
                if let Ok(command) = serde_json::from_str::<Command>(request.body()) {
                    let _ = keys_proxy.send_event(UserEvent::Command(command));
                }
            });

        let builder = match &url {
            Some(target) => builder.with_url(target),
            None => builder,
        };

        let webview = match builder.build_as_child(&self.window) {
            Ok(webview) => webview,
            Err(err) => {
                eprintln!("Swivly: could not open a tab: {err}");
                return;
            }
        };

        let tab = Tab {
            id,
            webview,
            url: url.clone().unwrap_or_default(),
            title: String::from("New Tab"),
            loading: url.is_some(),
        };
        self.tabs.push(tab);

        if activate {
            self.active = Some(id);
        }
        self.layout();
        if activate {
            self.focus_active();
        }
        self.broadcast();
    }

    fn select_tab(&mut self, id: u32) {
        if !self.tabs.iter().any(|tab| tab.id == id) {
            return;
        }
        self.active = Some(id);
        self.layout();
        self.focus_active();
        self.broadcast();
    }

    fn close_tab(&mut self, id: u32) {
        let Some(pos) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        // Remember the closed page so Ctrl+Shift+T can bring it back.
        if is_web_url(&self.tabs[pos].url) {
            self.closed_tabs.push(self.tabs[pos].url.clone());
            if self.closed_tabs.len() > 20 {
                self.closed_tabs.remove(0);
            }
        }
        self.tabs.remove(pos);

        if self.tabs.is_empty() {
            self.active = None;
            self.create_tab(None, true);
            return;
        }
        if self.active == Some(id) {
            let next = self.tabs.get(pos).or_else(|| self.tabs.last());
            self.active = next.map(|tab| tab.id);
        }
        self.layout();
        self.focus_active();
        self.broadcast();
    }

    fn cycle_tab(&mut self, step: isize) {
        if self.tabs.len() < 2 {
            return;
        }
        let Some(pos) = self.tabs.iter().position(|tab| Some(tab.id) == self.active) else {
            return;
        };
        let len = self.tabs.len() as isize;
        let next = (pos as isize + step).rem_euclid(len) as usize;
        let id = self.tabs[next].id;
        self.select_tab(id);
    }

    // -----------------------------------------------------------------------
    // Navigation
    // -----------------------------------------------------------------------

    fn to_target(&self, input: &str) -> Option<String> {
        let text = input.trim();
        if text.is_empty() {
            return None;
        }
        if text.contains("://") || text.starts_with("about:") || text.starts_with("data:") {
            return Some(text.to_string());
        }
        let lower = text.to_ascii_lowercase();
        if lower.starts_with("localhost") || lower.starts_with("127.0.0.1") {
            return Some(format!("http://{text}"));
        }
        // A single word with a dot and a short suffix is a web address.
        let no_spaces = !text.contains(char::is_whitespace);
        let dot = text.find('.');
        if no_spaces && dot.is_some() && text.rsplit('.').next().map_or(false, |tld| {
            let tld = tld.split(['/', ':', '?', '#']).next().unwrap_or("");
            tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic())
        }) {
            return Some(format!("https://{text}"));
        }
        let engine = search_prefix(&self.settings.search_engine);
        Some(format!("{engine}{}", url_encode(text)))
    }

    fn load_in_active(&mut self, target: String) {
        let home_blank = target == "about:blank";
        if let Some(tab) = self.active_tab_mut() {
            tab.url = if home_blank { String::new() } else { target.clone() };
            tab.loading = true;
            let _ = tab.webview.load_url(&target);
        }
        self.layout();
        self.broadcast();
    }

    fn navigate(&mut self, input: &str) {
        let Some(target) = self.to_target(input) else {
            return;
        };
        if target.starts_with("swivly://") {
            self.go_home();
            return;
        }
        self.load_in_active(target);
    }

    fn go_home(&mut self) {
        let home = self.settings.homepage.clone();
        if home.is_empty() || home == "newtab" || home.starts_with("swivly://") {
            if let Some(tab) = self.active_tab_mut() {
                tab.title = String::from("New Tab");
                tab.loading = false;
                // Keep the url empty so the UI draws the new tab page.
                tab.url = String::new();
                let _ = tab.webview.load_url("about:blank");
            }
            self.layout();
            self.broadcast();
        } else if let Some(target) = self.to_target(&home) {
            self.load_in_active(target);
        }
    }

    fn reload(&mut self) {
        if let Some(tab) = self.active_tab_mut() {
            if !tab.url.is_empty() {
                tab.loading = true;
                let _ = tab.webview.reload();
            }
        }
        self.broadcast();
    }

    fn go_back(&mut self) {
        if let Some(tab) = self.active_tab() {
            let _ = tab.webview.go_back();
        }
    }

    fn go_forward(&mut self) {
        if let Some(tab) = self.active_tab() {
            let _ = tab.webview.go_forward();
        }
    }

    // -----------------------------------------------------------------------
    // Bookmarks
    // -----------------------------------------------------------------------

    fn toggle_bookmark(&mut self) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        if !is_web_url(&tab.url) {
            return;
        }
        let url = tab.url.clone();
        if let Some(pos) = self.bookmarks.iter().position(|b| b.url == url) {
            self.bookmarks.remove(pos);
        } else {
            let title = if tab.title.trim().is_empty() { url.clone() } else { tab.title.clone() };
            self.bookmarks.push(Bookmark { title, url });
        }
        save_bookmarks(&self.bookmarks);
        self.broadcast();
    }

    fn remove_bookmark(&mut self, url: &str) {
        self.bookmarks.retain(|b| b.url != url);
        save_bookmarks(&self.bookmarks);
        self.broadcast();
    }

    // -----------------------------------------------------------------------
    // Settings
    // -----------------------------------------------------------------------

    fn set_settings(&mut self, patch: Value) {
        let (Value::Object(mut base), Value::Object(patch)) =
            (serde_json::to_value(&self.settings).unwrap_or(Value::Null), patch)
        else {
            return;
        };
        for (key, value) in patch {
            if base.contains_key(&key) {
                base.insert(key, value);
            }
        }
        if let Ok(next) = serde_json::from_value::<Settings>(Value::Object(base)) {
            self.settings = next;
            save_settings(&self.settings);
            self.broadcast();
        }
    }

    // Turn the native Chrome and Edge extensions on or off to match the
    // saved list. The UI webview shares the WebView2 profile with the tabs.
    fn apply_native_extensions(&mut self) {
        native_ext::sync_native_extensions(&self.ui);
    }

    fn refresh_catalog(&mut self) {
        let sources = self.extension_sources.clone();
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let (items, errors) = fetch_catalog(&sources);
            let _ = proxy.send_event(UserEvent::CatalogLoaded(items, errors));
        });
    }

    // The data that goes to the account, as one JSON value.
    fn sync_snapshot(&self) -> Value {
        serde_json::json!({
            "settings": self.settings,
            "bookmarks": self.bookmarks,
            "extensionSources": self.extension_sources,
            "zoom": self.zoom,
        })
    }

    // Load account data onto this computer.
    fn apply_sync_data(&mut self, data: &Value) {
        let Ok(parsed) = serde_json::from_value::<SyncData>(data.clone()) else {
            return;
        };
        if let Some(settings) = parsed.settings {
            self.settings = settings;
            save_settings(&self.settings);
        }
        if let Some(bookmarks) = parsed.bookmarks {
            self.bookmarks = bookmarks;
            save_bookmarks(&self.bookmarks);
        }
        if let Some(sources) = parsed.extension_sources {
            self.extension_sources = sources.iter().filter(|s| is_web_url(s)).cloned().collect();
            save_extension_sources(&self.extension_sources);
            self.refresh_catalog();
        }
        if let Some(zoom) = parsed.zoom {
            self.zoom = zoom;
            save_zoom(&self.zoom);
        }
    }

    fn set_settings_open(&mut self, open: bool) {
        self.settings_open = open;
        if open {
            self.history_open = false;
            self.downloads_open = false;
            self.menu_open = false;
            self.command_open = false;
            self.refresh_catalog();
        }
        self.layout();
        self.focus_active();
        self.broadcast();
    }

    fn set_overlay(&mut self, which: &str, open: bool) {
        match which {
            "history" => self.history_open = open,
            "downloads" => self.downloads_open = open,
            _ => {}
        }
        if open {
            self.settings_open = false;
            if which != "history" {
                self.history_open = false;
            }
            if which != "downloads" {
                self.downloads_open = false;
            }
            self.menu_open = false;
            self.command_open = false;
        }
        self.layout();
        self.focus_active();
        self.broadcast();
    }

    // Add a page to history. The newest page is first. Visiting the page that
    // is already first only updates its title and time.
    fn record_history(&mut self, url: &str, title: &str) {
        if !is_web_url(url) {
            return;
        }
        let time = now_secs();
        if let Some(first) = self.history.first_mut() {
            if first.url == url {
                if !title.is_empty() && title != "Untitled" && title != "New Tab" {
                    first.title = title.to_string();
                }
                first.time = time;
                save_history(&self.history);
                return;
            }
        }
        self.history.insert(0, HistoryEntry { url: url.to_string(), title: title.to_string(), time });
        if self.history.len() > 300 {
            self.history.truncate(300);
        }
        save_history(&self.history);
    }

    // -----------------------------------------------------------------------
    // Events
    // -----------------------------------------------------------------------

    fn handle_command(&mut self, command: Command) {
        match command {
            Command::Ready => self.broadcast(),
            Command::NewTab { url } => self.create_tab(url.filter(|u| !u.is_empty()), true),
            Command::CloseTab { id } => self.close_tab(id),
            Command::CloseActive => {
                if let Some(id) = self.active {
                    self.close_tab(id);
                }
            }
            Command::ActivateTab { id } => self.select_tab(id),
            Command::NextTab => self.cycle_tab(1),
            Command::PrevTab => self.cycle_tab(-1),
            Command::Navigate { text } => self.navigate(&text),
            Command::Back => self.go_back(),
            Command::Forward => self.go_forward(),
            Command::Reload => self.reload(),
            Command::Home => self.go_home(),
            Command::FocusContent => self.focus_active(),
            Command::FocusAddress => self.focus_address(),
            Command::ToggleBookmark => self.toggle_bookmark(),
            Command::RemoveBookmark { url } => self.remove_bookmark(&url),
            Command::SettingsOpen { open } => self.set_settings_open(open),
            Command::SetSettings { settings } => self.set_settings(settings),
            Command::OpenRepo => self.create_tab(Some(REPO_URL.to_string()), true),
            Command::DragWindow => {
                if !self.window.is_maximized() {
                    let _ = self.window.drag_window();
                }
            }
            Command::ResizeWindow { dir } => {
                let direction = match dir.as_str() {
                    "n" => ResizeDirection::North,
                    "s" => ResizeDirection::South,
                    "e" => ResizeDirection::East,
                    "w" => ResizeDirection::West,
                    "ne" => ResizeDirection::NorthEast,
                    "nw" => ResizeDirection::NorthWest,
                    "se" => ResizeDirection::SouthEast,
                    "sw" => ResizeDirection::SouthWest,
                    _ => return,
                };
                let _ = self.window.drag_resize_window(direction);
            }
            Command::MinimizeWindow => self.window.set_minimized(true),
            Command::ToggleMaximize => {
                let next = !self.window.is_maximized();
                self.window.set_maximized(next);
                self.last_maximized = next;
                self.layout();
                self.broadcast();
            }
            Command::CloseWindow => self.quit = true,
            Command::ToggleExtension { id, enabled } => {
                let mut disabled = disabled_extension_ids();
                if enabled {
                    disabled.retain(|d| d != &id);
                } else if !disabled.contains(&id) {
                    disabled.push(id);
                }
                save_disabled_extensions(&disabled);
                self.extensions = scan_extensions();
                self.apply_native_extensions();
                self.broadcast();
            }
            Command::ReloadExtensions => {
                self.extensions = scan_extensions();
                self.apply_native_extensions();
                self.broadcast();
            }
            Command::OpenExtensionsFolder => open_folder(&extensions_dir()),
            Command::OpenExtensionsSite => {
                self.extension_message = String::from("Loading extension list...");
                self.create_tab(Some(EXTENSIONS_SITE.to_string()), true);
                self.refresh_catalog();
            }
            Command::RefreshCatalog => {
                self.extension_message = String::from("Loading extension list...");
                self.broadcast();
                self.refresh_catalog();
            }
            Command::AddExtensionSource { url } => {
                let url = url.trim().to_string();
                if is_web_url(&url) && !self.extension_sources.contains(&url) {
                    self.extension_sources.push(url);
                    save_extension_sources(&self.extension_sources);
                    self.extension_message = String::from("Loading extension list...");
                    self.broadcast();
                    self.refresh_catalog();
                }
            }
            Command::RemoveExtensionSource { url } => {
                self.extension_sources.retain(|s| s != &url);
                save_extension_sources(&self.extension_sources);
                self.extension_message = String::from("Loading extension list...");
                self.broadcast();
                self.refresh_catalog();
            }
            Command::InstallExtension { id, zip } => {
                if !is_web_url(&zip) {
                    return;
                }
                let proxy = self.proxy.clone();
                let name = if id.trim().is_empty() { String::from("extension") } else { id };
                self.extension_message = format!("Installing {name}...");
                self.broadcast();
                std::thread::spawn(move || {
                    let result = http_get(&zip).and_then(|bytes| install_extension_zip(&bytes, &name));
                    let _ = proxy.send_event(UserEvent::ExtensionInstalled(name, result));
                });
            }
            Command::InstallExtensionZip { path } => {
                let path = path.trim().to_string();
                if path.is_empty() {
                    return;
                }
                let proxy = self.proxy.clone();
                let label = path.rsplit(['/', '\\']).next().unwrap_or(&path).to_string();
                self.extension_message = format!("Installing {label}...");
                self.broadcast();
                std::thread::spawn(move || {
                    let result = read_zip_source(&path)
                        .and_then(|(bytes, id)| install_extension_zip(&bytes, &id));
                    let _ = proxy.send_event(UserEvent::ExtensionInstalled(label, result));
                });
            }
            Command::OpenEngineDemo => {
                let _ = self.proxy.send_event(UserEvent::OpenEngine { url: None });
            }
            Command::OpenEngineTab => {
                let url = self.active_tab().map(|t| t.url.clone()).filter(|u| !u.is_empty());
                let _ = self.proxy.send_event(UserEvent::OpenEngine { url });
            }
            Command::HistoryOpen { open } => self.set_overlay("history", open),
            Command::DownloadsOpen { open } => self.set_overlay("downloads", open),
            Command::ClearHistory => {
                self.history.clear();
                save_history(&self.history);
                self.broadcast();
            }
            Command::ClearDownloads => {
                self.downloads.clear();
                save_downloads(&self.downloads);
                self.broadcast();
            }
            Command::OpenDownloadsFolder => open_folder(&downloads_dir()),
            Command::ReopenTab => {
                if let Some(url) = self.closed_tabs.pop() {
                    self.create_tab(Some(url), true);
                }
            }
            Command::DuplicateTab { id } => {
                let url = self
                    .tabs
                    .iter()
                    .find(|t| t.id == id)
                    .map(|t| t.url.clone())
                    .filter(|u| is_web_url(u));
                self.create_tab(url, true);
            }
            Command::CloseOtherTabs { id } => {
                if self.tabs.iter().any(|t| t.id == id) {
                    for tab in &self.tabs {
                        if tab.id != id && is_web_url(&tab.url) {
                            self.closed_tabs.push(tab.url.clone());
                        }
                    }
                    if self.closed_tabs.len() > 20 {
                        let extra = self.closed_tabs.len() - 20;
                        self.closed_tabs.drain(0..extra);
                    }
                    self.tabs.retain(|t| t.id == id);
                    self.active = Some(id);
                    self.layout();
                    self.focus_active();
                    self.broadcast();
                }
            }
            Command::CloseTabsToRight { id } => {
                if let Some(pos) = self.tabs.iter().position(|t| t.id == id) {
                    for tab in &self.tabs[pos + 1..] {
                        if is_web_url(&tab.url) {
                            self.closed_tabs.push(tab.url.clone());
                        }
                    }
                    if self.closed_tabs.len() > 20 {
                        let extra = self.closed_tabs.len() - 20;
                        self.closed_tabs.drain(0..extra);
                    }
                    self.tabs.truncate(pos + 1);
                    if !self.tabs.iter().any(|t| Some(t.id) == self.active) {
                        self.active = Some(id);
                    }
                    self.layout();
                    self.focus_active();
                    self.broadcast();
                }
            }
            Command::FindOpen { open } => {
                self.find_open = open;
                self.layout();
                if open {
                    let _ = self.ui.focus();
                } else {
                    self.focus_active();
                }
                self.broadcast();
            }
            Command::FindInPage { text, forward } => {
                if text.is_empty() {
                    return;
                }
                let Some(url) = self.active_tab().map(|t| t.url.clone()) else { return };
                if !is_web_url(&url) {
                    return;
                }
                let term = serde_json::to_string(&text).unwrap_or_else(|_| "\"\"".into());
                let back = if forward { "false" } else { "true" };
                let js = format!("window.find({term}, false, {back}, true, false, true, false)");
                if let Some(tab) = self.active_tab() {
                    let _ = tab.webview.evaluate_script(&js);
                }
            }
            Command::Zoom { dir } => {
                let Some(url) = self.active_tab().map(|t| t.url.clone()) else { return };
                let host = host_of(&url);
                if host.is_empty() {
                    return;
                }
                let current = self.zoom.get(&host).copied().unwrap_or(1.0);
                let next = if dir == 0 {
                    1.0
                } else if dir > 0 {
                    (current * 1.1).min(3.0)
                } else {
                    (current / 1.1).max(0.3)
                };
                let next = (next * 100.0).round() / 100.0;
                if (next - 1.0).abs() < 0.01 {
                    self.zoom.remove(&host);
                } else {
                    self.zoom.insert(host, next);
                }
                save_zoom(&self.zoom);
                if let Some(tab) = self.active_tab() {
                    let _ = tab.webview.zoom(next);
                }
                self.broadcast();
            }
            Command::MenuOpen { open } => {
                self.menu_open = open;
                self.layout();
                self.focus_active();
                self.broadcast();
            }
            Command::ExportData => {
                let dir = data_dir();
                let _ = fs::create_dir_all(&dir);
                let backup = serde_json::json!({
                    "settings": self.settings,
                    "bookmarks": self.bookmarks,
                });
                if let Ok(text) = serde_json::to_string_pretty(&backup) {
                    let _ = fs::write(dir.join("backup.json"), text);
                }
                self.broadcast();
            }
            Command::ImportData => {
                let dir = data_dir();
                let Ok(text) = fs::read_to_string(dir.join("backup.json")) else { return };
                let Ok(value) = serde_json::from_str::<Value>(&text) else { return };
                if let Some(s) = value.get("settings") {
                    if let Ok(next) = serde_json::from_value::<Settings>(s.clone()) {
                        self.settings = next;
                        save_settings(&self.settings);
                    }
                }
                if let Some(b) = value.get("bookmarks") {
                    if let Ok(next) = serde_json::from_value::<Vec<Bookmark>>(b.clone()) {
                        self.bookmarks = next;
                        save_bookmarks(&self.bookmarks);
                    }
                }
                self.broadcast();
            }
            Command::AccountAuth { mode, server, email, password } => {
                let server = server.trim().trim_end_matches('/').to_string();
                if !is_web_url(&server) {
                    self.account_message = String::from("Enter the account server URL first.");
                    self.broadcast();
                    return;
                }
                let signup = mode == "signup";
                let path = if signup { "api/signup" } else { "api/login" };
                self.account_message = if signup {
                    String::from("Making your account...")
                } else {
                    String::from("Logging in...")
                };
                self.broadcast();
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    let result = api_request(
                        "POST",
                        &api_url(&server, path),
                        None,
                        Some(serde_json::json!({ "email": email, "password": password })),
                    )
                    .and_then(|value| {
                        let token = value
                            .get("token")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let saved_email = value
                            .get("email")
                            .and_then(|v| v.as_str())
                            .unwrap_or(&email)
                            .to_string();
                        if token.is_empty() {
                            return Err(String::from("The account server did not return a token."));
                        }
                        Ok((server, saved_email, token))
                    });
                    let _ = proxy.send_event(UserEvent::AccountAuthed(result));
                });
            }
            Command::AccountLogOut => {
                let token = self.account.token.clone();
                let server = self.account.server.clone();
                self.account.token.clear();
                self.account.email.clear();
                self.account.last_sync = 0;
                self.account.last_hash.clear();
                save_account(&self.account);
                self.account_message = String::from("Logged out.");
                if !token.is_empty() && is_web_url(&server) {
                    std::thread::spawn(move || {
                        let _ = api_request("POST", &api_url(&server, "api/logout"), Some(&token), None);
                    });
                }
                self.broadcast();
            }
            Command::AccountSync => {
                if self.account.token.is_empty() {
                    self.account_message = String::from("Log in first.");
                    self.broadcast();
                    return;
                }
                let snapshot = self.sync_snapshot();
                let local_hash = hash_text(&snapshot.to_string());
                let account = self.account.clone();
                self.account_message = String::from("Syncing...");
                self.broadcast();
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    let result = sync_now(&account, &snapshot, &local_hash);
                    let _ = proxy.send_event(UserEvent::AccountSynced(result, local_hash));
                });
            }
            Command::OpenAccountPage { server } => {
                let server = server.trim().trim_end_matches('/');
                if is_web_url(server) {
                    self.create_tab(Some(format!("{server}/account/")), true);
                }
            }
            Command::CommandOpen { open } => {
                self.command_open = open;
                if open {
                    self.menu_open = false;
                }
                self.layout();
                if open {
                    let _ = self.ui.focus();
                } else {
                    self.focus_active();
                }
                self.broadcast();
            }
            Command::MoveTab { id, target, after } => {
                let Some(from) = self.tabs.iter().position(|t| t.id == id) else {
                    return;
                };
                if id == target {
                    return;
                }
                let tab = self.tabs.remove(from);
                let Some(pos) = self.tabs.iter().position(|t| t.id == target) else {
                    self.tabs.insert(from, tab);
                    return;
                };
                let to = if after { pos + 1 } else { pos };
                self.tabs.insert(to, tab);
                self.save_session();
                self.layout();
                self.broadcast();
            }
            Command::ImportPasswords { path } => {
                let raw = if path.trim().is_empty() {
                    downloads_dir().join("passwords.csv")
                } else {
                    PathBuf::from(path.trim())
                };
                self.password_message = match fs::read_to_string(&raw) {
                    Ok(text) => {
                        let found = parse_password_csv(&text);
                        if found.is_empty() {
                            String::from(
                                "No passwords found in that file. Export the CSV from Chrome, Edge, or Firefox first.",
                            )
                        } else {
                            let mut items = load_passwords();
                            let mut added = 0usize;
                            let mut updated = 0usize;
                            for (i, entry) in found.into_iter().enumerate() {
                                let secret = protect_secret(&entry.secret);
                                if let Some(old) = items
                                    .iter_mut()
                                    .find(|p| p.host == entry.host && p.username == entry.username)
                                {
                                    old.name = entry.name;
                                    old.url = entry.url;
                                    old.secret = secret;
                                    updated += 1;
                                } else {
                                    items.push(PasswordEntry {
                                        id: new_password_id(i),
                                        name: entry.name,
                                        url: entry.url,
                                        host: entry.host,
                                        username: entry.username,
                                        secret,
                                    });
                                    added += 1;
                                }
                            }
                            save_passwords(&items);
                            format!(
                                "Imported {added} passwords and updated {updated}. They fill in on their sites in new tabs."
                            )
                        }
                    }
                    Err(err) => format!("Could not read {}: {err}", raw.display()),
                };
                self.broadcast();
            }
            Command::DeletePassword { id } => {
                let mut items = load_passwords();
                items.retain(|p| p.id != id);
                save_passwords(&items);
                self.password_message = String::from("Password removed.");
                self.broadcast();
            }
            Command::ClearPasswords => {
                save_passwords(&[]);
                self.password_message = String::from("All saved passwords were removed.");
                self.broadcast();
            }
            Command::ImportChromeExtensions => {
                self.extension_message = String::from("Looking for Chrome and Edge extensions...");
                self.broadcast();
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    let result = import_chrome_extensions();
                    let _ = proxy.send_event(UserEvent::ChromeExtensionsImported(result));
                });
            }
        }
    }

    fn handle_user_event(&mut self, event: UserEvent) {
        match event {
            UserEvent::Command(command) => self.handle_command(command),
            UserEvent::TabTitle(id, title) => {
                let mut url = String::new();
                let mut clean = title;
                if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
                    clean = if clean.is_empty() { String::from("Untitled") } else { clean };
                    tab.title = clean.clone();
                    url = tab.url.clone();
                }
                if let Some(first) = self.history.first_mut() {
                    if first.url == url && !clean.is_empty() && clean != "Untitled" && first.title != clean {
                        first.title = clean;
                        save_history(&self.history);
                    }
                }
                self.broadcast();
            }
            UserEvent::TabUrl(id, url) => {
                if url == "about:blank" {
                    return;
                }
                let mut found = false;
                let mut title = String::new();
                let factor = self.zoom.get(&host_of(&url)).copied().unwrap_or(1.0);
                if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
                    tab.url = url.clone();
                    title = tab.title.clone();
                    let _ = tab.webview.zoom(factor);
                    found = true;
                }
                if found {
                    self.record_history(&url, &title);
                    // Save the session now too, so a crash does not lose tabs.
                    self.save_session();
                    self.layout();
                    self.broadcast();
                }
            }
            UserEvent::TabLoad(id, started) => {
                if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
                    tab.loading = started;
                }
                self.broadcast();
            }
            UserEvent::NewWindow(id, url) => {
                if is_web_url(&url) && self.tabs.iter().any(|tab| tab.id == id) {
                    self.create_tab(Some(url), true);
                }
            }
            UserEvent::OpenEngine { .. } => {}
            UserEvent::DownloadDone(url, path, ok) => {
                self.downloads.insert(
                    0,
                    DownloadEntry { url, path: path.unwrap_or_default(), ok, time: now_secs() },
                );
                if self.downloads.len() > 50 {
                    self.downloads.truncate(50);
                }
                save_downloads(&self.downloads);
                self.broadcast();
            }
            UserEvent::CatalogLoaded(items, errors) => {
                self.catalog = items;
                self.extension_message = if errors.is_empty() {
                    if self.catalog.is_empty() {
                        if self.extension_sources.is_empty() {
                            String::from("No extension sources yet. Add a source URL below.")
                        } else {
                            String::from("No extensions found in your sources.")
                        }
                    } else {
                        String::new()
                    }
                } else {
                    format!("Could not load: {}", errors.join("; "))
                };
                self.broadcast();
            }
            UserEvent::ExtensionInstalled(label, result) => {
                self.extension_message = match result {
                    Ok(id) => format!(
                        "Installed {id}. New tabs use it. Restart Swivly to load it in tabs that are already open."
                    ),
                    Err(err) => format!("Could not install {label}: {err}"),
                };
                self.extensions = scan_extensions();
                self.apply_native_extensions();
                let installed: Vec<String> = self.extensions.iter().map(|e| e.id.clone()).collect();
                for item in &mut self.catalog {
                    item.installed = installed.contains(&item.id);
                }
                self.broadcast();
            }
            UserEvent::AccountAuthed(result) => {
                match result {
                    Ok((server, email, token)) => {
                        self.account = Account {
                            server,
                            email: email.clone(),
                            token,
                            last_sync: 0,
                            last_hash: String::new(),
                        };
                        save_account(&self.account);
                        self.account_message = format!(
                            "Signed in as {email}. Press Sync now to load or save your data."
                        );
                    }
                    Err(err) => self.account_message = format!("Could not sign in: {err}"),
                }
                self.broadcast();
            }
            UserEvent::AccountSynced(result, local_hash) => {
                match result {
                    Ok(SyncOutcome::UpToDate) => {
                        self.account_message = String::from("Everything is up to date.");
                    }
                    Ok(SyncOutcome::Pushed(updated)) => {
                        self.account.last_sync = updated;
                        self.account.last_hash = local_hash;
                        save_account(&self.account);
                        self.account_message = String::from("Synced. Your data is saved to your account.");
                    }
                    Ok(SyncOutcome::Pulled(data, updated)) => {
                        self.apply_sync_data(&data);
                        let snapshot = self.sync_snapshot();
                        self.account.last_hash = hash_text(&snapshot.to_string());
                        self.account.last_sync = updated;
                        save_account(&self.account);
                        self.account_message = String::from("Synced. Your saved data was loaded.");
                    }
                    Err(err) => {
                        self.account_message = format!("Sync failed: {err}");
                    }
                }
                self.broadcast();
            }
            UserEvent::ChromeExtensionsImported(result) => {
                match result {
                    Ok(count) => {
                        self.extensions = scan_extensions();
                        self.apply_native_extensions();
                        self.extension_message = if count == 0 {
                            String::from(
                                "No new Chrome or Edge extensions found. Extensions already imported are kept.",
                            )
                        } else {
                            format!(
                                "Imported {count} Chrome or Edge extensions. Restart Swivly if one does not start."
                            )
                        };
                    }
                    Err(err) => self.extension_message = format!("Could not import extensions: {err}"),
                }
                self.broadcast();
            }
            UserEvent::OpenUrl(text) => {
                if text == "newtab" {
                    self.create_tab(None, true);
                } else if is_web_url(&text) || text.starts_with("file://") {
                    self.create_tab(Some(text), true);
                }
            }
            UserEvent::EngineLoaded { url, result } => {
                if let Some(eng) = self.engine.as_mut() {
                    if eng.url == url {
                        match result {
                            Ok(html) => eng.set_html(&html, &url),
                            Err(err) => eng.set_html(&engine::error_html(&err), &url),
                        }
                        eng.window.request_redraw();
                    }
                }
            }
        }
    }

    fn open_engine(&mut self, event_loop: &EventLoopWindowTarget<UserEvent>, url: Option<String>) {
        match self.engine.as_mut() {
            Some(eng) => eng.load(url, &self.proxy),
            None => self.engine = EngineWindow::new(event_loop, &self.proxy, url),
        }
    }

    fn save_session(&self) {
        let urls: Vec<&str> = self
            .tabs
            .iter()
            .map(|tab| tab.url.as_str())
            .filter(|url| is_web_url(url))
            .collect();
        let dir = data_dir();
        let _ = fs::create_dir_all(&dir);
        let _ = fs::write(dir.join("session.json"), serde_json::json!({ "urls": urls }).to_string());
    }
}

// Percent-encode a search query.
fn url_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Own engine preview window
// ---------------------------------------------------------------------------

struct EngineWindow {
    window: Window,
    url: String,
    base: String,
    html: String,
    layout: engine::Layout,
    painter: engine::Painter,
    scroll: f64,
    width_css: f64,
    height_css: f64,
    cursor: (f64, f64),
}

impl EngineWindow {
    fn new(
        event_loop: &EventLoopWindowTarget<UserEvent>,
        proxy: &EventLoopProxy<UserEvent>,
        url: Option<String>,
    ) -> Option<Self> {
        let window = WindowBuilder::new()
            .with_title("Swivly Engine")
            .with_window_icon(load_window_icon())
            .with_inner_size(LogicalSize::new(960.0, 720.0))
            .with_min_inner_size(LogicalSize::new(420.0, 300.0))
            .build(event_loop)
            .ok()?;
        let mut eng = EngineWindow {
            window,
            url: String::new(),
            base: String::new(),
            html: String::new(),
            layout: engine::Layout {
                cmds: Vec::new(),
                links: Vec::new(),
                height: 0.0,
                bg: 0xffffff,
                title: String::new(),
            },
            painter: engine::Painter::new(),
            scroll: 0.0,
            width_css: 800.0,
            height_css: 600.0,
            cursor: (0.0, 0.0),
        };
        eng.load(url, proxy);
        Some(eng)
    }

    fn load(&mut self, url: Option<String>, proxy: &EventLoopProxy<UserEvent>) {
        self.scroll = 0.0;
        match url {
            None => {
                self.url = String::new();
                self.base = String::new();
                self.relayout_with(engine::DEMO_HTML);
                self.window.set_title("Swivly Engine - demo");
            }
            Some(target) => {
                self.url = target.clone();
                self.base = target.clone();
                self.relayout_with(engine::LOADING_HTML);
                self.window.set_title(&format!("Swivly Engine - {target}"));
                let proxy = proxy.clone();
                let for_thread = target.clone();
                std::thread::spawn(move || {
                    let result = fetch_page(&for_thread);
                    let _ = proxy.send_event(UserEvent::EngineLoaded { url: for_thread, result });
                });
            }
        }
        self.window.request_redraw();
    }

    fn set_html(&mut self, html: &str, base: &str) {
        self.base = base.to_string();
        self.scroll = 0.0;
        self.relayout_with(html);
        let name = if self.layout.title.is_empty() { self.url.clone() } else { self.layout.title.clone() };
        self.window.set_title(&format!("Swivly Engine - {name}"));
    }

    fn relayout_with(&mut self, html: &str) {
        self.html = html.to_string();
        #[cfg(windows)]
        {
            let hwnd = self.window.hwnd() as HWND;
            let hdc = unsafe { GetDC(hwnd) };
            self.layout = engine::layout_document(
                html,
                self.width_css,
                &self.base,
                &mut self.painter,
                hdc,
                self.window.scale_factor(),
            );
            unsafe { ReleaseDC(hwnd, hdc) };
        }
        #[cfg(not(windows))]
        {
            self.layout = engine::layout_document(
                html,
                self.width_css,
                &self.base,
                &mut self.painter,
                0,
                self.window.scale_factor(),
            );
        }
        let max_scroll = (self.layout.height - self.height_css).max(0.0);
        self.scroll = self.scroll.clamp(0.0, max_scroll);
    }

    fn relayout(&mut self) {
        let scale = self.window.scale_factor();
        let size = self.window.inner_size();
        self.width_css = (size.width as f64 / scale).max(1.0);
        self.height_css = (size.height as f64 / scale).max(1.0);
        let source = self.html.clone();
        self.relayout_with(&source);
    }

    fn paint(&mut self) {
        #[cfg(windows)]
        {
            let scale = self.window.scale_factor();
            let size = self.window.inner_size();
            let hwnd = self.window.hwnd() as HWND;
            let hdc = unsafe { GetDC(hwnd) };
            self.painter.paint(hdc, &self.layout, self.scroll, scale, size.width as i32, size.height as i32);
            unsafe {
                ValidateRect(hwnd, std::ptr::null());
                ReleaseDC(hwnd, hdc);
            }
        }
    }

    fn scroll_by(&mut self, css_delta: f64) {
        let max_scroll = (self.layout.height - self.height_css).max(0.0);
        self.scroll = (self.scroll + css_delta).clamp(0.0, max_scroll);
        self.window.request_redraw();
    }

    fn click_at(&mut self, phys_x: f64, phys_y: f64, proxy: &EventLoopProxy<UserEvent>) {
        let scale = self.window.scale_factor();
        let x = phys_x / scale;
        let y = phys_y / scale + self.scroll;
        let hit = self
            .layout
            .links
            .iter()
            .find(|l| x >= l.x && x <= l.x + l.w && y >= l.y && y <= l.y + l.h)
            .map(|l| l.href.clone());
        if let Some(href) = hit {
            self.load(Some(href), proxy);
        }
    }
}

fn fetch_page(url: &str) -> Result<String, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent("Mozilla/5.0 SwivlyEngine/0.1")
        .redirects(5)
        .build();
    match agent.get(url).call() {
        Ok(resp) => resp.into_string().map_err(|e| format!("{e}")),
        Err(err) => Err(format!("{err}")),
    }
}

// ---------------------------------------------------------------------------
// Start
// ---------------------------------------------------------------------------

// URLs and local .html files from the command line. Windows passes a link
// like this when Swivly is the default browser.
fn collect_open_urls(args: &[String]) -> Vec<String> {
    let mut urls = Vec::new();
    let mut skip_next = false;
    for arg in args {
        if skip_next {
            skip_next = false;
            continue;
        }
        if arg == "--engine" {
            skip_next = true;
            continue;
        }
        if is_web_url(arg) || arg.starts_with("file://") {
            urls.push(arg.clone());
            continue;
        }
        if !arg.starts_with('-') {
            let path = PathBuf::from(arg);
            let is_page = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| matches!(e.to_ascii_lowercase().as_str(), "html" | "htm" | "pdf"))
                .unwrap_or(false);
            if is_page && path.is_file() {
                let text = arg.replace('\\', "/").replace(' ', "%20");
                urls.push(format!("file:///{}", text.trim_start_matches('/')));
            }
        }
    }
    urls
}

// Hand links to the Swivly window that is already open. Returns true when
// another Swivly got the message.
fn send_to_running(urls: &[String]) -> bool {
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", INSTANCE_PORT)) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(600)));
    if urls.is_empty() {
        let _ = writeln!(stream, "newtab");
    } else {
        for url in urls {
            let _ = writeln!(stream, "{url}");
        }
    }
    let _ = stream.flush();
    true
}

fn main() -> wry::Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    let startup_urls = collect_open_urls(&args);
    // If Swivly is already open, hand the link to that window and stop.
    if send_to_running(&startup_urls) {
        return Ok(());
    }
    let listener = TcpListener::bind(("127.0.0.1", INSTANCE_PORT)).ok();

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window = WindowBuilder::new()
        .with_title(APP_NAME)
        .with_decorations(false)
        .with_window_icon(load_window_icon())
        .with_inner_size(LogicalSize::new(1280.0, 840.0))
        .with_min_inner_size(LogicalSize::new(680.0, 460.0))
        .build(&event_loop)
        .expect("could not create the window");

    let scale = window.scale_factor();
    let size = window.inner_size();
    let ui_width = size.width as f64 / scale;
    let ui_height = size.height as f64 / scale;

    let ui_proxy = proxy.clone();
    let _ = fs::create_dir_all(webview_data_dir());
    migrate_legacy_chrome_extensions();
    let mut ui_context = WebContext::new(Some(webview_data_dir()));
    let ui_builder = WebViewBuilder::new_with_web_context(&mut ui_context);
    #[cfg(windows)]
    let ui_builder = ui_builder.with_browser_extensions_enabled(true);
    let ui = ui_builder
        .with_html(UI_HTML)
        .with_bounds(Rect {
            position: LogicalPosition::new(0.0, 0.0).into(),
            size: LogicalSize::new(ui_width, ui_height).into(),
        })
        .with_ipc_handler(move |request| {
            if let Ok(command) = serde_json::from_str::<Command>(request.body()) {
                let _ = ui_proxy.send_event(UserEvent::Command(command));
            }
        })
        .build_as_child(&window)?;

    let settings = load_settings();
    let restore = if settings.restore_session { load_session() } else { Vec::new() };

    let mut app = App {
        window,
        ui,
        tabs: Vec::new(),
        next_id: 1,
        active: None,
        settings_open: false,
        settings,
        bookmarks: load_bookmarks(),
        extensions: scan_extensions(),
        extension_sources: load_extension_sources(),
        catalog: Vec::new(),
        extension_message: String::new(),
        account: load_account(),
        account_message: String::new(),
        password_message: String::new(),
        command_open: false,
        engine: None,
        history: load_history(),
        history_open: false,
        downloads: load_downloads(),
        downloads_open: false,
        find_open: false,
        menu_open: false,
        closed_tabs: Vec::new(),
        zoom: load_zoom(),
        proxy,
        quit: false,
        last_maximized: false,
    };

    if restore.is_empty() {
        app.create_tab(None, true);
    } else {
        for url in restore {
            app.create_tab(Some(url), false);
        }
        if let Some(last) = app.tabs.last().map(|tab| tab.id) {
            app.select_tab(last);
        }
    }
    for url in startup_urls {
        app.create_tab(Some(url), true);
    }

    app.refresh_catalog();
    app.apply_native_extensions();

    // Links from other apps come in on localhost and open in a new tab.
    if let Some(listener) = listener {
        let link_proxy = app.proxy.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let reader = BufReader::new(stream);
                for line in reader.lines().map_while(Result::ok) {
                    let text = line.trim().to_string();
                    if !text.is_empty() {
                        let _ = link_proxy.send_event(UserEvent::OpenUrl(text));
                    }
                }
            }
        });
    }

    // "swivly --engine" opens the own-engine window at start. An optional
    // http or https URL after it loads that page instead of the demo.
    if let Some(pos) = args.iter().position(|a| a == "--engine") {
        let url = args.get(pos + 1).cloned().filter(|u| is_web_url(u));
        app.open_engine(&event_loop, url);
    }

    event_loop.run(move |event, event_loop, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(UserEvent::OpenEngine { url }) => {
                app.open_engine(&event_loop, url);
            }
            Event::RedrawRequested(window_id) => {
                if let Some(eng) = app.engine.as_mut() {
                    if eng.window.id() == window_id {
                        eng.paint();
                    }
                }
            }
            Event::WindowEvent { window_id, event, .. } => {
                let is_engine = app.engine.as_ref().map(|e| e.window.id() == window_id).unwrap_or(false);
                if is_engine {
                    match event {
                        WindowEvent::CloseRequested => app.engine = None,
                        WindowEvent::Resized(_) => {
                            if let Some(eng) = app.engine.as_mut() {
                                eng.relayout();
                                eng.window.request_redraw();
                            }
                        }
                        WindowEvent::MouseWheel { delta, .. } => {
                            let dy = match delta {
                                tao::event::MouseScrollDelta::LineDelta(_, y) => -(y as f64) * 60.0,
                                tao::event::MouseScrollDelta::PixelDelta(p) => -p.y,
                                _ => 0.0,
                            };
                            if let Some(eng) = app.engine.as_mut() {
                                eng.scroll_by(dy);
                            }
                        }
                        WindowEvent::CursorMoved { position, .. } => {
                            if let Some(eng) = app.engine.as_mut() {
                                eng.cursor = (position.x, position.y);
                            }
                        }
                        WindowEvent::MouseInput { state: tao::event::ElementState::Pressed, button: tao::event::MouseButton::Left, .. } => {
                            if let Some(eng) = app.engine.as_mut() {
                                let (cx, cy) = eng.cursor;
                                eng.click_at(cx, cy, &app.proxy);
                            }
                        }
                        _ => {}
                    }
                } else {
                    match event {
                        WindowEvent::CloseRequested => {
                            app.save_session();
                            *control_flow = ControlFlow::Exit;
                        }
                        WindowEvent::Resized(_) => {
                            app.layout();
                            let maximized = app.window.is_maximized();
                            if maximized != app.last_maximized {
                                app.last_maximized = maximized;
                                app.broadcast();
                            }
                        }
                        WindowEvent::ScaleFactorChanged { .. } => {
                            app.layout();
                        }
                        _ => {}
                    }
                }
            }
            Event::UserEvent(event) => {
                app.handle_user_event(event);
                if app.quit {
                    app.save_session();
                    *control_flow = ControlFlow::Exit;
                }
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_is_stable_and_changes_with_the_text() {
        assert_eq!(hash_text("same"), hash_text("same"));
        assert_ne!(hash_text("one"), hash_text("two"));
        assert_eq!(hash_text("test").len(), 16);
    }

    #[test]
    fn first_sync_pulls_when_the_account_has_data() {
        assert_eq!(sync_decision("", "abc", true, 10, 0), SyncDecision::Pull);
        assert_eq!(sync_decision("", "abc", false, 0, 0), SyncDecision::Push);
    }

    #[test]
    fn sync_pushes_local_changes_and_pulls_newer_account_data() {
        assert_eq!(sync_decision("abc", "def", true, 10, 10), SyncDecision::Push);
        assert_eq!(sync_decision("abc", "abc", true, 20, 10), SyncDecision::Pull);
        assert_eq!(sync_decision("abc", "abc", true, 10, 10), SyncDecision::UpToDate);
        assert_eq!(sync_decision("abc", "abc", false, 0, 10), SyncDecision::Push);
    }

    // Starts the real account API handlers on a local port with a fake Redis,
    // then signs up and syncs two computers through it.
    #[test]
    fn account_api_round_trip() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};

        let mut child = match Command::new("node")
            .arg("websites/swivly-site/scripts/serve-mock.mjs")
            .stdout(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(err) => {
                eprintln!("skipping account API test: could not start node: {err}");
                return;
            }
        };
        let stdout = child.stdout.take().expect("child stdout");
        let mut reader = BufReader::new(stdout);
        let mut port = String::new();
        let mut line = String::new();
        for _ in 0..20 {
            line.clear();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            if let Some(value) = line.trim().strip_prefix("PORT=") {
                port = value.to_string();
                break;
            }
        }
        assert!(!port.is_empty(), "mock account server did not report a port");

        let server = format!("http://127.0.0.1:{port}");
        let signed_up = api_request(
            "POST",
            &api_url(&server, "api/signup"),
            None,
            Some(serde_json::json!({ "email": "rust@example.com", "password": "password123" })),
        )
        .expect("signup");
        let token = signed_up["token"].as_str().unwrap_or("").to_string();
        assert!(token.len() >= 40, "signup should return a token");

        let snap_a = serde_json::json!({
            "settings": { "theme": "forest" },
            "bookmarks": [{ "title": "Example", "url": "https://example.com" }],
            "extensionSources": [],
            "zoom": {},
        });
        let hash_a = hash_text(&snap_a.to_string());
        let mut device1 = Account {
            server: server.clone(),
            email: "rust@example.com".into(),
            token: token.clone(),
            last_sync: 0,
            last_hash: String::new(),
        };
        match sync_now(&device1, &snap_a, &hash_a).expect("first sync") {
            SyncOutcome::Pushed(updated) => {
                assert!(updated > 0);
                device1.last_sync = updated;
                device1.last_hash = hash_a.clone();
            }
            _ => panic!("first sync should push"),
        }

        // A second computer logs in and pulls the saved data.
        let device2 = Account {
            server: server.clone(),
            email: "rust@example.com".into(),
            token: token.clone(),
            last_sync: 0,
            last_hash: String::new(),
        };
        let snap_b = serde_json::json!({ "settings": { "theme": "paper" }, "bookmarks": [] });
        let hash_b = hash_text(&snap_b.to_string());
        match sync_now(&device2, &snap_b, &hash_b).expect("second computer sync") {
            SyncOutcome::Pulled(data, updated) => {
                assert_eq!(data, snap_a);
                assert!(updated > 0);
            }
            _ => panic!("a fresh computer should pull saved data"),
        }

        // The first computer changes a setting and pushes it. A third computer
        // that already synced sees the new data.
        let snap_c = serde_json::json!({
            "settings": { "theme": "graphite" },
            "bookmarks": [{ "title": "Example", "url": "https://example.com" }],
            "extensionSources": [],
            "zoom": {},
        });
        let hash_c = hash_text(&snap_c.to_string());
        let synced_at = match sync_now(&device1, &snap_c, &hash_c).expect("push change") {
            SyncOutcome::Pushed(updated) => updated,
            _ => panic!("a local change should push"),
        };
        let device3 = Account {
            server: server.clone(),
            email: "rust@example.com".into(),
            token: token.clone(),
            last_sync: device1.last_sync,
            last_hash: hash_a.clone(),
        };
        match sync_now(&device3, &snap_a, &hash_a).expect("pull change") {
            SyncOutcome::Pulled(data, _) => assert_eq!(data, snap_c),
            _ => panic!("a synced computer should pull newer account data"),
        }
        device1.last_sync = synced_at;
        device1.last_hash = hash_c.clone();
        assert!(matches!(
            sync_now(&device1, &snap_c, &hash_c).expect("no change"),
            SyncOutcome::UpToDate
        ));

        let bad = Account { token: "wrong".into(), ..device1 };
        let err = sync_now(&bad, &snap_c, &hash_c).expect_err("bad token should fail");
        assert!(err.to_lowercase().contains("log in"), "unexpected error: {err}");

        let _ = child.kill();
    }

    #[test]
    fn extension_manager_url_matches_only_extensions_hosts() {
        assert!(is_extension_manager_url("https://extensions.swivly.cyou/"));
        assert!(is_extension_manager_url("https://extensions.swivly.bond/manage"));
        assert!(is_extension_manager_url("https://extensions.example.com/"));
        assert!(is_extension_manager_url("https://swivly-extensions.pages.dev/"));
        assert!(!is_extension_manager_url("https://swivly.cyou/"));
        assert!(!is_extension_manager_url("https://evil.com/extensions.swivly.cyou"));
        assert!(!is_extension_manager_url("https://not-extensions.swivly.cyou/"));
        assert!(!is_extension_manager_url(""));
    }

    #[test]
    fn password_csv_imports_chrome_edge_and_firefox_exports() {
        let chrome = "name,url,username,password\nExample,https://example.com/login,me@example.com,\"pa,ss\"\n";
        let list = parse_password_csv(chrome);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].host, "example.com");
        assert_eq!(list[0].name, "Example");
        assert_eq!(list[0].username, "me@example.com");
        assert_eq!(list[0].secret, "pa,ss");

        let firefox = "\"url\",\"username\",\"password\",\"httpRealm\"\n\"https://www.example.org/\",\"bob\",\"s3cret\",\"\"\n\"android://abc@com.app/\",\"x\",\"y\",\"\"\n";
        let list = parse_password_csv(firefox);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].host, "example.org");
        assert_eq!(list[0].name, "example.org");
        assert_eq!(list[0].username, "bob");
        assert_eq!(list[0].secret, "s3cret");

        let no_header = "My site,https://plain.test/,joe,pass2\n";
        let list = parse_password_csv(no_header);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "My site");
        assert_eq!(list[0].host, "plain.test");
        assert_eq!(list[0].username, "joe");
        assert_eq!(list[0].secret, "pass2");

        assert!(parse_password_csv("name,url,username,password\n").is_empty());
    }

    #[test]
    fn base64_and_password_lock_round_trip() {
        let data = b"hello \x00\xff world";
        let text = b64_encode(data);
        assert_eq!(b64_decode(&text).expect("decode"), data);
        let locked = protect_secret("correct horse");
        assert!(locked.starts_with("dpapi:") || locked.starts_with("plain:"));
        assert_eq!(unprotect_secret(&locked), "correct horse");
        assert_eq!(unprotect_secret("dpapi:not-base64!"), "");
    }

    fn run_password_script(protocol: &str, hostname: &str) -> (String, String) {
        let mut map: HashMap<String, Vec<(String, String)>> = HashMap::new();
        map.insert(
            "example.com".to_string(),
            vec![("me@example.com".to_string(), "secret123".to_string())],
        );
        map.insert(
            "localhost".to_string(),
            vec![("localuser".to_string(), "localpass".to_string())],
        );
        map.insert(
            "127.0.0.1".to_string(),
            vec![("ipuser".to_string(), "ippass".to_string())],
        );
        map.insert(
            "::1".to_string(),
            vec![("v6user".to_string(), "v6pass".to_string())],
        );
        let script = password_script_for(&map);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let file = std::env::temp_dir().join(format!("swivly-pw-test-{stamp}.js"));
        std::fs::write(&file, script).expect("write test script");
        let out = std::process::Command::new("node")
            .arg("scripts/password-autofill-harness.mjs")
            .arg(&file)
            .arg(protocol)
            .arg(hostname)
            .output()
            .expect("run node");
        let _ = std::fs::remove_file(&file);
        assert!(
            out.status.success(),
            "node failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let value: Value = serde_json::from_slice(&out.stdout).expect("harness JSON");
        (
            value["username"].as_str().unwrap_or("").to_string(),
            value["password"].as_str().unwrap_or("").to_string(),
        )
    }

    #[test]
    fn password_autofill_only_runs_on_https_or_localhost() {
        let (user, pass) = run_password_script("https:", "example.com");
        assert_eq!(user, "me@example.com");
        assert_eq!(pass, "secret123");
        let (user, pass) = run_password_script("https:", "www.example.com");
        assert_eq!(user, "me@example.com");
        assert_eq!(pass, "secret123");

        // Plain HTTP on the network never gets a saved password.
        let (user, pass) = run_password_script("http:", "example.com");
        assert_eq!(user, "");
        assert_eq!(pass, "");

        // Plain HTTP on this computer still works.
        let (user, pass) = run_password_script("http:", "localhost");
        assert_eq!(user, "localuser");
        assert_eq!(pass, "localpass");
        let (user, pass) = run_password_script("http:", "127.0.0.1");
        assert_eq!(user, "ipuser");
        assert_eq!(pass, "ippass");
        let (user, pass) = run_password_script("http:", "[::1]");
        assert_eq!(user, "v6user");
        assert_eq!(pass, "v6pass");

        // HTTPS on a site with no saved login fills nothing.
        let (user, pass) = run_password_script("https:", "other.com");
        assert_eq!(user, "");
        assert_eq!(pass, "");
    }

    #[test]
    fn open_urls_come_from_the_command_line() {
        let args = vec!["--engine".to_string(), "https://example.com/".to_string()];
        assert!(collect_open_urls(&args).is_empty());
        let args = vec![
            "https://example.com/a".to_string(),
            "http://test.org/".to_string(),
        ];
        assert_eq!(
            collect_open_urls(&args),
            vec!["https://example.com/a", "http://test.org/"]
        );
        assert!(collect_open_urls(&["notathing".to_string()]).is_empty());
    }
}
