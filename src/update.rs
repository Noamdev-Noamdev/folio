//! In-app updates via GitHub Releases.
//!
//! A release is a GitHub release with tag `vX.Y.Z` and a `Folio-X.Y.Z-windows.zip`
//! asset (made by `release.ps1`). Folio asks the GitHub API for the latest release,
//! and when it is newer than the running version it can download the zip and swap
//! the files next to `Folio.exe`.
//!
//! Windows doesn't let you overwrite a running exe or a loaded DLL, but it does let
//! you rename them. So every file that gets replaced is first renamed to
//! `<name>.folio-old`, then the new file is copied in. The old copies are removed the
//! next time Folio starts (see [`cleanup_old_files`]). If anything fails half-way,
//! the renames are undone.

use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

use serde::Deserialize;

/// GitHub repository that holds the releases, as "owner/name".
pub const REPO: &str = "Noamdev-Noamdev/folio";

/// The version of this build.
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

const OLD_SUFFIX: &str = ".folio-old";
const CLEANUP_LIST: &str = ".folio-update-cleanup.txt";

#[derive(Clone, Debug)]
pub struct Release {
    /// Version without the leading "v", e.g. "0.3.0".
    pub version: String,
    pub notes: String,
    pub url: String,
    pub size: u64,
    /// Expected SHA-256 (lowercase hex), when GitHub reports one.
    pub sha256: Option<String>,
    pub page: String,
}

#[derive(Debug)]
pub enum State {
    Idle,
    Checking,
    /// A newer release exists.
    Available(Release),
    Downloading { release: Release, done: u64, total: u64 },
    /// Files are swapped; a restart starts the new version.
    Installed(Release),
    Failed(String),
}

enum Msg {
    Checked(Result<Option<Release>, String>),
    Progress(u64, u64),
    Installed(Result<(), String>),
}

pub struct Updater {
    pub state: State,
    /// The last check was started by the user (so "you're up to date" is worth saying).
    pub manual: bool,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

/// What the app should tell the user after [`Updater::poll`].
pub enum Event {
    UpToDate,
    Available,
    Installed,
    Failed(String),
}

impl Updater {
    pub fn new() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        Self { state: State::Idle, manual: false, tx, rx }
    }

    pub fn busy(&self) -> bool {
        matches!(self.state, State::Checking | State::Downloading { .. })
    }

    pub fn check(&mut self, ctx: &egui::Context, manual: bool) {
        if self.busy() {
            return;
        }
        self.manual = manual;
        self.state = State::Checking;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let r = fetch_latest().map(|rel| rel.filter(|r| is_newer(&r.version, CURRENT)));
            let _ = tx.send(Msg::Checked(r));
            ctx.request_repaint();
        });
    }

    pub fn install(&mut self, ctx: &egui::Context) {
        let release = match &self.state {
            State::Available(r) => r.clone(),
            _ => return,
        };
        self.state = State::Downloading { release: release.clone(), done: 0, total: release.size };
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let r = (|| {
                let app_dir = std::env::current_exe()
                    .map_err(|e| e.to_string())?
                    .parent()
                    .ok_or("Map van Folio.exe niet gevonden")?
                    .to_path_buf();
                let work = std::env::temp_dir().join("folio-update");
                let _ = std::fs::remove_dir_all(&work);
                std::fs::create_dir_all(&work).map_err(|e| format!("Kan tijdelijke map niet maken: {e}"))?;
                let zip = work.join(format!("Folio-{}-windows.zip", release.version));
                let mut last = 0u64;
                download(&release, &zip, |done, total| {
                    // Don't flood the UI: report every 256 KiB.
                    if done - last >= 256 * 1024 || done == total {
                        last = done;
                        let _ = tx.send(Msg::Progress(done, total));
                        ctx.request_repaint();
                    }
                })?;
                let staging = work.join("files");
                extract_zip(&zip, &staging)?;
                install_files(&staging, &app_dir)?;
                let _ = std::fs::remove_dir_all(&work);
                Ok(())
            })();
            let _ = tx.send(Msg::Installed(r));
            ctx.request_repaint();
        });
    }

    pub fn poll(&mut self) -> Option<Event> {
        let mut event = None;
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Checked(Ok(Some(r))) => {
                    self.state = State::Available(r);
                    event = Some(Event::Available);
                }
                Msg::Checked(Ok(None)) => {
                    self.state = State::Idle;
                    event = Some(Event::UpToDate);
                }
                Msg::Checked(Err(e)) | Msg::Installed(Err(e)) => {
                    self.state = State::Failed(e.clone());
                    event = Some(Event::Failed(e));
                }
                Msg::Progress(d, t) => {
                    if let State::Downloading { done, total, .. } = &mut self.state {
                        *done = d;
                        *total = t;
                    }
                }
                Msg::Installed(Ok(())) => {
                    if let State::Downloading { release, .. } = &self.state {
                        self.state = State::Installed(release.clone());
                    }
                    event = Some(Event::Installed);
                }
            }
        }
        event
    }
}

