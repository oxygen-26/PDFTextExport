//! OTA update: checks GitHub Releases, downloads the new exe, verifies its SHA-256 and
//! swaps it in place. Uses WinRT HttpClient (system proxy, no extra TLS stack).
//!
//! A running exe can't be overwritten on Windows but it can be renamed: the current exe
//! becomes `<name>.<pid>.old`, the download takes its place, and the next start deletes
//! the leftovers.
use crate::i18n::{tr, trf};
use eframe::egui;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use windows::{
    Foundation::Uri,
    Security::Cryptography::{Core::HashAlgorithmProvider, CryptographicBuffer},
    Storage::Streams::IBuffer,
    Web::Http::{
        Filters::{HttpBaseProtocolFilter, HttpCacheReadBehavior, HttpCacheWriteBehavior},
        HttpClient, HttpStatusCode,
    },
    core::HSTRING,
};

pub const REPO: &str = "oxygen-26/PDFTextExport";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// Release asset the updater downloads (published by .github/workflows/release.yml)
const ASSET: &str = "PDFTextExport.exe";

#[derive(Clone)]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub page: String,
    url: String,
    sha256: String,
}

pub enum State {
    Idle,
    Checking,
    Available(Release),
    Downloading(Release),
    /// New exe is in place; takes effect on restart
    Ready { version: String, exe: PathBuf },
}

enum Msg {
    Checked(Result<Option<Release>, String>),
    Installed(Result<PathBuf, String>),
}

pub struct Updater {
    pub state: State,
    /// Update dialog visible
    pub dialog: bool,
    /// The running check was started by the user (report "up to date" / errors)
    manual: bool,
    rx: Option<Receiver<Msg>>,
}

impl Updater {
    pub fn new() -> Self {
        Self { state: State::Idle, dialog: false, manual: false, rx: None }
    }

    pub fn busy(&self) -> bool {
        matches!(self.state, State::Checking | State::Downloading(_))
    }

    pub fn check(&mut self, ctx: &egui::Context, manual: bool) {
        if self.busy() || matches!(self.state, State::Ready { .. }) {
            if manual {
                self.dialog = !matches!(self.state, State::Checking);
            }
            return;
        }
        self.manual = manual;
        self.state = State::Checking;
        self.rx = Some(spawn(ctx, || Msg::Checked(fetch_latest())));
    }

    pub fn install(&mut self, ctx: &egui::Context) {
        let State::Available(r) = &self.state else { return };
        let r = r.clone();
        self.state = State::Downloading(r.clone());
        self.rx = Some(spawn(ctx, move || Msg::Installed(install(&r))));
    }

    /// Drain results; returns a toast (text, is_error) when the user should hear about it
    pub fn poll(&mut self) -> Option<(String, bool)> {
        let msg = self.rx.as_ref()?.try_recv().ok()?;
        self.rx = None;
        match msg {
            Msg::Checked(Ok(Some(r))) => {
                // Manual check opens the dialog; an automatic one only shows the top bar pill
                self.dialog = self.manual;
                self.state = State::Available(r);
                None
            }
            Msg::Checked(Ok(None)) => {
                self.state = State::Idle;
                self.manual.then(|| (trf("已是最新版本（v{}）", &[&CURRENT]), false))
            }
            Msg::Checked(Err(e)) => {
                self.state = State::Idle;
                self.manual.then(|| (trf("检查更新失败：{}", &[&e]), true))
            }
            Msg::Installed(Ok(exe)) => {
                let version = match &self.state {
                    State::Downloading(r) => r.version.clone(),
                    _ => String::new(),
                };
                self.state = State::Ready { version, exe };
                self.dialog = true;
                None
            }
            Msg::Installed(Err(e)) => {
                if let State::Downloading(r) = &self.state {
                    self.state = State::Available(r.clone());
                }
                Some((trf("更新失败：{}", &[&e]), true))
            }
        }
    }
}

fn spawn(ctx: &egui::Context, job: impl FnOnce() -> Msg + Send + 'static) -> Receiver<Msg> {
    let (tx, rx) = channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        crate::ocr::init_thread();
        let _ = tx.send(job());
        ctx.request_repaint();
    });
    rx
}

/// Start the (already swapped-in) new exe and close this window
pub fn restart(ctx: &egui::Context, exe: &Path) {
    match std::process::Command::new(exe).spawn() {
        Ok(_) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        Err(_) => open_page(&format!("https://github.com/{REPO}/releases/latest")),
    }
}

pub fn open_page(url: &str) {
    let _ = std::process::Command::new("explorer.exe").arg(url).spawn();
}

/// Delete exes left behind by previous updates (best effort; one may still be exiting)
pub fn cleanup() {
    let Ok(exe) = std::env::current_exe() else { return };
    let (Some(dir), Some(name)) = (exe.parent(), exe.file_name().and_then(|n| n.to_str())) else { return };
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let n = e.file_name();
        let n = n.to_string_lossy();
        if n.starts_with(name) && (n.ends_with(".old") || n.ends_with(".new")) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

// ---------------------------------------------------------------- GitHub

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    html_url: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    /// "sha256:<hex>", filled in by GitHub for newer uploads
    #[serde(default)]
    digest: Option<String>,
}

/// "v1.2.3" / "1.2.3-beta" -> [1, 2, 3]
fn parse_version(s: &str) -> [u64; 3] {
    let core = s.trim().trim_start_matches(['v', 'V']).split(['-', '+']).next().unwrap_or("");
    let mut out = [0; 3];
    for (slot, part) in out.iter_mut().zip(core.split('.')) {
        *slot = part.parse().unwrap_or(0);
    }
    out
}

