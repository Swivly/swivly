// Swivly: a small browser built on the system webview (WebView2, WKWebView, WebKitGTK).
// The UI is one webview that fills the window. Each tab is a child webview
// placed below the browser chrome (tab strip, toolbar, favorites bar).
// Swivly also has its own small page engine (see engine.rs). It is a preview
// and opens in its own window.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod engine;

use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{Cursor, Read};
use std::path::PathBuf;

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
use wry::{NewWindowResponse, PageLoadEvent, Rect, WebView, WebViewBuilder};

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
    let Ok(entries) = fs::read_dir(extensions_dir()) else {
        return list;
    };
    for entry in entries.flatten() {
        if !entry.path().is_dir() {
            continue;
        }
        let Some(id) = entry.file_name().to_str().map(|s| s.to_string()) else {
            continue;
        };
        let Ok(text) = fs::read_to_string(entry.path().join("manifest.json")) else {
            continue;
        };
        let Ok(manifest) = serde_json::from_str::<ExtensionManifest>(&text) else {
            continue;
        };
        let mut matches: Vec<String> = Vec::new();
        for cs in &manifest.content_scripts {
            matches.extend(cs.matches.iter().cloned());
        }
        list.push(ExtensionInfo {
            enabled: !disabled.contains(&id),
            name: if manifest.name.is_empty() { id.clone() } else { manifest.name },
            version: manifest.version,
            description: manifest.description,
            matches,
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
    let Ok(entries) = fs::read_dir(extensions_dir()) else {
        return script;
    };
    for entry in entries.flatten() {
        let Some(id) = entry.file_name().to_str().map(|s| s.to_string()) else {
            continue;
        };
        if disabled.contains(&id) {
            continue;
        }
        let folder = entry.path();
        let Ok(text) = fs::read_to_string(folder.join("manifest.json")) else {
            continue;
        };
        let Ok(manifest) = serde_json::from_str::<ExtensionManifest>(&text) else {
            continue;
        };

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

        let builder = WebViewBuilder::new()
            .with_bounds(self.page_bounds())
            .with_visible(false)
            .with_devtools(cfg!(debug_assertions))
            .with_initialization_script(format!("{SHORTCUT_SCRIPT}\n{}", extensions_script()))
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
                self.broadcast();
            }
            Command::ReloadExtensions => {
                self.extensions = scan_extensions();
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

fn main() -> wry::Result<()> {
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
    let ui = WebViewBuilder::new()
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

    app.refresh_catalog();

    // "swivly --engine" opens the own-engine window at start. An optional
    // http or https URL after it loads that page instead of the demo.
    let args: Vec<String> = env::args().skip(1).collect();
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
}