/// Starts the (already installed) new Folio.exe; call while the old one exits.
pub fn spawn_new_instance() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).spawn();
    }
}

// ---------------------------------------------------------------- versions

/// "v0.10.2" → [0, 10, 2]. Anything after a '-' or '+' (pre-release) is ignored.
pub fn parse_version(s: &str) -> Vec<u64> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let core = s.split(['-', '+']).next().unwrap_or("");
    core.split('.').map(|p| p.trim().parse().unwrap_or(0)).collect()
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    let (mut a, mut b) = (parse_version(candidate), parse_version(current));
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    a > b
}

// ---------------------------------------------------------------- GitHub

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    /// "sha256:<hex>" (GitHub fills this in for uploaded assets).
    #[serde(default)]
    digest: Option<String>,
}

fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .user_agent(format!("Folio/{CURRENT}"))
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .build()
        .into()
}

pub fn repo_configured() -> bool {
    !REPO.starts_with("JOUW-")
}

/// The latest published release, or None if there is none (yet).
fn fetch_latest() -> Result<Option<Release>, String> {
    if !repo_configured() {
        return Err("De updatebron is nog niet ingesteld (REPO in src/update.rs).".into());
    }
    fetch_latest_from(REPO)
}

fn fetch_latest_from(repo: &str) -> Result<Option<Release>, String> {
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let resp = agent()
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .config()
        .http_status_as_error(false)
        .build()
        .call()
        .map_err(|e| format!("Geen verbinding met GitHub: {e}"))?;
    match resp.status().as_u16() {
        200 => {}
        404 => return Ok(None),
        403 | 429 => return Err("GitHub weigert tijdelijk (te veel verzoeken). Probeer het later opnieuw.".into()),
        s => return Err(format!("GitHub gaf foutcode {s}")),
    }
    let gh: GhRelease = resp.into_body().read_json().map_err(|e| format!("Onverwacht antwoord van GitHub: {e}"))?;
    Ok(release_from(gh))
}

fn release_from(gh: GhRelease) -> Option<Release> {
    if gh.draft || gh.prerelease {
        return None;
    }
    let asset = gh.assets.iter().find(|a| {
        let n = a.name.to_lowercase();
        n.ends_with(".zip") && n.contains("windows")
    })?;
    Some(Release {
        version: gh.tag_name.trim().trim_start_matches(['v', 'V']).to_string(),
        notes: gh.body.unwrap_or_default().replace("\r\n", "\n").trim().to_string(),
        url: asset.browser_download_url.clone(),
        size: asset.size,
        sha256: asset.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).map(|h| h.to_lowercase()),
        page: gh.html_url,
    })
}