fn fetch_latest() -> Result<Option<Release>, String> {
    let c = client().map_err(err)?;
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let resp = c.GetAsync(&uri(&url)?).and_then(|op| op.join()).map_err(err)?;
    // No release published yet
    if resp.StatusCode().map_err(err)? == HttpStatusCode::NotFound {
        return Ok(None);
    }
    resp.EnsureSuccessStatusCode().map_err(err)?;
    let body = resp.Content().and_then(|c| c.ReadAsStringAsync()).and_then(|op| op.join()).map_err(err)?;
    let rel: GhRelease = serde_json::from_str(&body.to_string()).map_err(|e| e.to_string())?;
    if parse_version(&rel.tag_name) <= parse_version(CURRENT) {
        return Ok(None);
    }
    // Assets not uploaded yet (release being published right now): try again later
    let Some(exe) = rel.assets.iter().find(|a| a.name == ASSET) else { return Ok(None) };
    let sha256 = match exe.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")) {
        Some(h) => h.to_string(),
        None => {
            let side = format!("{ASSET}.sha256");
            let a = rel.assets.iter().find(|a| a.name == side).ok_or_else(|| tr("发布缺少校验文件").to_string())?;
            let text = c.GetStringAsync(&uri(&a.browser_download_url)?).and_then(|op| op.join()).map_err(err)?;
            text.to_string().split_whitespace().next().unwrap_or("").to_string()
        }
    };
    if sha256.len() != 64 {
        return Err(tr("发布缺少校验文件").into());
    }
    Ok(Some(Release {
        version: rel.tag_name.trim_start_matches(['v', 'V']).to_string(),
        notes: rel.body.unwrap_or_default().trim().to_string(),
        page: rel.html_url,
        url: exe.browser_download_url.clone(),
        sha256,
    }))
}

fn install(r: &Release) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let c = client().map_err(err)?;
    let buf = c.GetBufferAsync(&uri(&r.url)?).and_then(|op| op.join()).map_err(err)?;
    if !sha256_hex(&buf).map_err(err)?.eq_ignore_ascii_case(&r.sha256) {
        return Err(tr("下载的文件校验失败").into());
    }
    let mut bytes = windows::core::Array::<u8>::new();
    CryptographicBuffer::CopyToByteArray(&buf, &mut bytes).map_err(err)?;
    if bytes.len() < 2 || &bytes[..2] != b"MZ" {
        return Err(tr("下载的文件校验失败").into());
    }

    let name = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| ASSET.into());
    let dir = exe.parent().ok_or_else(|| tr("找不到程序所在目录").to_string())?;
    let new = dir.join(format!("{name}.new"));
    let old = dir.join(format!("{name}.{}.old", std::process::id()));
    std::fs::write(&new, &bytes[..]).map_err(|e| trf("无法写入程序目录（{}），请手动下载新版本", &[&e]))?;
    if let Err(e) = std::fs::rename(&exe, &old) {
        let _ = std::fs::remove_file(&new);
        return Err(trf("无法替换程序文件：{}", &[&e]));
    }
    if let Err(e) = std::fs::rename(&new, &exe) {
        let _ = std::fs::rename(&old, &exe);
        let _ = std::fs::remove_file(&new);
        return Err(trf("无法替换程序文件：{}", &[&e]));
    }
    Ok(exe)
}

// ---------------------------------------------------------------- WinRT helpers

fn err(e: windows::core::Error) -> String {
    let m = e.message();
    if m.is_empty() { format!("{e:?}") } else { m.trim().to_string() }
}

fn uri(s: &str) -> Result<Uri, String> {
    Uri::CreateUri(&HSTRING::from(s)).map_err(err)
}

fn client() -> windows::core::Result<HttpClient> {
    let filter = HttpBaseProtocolFilter::new()?;
    let cache = filter.CacheControl()?;
    // Always ask the server: a cached "latest release" would hide new versions
    cache.SetReadBehavior(HttpCacheReadBehavior::MostRecent)?;
    cache.SetWriteBehavior(HttpCacheWriteBehavior::NoCache)?;
    let c = HttpClient::Create(&filter)?;
    let headers = c.DefaultRequestHeaders()?;
    // GitHub's API rejects requests without a User-Agent
    headers.UserAgent()?.TryParseAdd(&HSTRING::from(format!("PDFTextExport/{CURRENT}")))?;
    Ok(c)
}

fn sha256_hex(buf: &IBuffer) -> windows::core::Result<String> {
    let hash = HashAlgorithmProvider::OpenAlgorithm(&HSTRING::from("SHA256"))?.HashData(buf)?;
    Ok(CryptographicBuffer::EncodeToHexString(&hash)?.to_string())
}

#[cfg(test)]
mod tests {
    use super::parse_version;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v1.2.3"), [1, 2, 3]);
        assert_eq!(parse_version("1.10"), [1, 10, 0]);
        assert_eq!(parse_version("v2.0.0-beta.1"), [2, 0, 0]);
        assert!(parse_version("v1.0.10") > parse_version("1.0.9"));
    }

    /// Hits the real GitHub API: `cargo test live_check -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_check() {
        crate::ocr::init_thread();
        match super::fetch_latest() {
            Ok(Some(r)) => println!("update available: v{} {} sha256={}", r.version, r.url, r.sha256),
            Ok(None) => println!("up to date (v{})", super::CURRENT),
            Err(e) => panic!("check failed: {e}"),
        }
    }
}