fn download(rel: &Release, dest: &Path, mut progress: impl FnMut(u64, u64)) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    let resp = agent().get(&rel.url).call().map_err(|e| format!("Downloaden mislukt: {e}"))?;
    let total = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .unwrap_or(rel.size);
    let mut reader = resp.into_body().into_reader();
    let mut file = std::fs::File::create(dest).map_err(|e| format!("Kan {} niet schrijven: {e}", dest.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("Downloaden onderbroken: {e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| format!("Schrijven mislukt: {e}"))?;
        hasher.update(&buf[..n]);
        done += n as u64;
        progress(done, total.max(done));
    }
    file.flush().map_err(|e| e.to_string())?;
    if let Some(expected) = &rel.sha256 {
        let got: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if &got != expected {
            return Err("De download is beschadigd (controlegetal klopt niet). Probeer het opnieuw.".into());
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- installing

/// Turns a zip entry name into a safe relative path (no "..", no absolute paths).
/// Accepts both '/' and '\' as separators (PowerShell's Compress-Archive writes '\').
pub fn safe_relative(name: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in name.split(['/', '\\']) {
        match part {
            "" | "." => continue,
            ".." => return None,
            p if p.contains(':') => return None,
            p => out.push(p),
        }
    }
    match out.components().next() {
        Some(Component::Normal(_)) => Some(out),
        _ => None,
    }
}

/// Extracts `zip` into `dest` (emptied first). If everything sits in one top-level
/// folder, that folder's contents end up directly in `dest`.
pub fn extract_zip(zip: &Path, dest: &Path) -> Result<(), String> {
    let _ = std::fs::remove_dir_all(dest);
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let f = std::fs::File::open(zip).map_err(|e| e.to_string())?;
    let mut ar = zip::ZipArchive::new(f).map_err(|e| format!("Ongeldig zip-bestand: {e}"))?;
    let mut entries = Vec::new();
    for i in 0..ar.len() {
        let mut file = ar.by_index(i).map_err(|e| format!("Ongeldig zip-bestand: {e}"))?;
        let name = file.name().map_err(|e| e.to_string())?.to_string();
        let is_dir = file.is_dir() || name.ends_with('/') || name.ends_with('\\');
        let Some(rel) = safe_relative(&name) else { continue };
        let out = dest.join(&rel);
        if is_dir {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        let mut w = std::fs::File::create(&out).map_err(|e| e.to_string())?;
        std::io::copy(&mut file, &mut w).map_err(|e| format!("Uitpakken mislukt: {e}"))?;
        entries.push(rel);
    }
    // Single wrapping folder → flatten.
    let tops: std::collections::BTreeSet<_> = entries.iter().filter_map(|r| r.components().next()).map(|c| c.as_os_str().to_owned()).collect();
    if tops.len() == 1 && entries.iter().all(|r| r.components().count() > 1) {
        let top = dest.join(tops.into_iter().next().unwrap());
        let tmp = dest.with_extension("flatten");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::rename(&top, &tmp).map_err(|e| e.to_string())?;
        std::fs::remove_dir_all(dest).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, dest).map_err(|e| e.to_string())?;
    }
    if !dest.join("Folio.exe").is_file() {
        return Err("De update bevat geen Folio.exe.".into());
    }
    Ok(())
}

fn files_in(dir: &Path, base: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        if p.is_dir() {
            files_in(&p, base, out)?;
        } else if let Ok(rel) = p.strip_prefix(base) {
            out.push(rel.to_path_buf());
        }
    }
    Ok(())
}

fn with_suffix(p: &Path, suffix: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Copies every file from `staging` into `app_dir`, moving files that are replaced
/// (including the running exe) aside first. Rolls back on failure.
pub fn install_files(staging: &Path, app_dir: &Path) -> Result<(), String> {
    // Writable at all? (e.g. not when Folio lives in Program Files)
    let probe = app_dir.join(".folio-write-test");
    std::fs::write(&probe, b"x").map_err(|_| {
        format!("Folio kan niet schrijven in {}. Zet de Folio-map ergens waar je schrijfrechten hebt (bijv. Documenten) of update handmatig.", app_dir.display())
    })?;
    let _ = std::fs::remove_file(&probe);

    let mut files = Vec::new();
    files_in(staging, staging, &mut files).map_err(|e| e.to_string())?;

    // (target, moved-aside copy) for rollback; new targets that didn't exist before.
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut created: Vec<PathBuf> = Vec::new();
    let result = (|| -> Result<(), String> {
        for rel in &files {
            let src = staging.join(rel);
            let dst = app_dir.join(rel);
            if let Some(p) = dst.parent() {
                std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            if dst.exists() {
                // A leftover from an earlier update may still be there (or locked).
                let mut old = with_suffix(&dst, OLD_SUFFIX);
                let mut n = 1;
                while old.exists() && std::fs::remove_file(&old).is_err() {
                    old = with_suffix(&dst, &format!("{OLD_SUFFIX}{n}"));
                    n += 1;
                }
                std::fs::rename(&dst, &old).map_err(|e| format!("Kan {} niet vervangen: {e}", dst.display()))?;
                moved.push((dst.clone(), old));
            } else {
                created.push(dst.clone());
            }
            std::fs::copy(&src, &dst).map_err(|e| format!("Kan {} niet schrijven: {e}", dst.display()))?;
        }
        Ok(())
    })();

    if let Err(e) = result {
        for p in &created {
            let _ = std::fs::remove_file(p);
        }
        for (dst, old) in moved.iter().rev() {
            let _ = std::fs::remove_file(dst);
            let _ = std::fs::rename(old, dst);
        }
        return Err(e);
    }

    // Remember the moved-aside files so the next start can delete them.
    let list: String = moved.iter().map(|(_, old)| format!("{}\n", old.display())).collect();
    let _ = std::fs::write(app_dir.join(CLEANUP_LIST), list);
    // Try right away too: files that aren't in use (dictionaries, readme) go now.
    for (_, old) in &moved {
        let _ = std::fs::remove_file(old);
    }
    Ok(())
}

/// Deletes the files a previous update moved aside. Call at startup.
pub fn cleanup_old_files() {
    let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) else { return };
    cleanup_in(&dir);
}

pub fn cleanup_in(dir: &Path) {
    let list = dir.join(CLEANUP_LIST);
    let Ok(text) = std::fs::read_to_string(&list) else { return };
    let mut left = String::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let p = PathBuf::from(line.trim());
        // Only ever delete our own leftovers inside the Folio folder.
        let ours = p.starts_with(dir) && p.file_name().is_some_and(|n| n.to_string_lossy().contains(OLD_SUFFIX));
        if ours && p.exists() && std::fs::remove_file(&p).is_err() {
            left.push_str(line);
            left.push('\n');
        }
    }
    if left.is_empty() {
        let _ = std::fs::remove_file(&list);
    } else {
        let _ = std::fs::write(&list, left);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v0.10.2"), vec![0, 10, 2]);
        assert_eq!(parse_version("1.2.3-beta"), vec![1, 2, 3]);
        assert!(is_newer("0.3.0", "0.2.2"));
        assert!(is_newer("v0.2.10", "0.2.9"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("0.2.2", "0.2.2"));
        assert!(!is_newer("v0.2.2", "0.2.2.0"));
        assert!(!is_newer("0.2.1", "0.2.2"));
    }

    #[test]
    fn safe_paths() {
        assert_eq!(safe_relative("assets\\dict\\nl_NL.dic"), Some(PathBuf::from("assets").join("dict").join("nl_NL.dic")));
        assert_eq!(safe_relative("./Folio.exe"), Some(PathBuf::from("Folio.exe")));
        assert_eq!(safe_relative("../evil.exe"), None);
        assert_eq!(safe_relative("a/../../evil.exe"), None);
        assert_eq!(safe_relative("C:\\Windows\\evil.exe"), None);
        assert_eq!(safe_relative("/"), None);
    }

    #[test]
    fn github_json() {
        let json = r#"{"tag_name":"v0.3.0","body":"Nieuw:\r\n- updates","html_url":"https://x","draft":false,"prerelease":false,
            "assets":[{"name":"notes.txt","browser_download_url":"https://a","size":1},
                      {"name":"Folio-0.3.0-windows.zip","browser_download_url":"https://b","size":42,"digest":"sha256:ABCD"}]}"#;
        let r = release_from(serde_json::from_str(json).unwrap()).unwrap();
        assert_eq!(r.version, "0.3.0");
        assert_eq!(r.url, "https://b");
        assert_eq!(r.size, 42);
        assert_eq!(r.sha256.as_deref(), Some("abcd"));
        assert_eq!(r.notes, "Nieuw:\n- updates");
        let pre = r#"{"tag_name":"v0.4.0","prerelease":true,"assets":[{"name":"Folio-0.4.0-windows.zip","browser_download_url":"u"}]}"#;
        assert!(release_from(serde_json::from_str(pre).unwrap()).is_none());
    }

    /// Real request to GitHub (TLS, JSON, asset lookup). `cargo test -- --ignored`
    #[test]
    #[ignore]
    fn network_smoke() {
        // pdfium-binaries publishes a "...-win-x64.tgz" but no windows zip; we only
        // need the request itself to succeed.
        let r = fetch_latest_from("bblanchon/pdfium-binaries");
        assert!(r.is_ok(), "{r:?}");
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("folio-update-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn make_zip(path: &Path, entries: &[(&str, &str)]) {
        // Minimal "stored" zip writer, so the tests don't need zip's write feature.
        fn crc32(data: &[u8]) -> u32 {
            let mut crc = !0u32;
            for &b in data {
                crc ^= b as u32;
                for _ in 0..8 {
                    crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
                }
            }
            !crc
        }
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in entries {
            let (n, d) = (name.as_bytes(), data.as_bytes());
            let crc = crc32(d);
            let off = out.len() as u32;
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(d.len() as u32).to_le_bytes());
            out.extend_from_slice(&(d.len() as u32).to_le_bytes());
            out.extend_from_slice(&(n.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(n);
            out.extend_from_slice(d);
            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&(d.len() as u32).to_le_bytes());
            central.extend_from_slice(&(d.len() as u32).to_le_bytes());
            central.extend_from_slice(&(n.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0; 12]);
            central.extend_from_slice(&off.to_le_bytes());
            central.extend_from_slice(n);
        }
        let cd_off = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        std::fs::write(path, out).unwrap();
    }

    #[test]
    fn extract_and_install() {
        let root = tmp("install");
        let zip = root.join("u.zip");
        make_zip(&zip, &[("Folio.exe", "new exe"), ("assets\\dict\\nl_NL.dic", "new dict"), ("LEESMIJ.txt", "readme"), ("../evil.txt", "x")]);
        let staging = root.join("staging");
        extract_zip(&zip, &staging).unwrap();
        assert!(!root.join("evil.txt").exists());

        let app = root.join("app");
        std::fs::create_dir_all(app.join("assets/dict")).unwrap();
        std::fs::write(app.join("Folio.exe"), "old exe").unwrap();
        std::fs::write(app.join("assets/dict/nl_NL.dic"), "old dict").unwrap();
        std::fs::write(app.join("pdfium.dll"), "dll").unwrap();
        // Keep the old exe open, like the running process does.
        let held = std::fs::File::open(app.join("Folio.exe")).unwrap();
        install_files(&staging, &app).unwrap();
        assert_eq!(std::fs::read_to_string(app.join("Folio.exe")).unwrap(), "new exe");
        assert_eq!(std::fs::read_to_string(app.join("assets/dict/nl_NL.dic")).unwrap(), "new dict");
        assert_eq!(std::fs::read_to_string(app.join("LEESMIJ.txt")).unwrap(), "readme");
        assert_eq!(std::fs::read_to_string(app.join("pdfium.dll")).unwrap(), "dll");
        drop(held);
        cleanup_in(&app);
        assert!(!app.join(format!("Folio.exe{OLD_SUFFIX}")).exists());
        assert!(!app.join(CLEANUP_LIST).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn flattens_single_folder_and_requires_exe() {
        let root = tmp("flatten");
        let zip = root.join("u.zip");
        make_zip(&zip, &[("Folio-0.3.0/Folio.exe", "exe"), ("Folio-0.3.0/assets/a.txt", "a")]);
        let staging = root.join("s");
        extract_zip(&zip, &staging).unwrap();
        assert!(staging.join("Folio.exe").is_file());
        assert!(staging.join("assets/a.txt").is_file());

        make_zip(&zip, &[("readme.txt", "x")]);
        assert!(extract_zip(&zip, &staging).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
