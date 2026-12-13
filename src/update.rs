//! The app's own updates. An installed app (Linux: `~/.local/share/herdr-app`,
//! macOS: `Herdr.app`) checks `releases.herdr.dev/app/latest.json` a little
//! after it opens and every hour, downloads a newer build for this
//! machine, checks its sha256 and unpacks it next to itself (`<install>.new`).
//! The frame then shows "Restart"; the swap happens on restart or the next
//! quit, or before opening the next window after a crash. The first start
//! after a swap runs `hc update` for the core.
//!
//! A build from source never updates: only `scripts/package` (the release
//! builds) sets `HERDR_APP_RELEASE`. `scripts/install-macos` makes a
//! Herdr.app too, so the install's shape alone can't tell.
//!
//! The core is checked on the same clock (`core/latest.json`): a newer core
//! of the same generation is offered (also applied after an app update), unless
//! a package manager owns it. Within a generation a newer core only adds.
//!
//! FORK: the fork's Windows release builds read the fork's GitHub releases
//! instead (see `fork_feed`) and also install a newer core by themselves.
//! Once that Core is current, the fork also updates older connected fork Cores.

mod connected;

pub fn take_connected_core_notice() -> Option<(String, String)> {
    connected::take_notice()
}

#[cfg(windows)]
mod windows_relaunch;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

const EVERY: Duration = Duration::from_secs(60 * 60);
/// After a failed check or download (offline, a damaged file).
const RETRY: Duration = Duration::from_secs(30 * 60);

/// Where this app is installed: the folder (Linux) or bundle (macOS) an
/// update replaces. Read once: after a swap this process's own file is gone.
fn root() -> Option<PathBuf> {
    static ROOT: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    ROOT.get_or_init(find_root).clone()
}

fn find_root() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let dir = exe.parent()?;
    if cfg!(target_os = "macos") {
        // Herdr.app/Contents/MacOS/Herdr
        let bundle = dir.parent()?.parent()?;
        (bundle.extension()? == "app").then(|| bundle.to_path_buf())
    } else {
        // The release folder holds the binary and its icon; cargo's target/ doesn't.
        dir.join("herdr-app.svg").is_file().then(|| dir.to_path_buf())
    }
}

/// The folder or bundle name inside a release tarball.
const PACKED: &str = if cfg!(target_os = "macos") { "Herdr.app" } else { "herdr-app" };

fn beside(root: &Path, suffix: &str) -> PathBuf {
    let mut name = root.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    // macOS: Spotlight skips a folder ending in `.noindex`, so a staged
    // `Herdr.app.new` never shows up in search under that name.
    if cfg!(target_os = "macos") {
        name.push(".noindex");
    }
    root.with_file_name(name)
}

fn target() -> String {
    let os = if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(windows) {
        "windows"
    } else {
        "linux"
    };
    format!("{os}-{}", std::env::consts::ARCH)
}

fn releases() -> String {
    std::env::var("HERDR_RELEASES_URL").unwrap_or_else(|_| "https://releases.herdr.dev".into())
}

// FORK: the fork's Windows release builds (`scripts/fork-package`) set
// HERDR_FORK_RELEASE and HERDR_FORK_VERSION (`0.1.16-fork.67.1`). They update
// the app and the core from the fork's GitHub releases, never from
// releases.herdr.dev, which would replace the fork with the upstream app. They
// leave HERDR_APP_RELEASE unset, so telemetry and feedback stay off.
// HERDR_RELEASES_URL still selects a test server in upstream's layout.
const FORK_RELEASE: bool = option_env!("HERDR_FORK_RELEASE").is_some();
const FORK_APP_MANIFEST: &str = "https://github.com/alexshpunt/herdr-app/releases/latest/download/manifest.json";
const FORK_CORE_MANIFEST: &str = "https://github.com/alexshpunt/herdr-core/releases/latest/download/manifest.json";

/// This build's version: a fork release's build-numbered one, else the crate's.
pub const VERSION: &str = match option_env!("HERDR_FORK_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

/// FORK: release information comes from the fork's GitHub releases.
fn fork_feed() -> bool {
    FORK_RELEASE && std::env::var_os("HERDR_RELEASES_URL").is_none()
}

/// The version downloaded and waiting for a restart.
static READY: Mutex<Option<String>> = Mutex::new(None);

pub fn ready() -> Option<String> {
    READY.lock().unwrap().clone()
}

/// The core the app runs, from its `server.status`, and a newer release waiting.
#[derive(Clone, Default, serde::Serialize)]
pub struct CoreInfo {
    pub version: Option<String>,
    /// A package manager that owns it (homebrew, nix, mise): never updated by the app.
    pub managed: Option<String>,
    pub ready: Option<String>,
    pub updating: bool,
    pub error: Option<String>,
}

static CORE: Mutex<CoreInfo> = Mutex::new(CoreInfo { version: None, managed: None, ready: None, updating: false, error: None });
/// When the last check succeeded (unix seconds); a failed check clears it.
static CHECKED: Mutex<Option<u64>> = Mutex::new(None);
/// "Check now" wakes the checker early.
static WAKE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());
/// The checker runs (a release, or pointed at a test server), and is looking right now.
static RUNNING: AtomicBool = AtomicBool::new(false);
static CHECKING: AtomicBool = AtomicBool::new(false);
/// Serializes installations without holding the UI's status lock during I/O.
static CORE_INSTALL: Mutex<()> = Mutex::new(());

pub fn core() -> CoreInfo {
    CORE.lock().unwrap().clone()
}

/// What the connected core says about itself (on connect and every reconnect).
pub fn set_core(version: Option<String>, managed: Option<String>) {
    let mut c = CORE.lock().unwrap();
    if let (Some(have), Some(ready)) = (&version, &c.ready)
        && !newer(ready, have)
    {
        c.ready = None;
    }
    c.version = version;
    c.managed = managed;
    if c.managed.is_some() {
        c.error = None;
    }
}

pub fn set_connected_core(core: &std::sync::Arc<crate::hc::Core>, reconnected: bool) {
    if FORK_RELEASE {
        connected::set_active(core);
        if reconnected {
            check_now();
        }
    }
}

fn checks_app() -> Option<PathBuf> {
    root().filter(|_| checks_core())
}

/// A release build checks the core; a source build only when pointed at a test release server.
fn checks_core() -> bool {
    option_env!("HERDR_APP_RELEASE").is_some() || FORK_RELEASE || std::env::var_os("HERDR_RELEASES_URL").is_some()
}

/// For the settings screen: both programs, what's waiting, when we last looked.
pub fn status() -> serde_json::Value {
    serde_json::json!({
        "app": { "version": VERSION, "ready": ready(), "updates": checks_app().is_some() },
        "notes": crate::update_notes::notes(ready().as_deref()),
        "core": core(),
        "checked": *CHECKED.lock().unwrap(),
        "checks": RUNNING.load(Ordering::Relaxed),
        "checking": CHECKING.load(Ordering::Relaxed),
    })
}

pub fn check_now() {
    if RUNNING.load(Ordering::Relaxed) {
        CHECKING.store(true, Ordering::Relaxed);
    }
    *WAKE.0.lock().unwrap() = true;
    WAKE.1.notify_all();
}

fn sleep(d: Duration) {
    let woken = WAKE.0.lock().unwrap();
    let (mut woken, _) = WAKE.1.wait_timeout_while(woken, d, |w| !*w).unwrap();
    *woken = false;
}

/// Starts checking in the background: the app if it's an installed release, the core too.
pub fn start() {
    let app = checks_app();
    let core = checks_core();
    if app.is_none() && !core {
        tracing::info!("a build from source: no updates");
        return;
    }
    RUNNING.store(true, Ordering::Relaxed);
    CHECKING.store(true, Ordering::Relaxed);
    std::thread::spawn(move || {
        let mut connected = connected::Attempts::default();
        sleep(Duration::from_secs(10));
        loop {
            CHECKING.store(true, Ordering::Relaxed);
            let mut wait = EVERY;
            let mut succeeded = true;
            if let Some(root) = &app {
                match check(root) {
                    Ok(found) => *READY.lock().unwrap() = found,
                    Err(e) => {
                        tracing::warn!("update check: {e}");
                        crate::telemetry::count("app_update_failed");
                        wait = RETRY;
                        succeeded = false;
                    }
                }
            }
            if core {
                match check_core() {
                    Ok(latest) if FORK_RELEASE || dev_feed() => {
                        if auto_core_update(&self::core()) {
                            update_core();
                        } else if FORK_RELEASE && let Some(latest) = latest {
                            connected.check(&latest);
                        }
                    }
                    Ok(_) => (),
                    Err(e) => {
                        tracing::warn!("core update check: {e}");
                        wait = RETRY;
                        succeeded = false;
                    }
                }
            }
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            *CHECKED.lock().unwrap() = checked_at(succeeded, now);
            CHECKING.store(false, Ordering::Relaxed);
            sleep(wait);
        }
    });
}

fn checked_at(succeeded: bool, now: u64) -> Option<u64> {
    succeeded.then_some(now)
}

/// Looks for a newer core of this app's generation.
fn check_core() -> Result<Option<CoreRelease>, String> {
    if CORE.lock().unwrap().version.is_none() {
        return Ok(None);
    }
    let latest = latest_core()?;
    let same = latest.generation == Some(crate::hc::GENERATION);
    let mut core = CORE.lock().unwrap();
    core.ready = (same && core.version.as_ref().is_some_and(|have| update_requested(&latest.version, have, dev_feed() && latest.hold)))
        .then(|| latest.version.clone());
    Ok(Some(latest))
}

#[derive(serde::Deserialize)]
struct CoreRelease {
    version: String,
    generation: Option<u64>,
    #[serde(default)]
    hold: bool,
}

fn dev_feed() -> bool {
    option_env!("HERDR_FORK_VERSION").is_some()
        && std::env::var("HERDR_RELEASES_URL").is_ok_and(|url| url.starts_with("file://"))
}

fn latest_core() -> Result<CoreRelease, String> {
    let url = if fork_feed() { FORK_CORE_MANIFEST.to_owned() } else { format!("{}/core/latest.json", releases()) };
    let text = curl_text(&url)?;
    serde_json::from_str(&text).map_err(|e| format!("{url}: {e}"))
}

/// FORK: whether the checker installs the newer core it found by itself.
fn auto_core_update(core: &CoreInfo) -> bool {
    core.ready.is_some() && core.managed.is_none() && !core.updating
}

fn after_update_target<'a>(have: &str, latest: Option<&'a CoreRelease>, generation: u64, core_min: &'a str) -> Option<&'a str> {
    if newer("0.1.5", have) {
        return None;
    }
    Some(match latest {
        Some(latest) if latest.generation == Some(generation) && newer(&latest.version, have) => &latest.version,
        _ => core_min,
    })
}

/// `hc update` (terminals keep running; the app reconnects when the core restarts).
pub fn update_core() {
    {
        let mut c = CORE.lock().unwrap();
        if c.updating || c.managed.is_some() {
            return;
        }
        c.updating = true;
        c.error = None;
    }
    std::thread::spawn(|| {
        let _install = CORE_INSTALL.lock().unwrap();
        let result = crate::core_bin::update();
        let mut c = CORE.lock().unwrap();
        c.updating = false;
        match result {
            Ok(now) => {
                c.version = Some(now.trim_start_matches("hc ").to_owned());
                c.ready = None;
                crate::telemetry::count("core_update_ok");
                if FORK_RELEASE {
                    check_now();
                }
            }
            Err(e) => {
                c.error = Some(e);
                crate::telemetry::count("core_update_failed");
            }
        }
    });
}

/// Downloads the latest release if it's newer. Ok(Some): a version is ready.
fn check(root: &Path) -> Result<Option<String>, String> {
    if fork_feed() {
        return check_manifest(root, FORK_APP_MANIFEST, None);
    }
    check_from(root, &releases())
}

fn check_from(root: &Path, releases: &str) -> Result<Option<String>, String> {
    check_manifest(root, &format!("{releases}/app/latest.json"), Some(releases))
}

/// FORK: upstream's check, with the manifest URL passed in; `notes` is the
/// server with per-version changelogs (fork releases have none).
fn check_manifest(root: &Path, manifest_url: &str, notes: Option<&str>) -> Result<Option<String>, String> {
    let text = curl_text(manifest_url)?;
    let manifest: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("{manifest_url}: {e}"))?;
    let version = manifest["version"].as_str().ok_or(format!("{manifest_url}: no version"))?;
    let held = manifest_url.starts_with("file://") && manifest["hold"].as_bool() == Some(true);
    if !update_requested(version, VERSION, held) {
        return Ok(None);
    }
    // Notes are optional: a missing feed must never hold up the update.
    if let Some(releases) = notes
        && !crate::update_notes::has(version)
        && let Ok(text) = curl_text(&format!("{releases}/app/{version}/changelog.md"))
    {
        crate::update_notes::cache(&text);
    }
    let staged = beside(root, ".new");
    if staged_version(root).as_deref() == Some(version) {
        return Ok(Some(version.to_owned()));
    }
    let entry = &manifest["targets"][target()];
    let (Some(url), Some(sha)) = (entry["url"].as_str(), entry["sha256"].as_str()) else {
        return Ok(None);
    };
    let url = if url.contains("://") {
        url.to_owned()
    } else if let Some(base) = notes {
        format!("{}/{}", base.trim_end_matches('/'), url.trim_start_matches('/'))
    } else {
        return Err("relative update URL without a feed root".into());
    };
    tracing::info!("downloading Herdr {version}");
    let work = beside(root, ".download");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let result = unpack(&url, sha, &work).and_then(|unpacked| {
        if version_of(&unpacked).as_deref() != Some(version) {
            return Err(format!("the download doesn't run as {version}"));
        }
        let _ = std::fs::remove_file(beside(root, ".new.json"));
        let _ = std::fs::remove_dir_all(&staged);
        std::fs::rename(&unpacked, &staged).map_err(|e| format!("{}: {e}", staged.display()))?;
        // Outside the bundle: writing a receipt must not change its signature.
        std::fs::write(beside(root, ".new.json"), serde_json::json!({ "version": version }).to_string()).map_err(|e| e.to_string())
    });
    let _ = std::fs::remove_dir_all(&work);
    result.map(|()| Some(version.to_owned()))
}

/// Downloads, checks and unpacks a release into `work`; returns the app inside.
fn unpack(url: &str, sha: &str, work: &Path) -> Result<PathBuf, String> {
    let tarball = work.join("app.tar.gz");
    run(crate::spawn::command(system("curl")).args(["-fsSL", "--max-time", "600", "-o"]).arg(&tarball).arg(url))?;
    let bytes = std::fs::read(&tarball).map_err(|e| e.to_string())?;
    if sha256(&bytes) != sha.to_ascii_lowercase() {
        return Err("the download is damaged (checksum mismatch)".into());
    }
    run(crate::spawn::command(system("tar")).arg("-xzf").arg(&tarball).arg("-C").arg(work))?;
    let app = work.join(PACKED);
    if cfg!(target_os = "macos") {
        // Authority is absent at -dv, even for a Developer ID release.
        let signature = Command::new("/usr/bin/codesign").arg("-dvv").arg(&app).output().map_err(|e| format!("codesign: {e}"))?;
        prepare_macos_bundle(&app, &signature)?;
    }
    Ok(app)
}

fn prepare_macos_bundle(app: &Path, signature: &std::process::Output) -> Result<(), String> {
    if release_signature(signature.status.success(), &String::from_utf8_lossy(&signature.stderr))? {
        run(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(app))?;
    } else {
        // Only known dev builds may change the plist and lose their signature.
        let home = std::env::var("HOME").unwrap_or_default();
        let path = format!("{home}/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin");
        let plist = app.join("Contents/Info.plist");
        run(Command::new("/usr/libexec/PlistBuddy").arg("-c").arg(format!("Add :LSEnvironment:PATH string {path}")).arg(&plist))?;
        run(Command::new("/usr/bin/codesign").args(["--force", "--sign", "-"]).arg(app))?;
    }
    Ok(())
}

fn release_signature(success: bool, signature: &str) -> Result<bool, String> {
    if success && signature.lines().any(|line| line.starts_with("Authority=Developer ID Application:")) {
        Ok(true)
    } else if (success && signature.lines().any(|line| line == "Signature=adhoc"))
        || (!success && signature.lines().any(|line| line.ends_with(": code object is not signed at all")))
    {
        Ok(false)
    } else {
        Err(format!("cannot determine app signature: {}", signature.trim()))
    }
}

/// curl and tar: on Windows its own (System32), since Git's tar, often first
/// on PATH, takes `C:\...` for a remote host.
pub fn system(name: &str) -> PathBuf {
    match std::env::var_os("SystemRoot").filter(|_| cfg!(windows)) {
        Some(root) => PathBuf::from(root).join("System32").join(format!("{name}.exe")),
        None => PathBuf::from(name),
    }
}

pub(crate) fn sha256(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn curl_text(url: &str) -> Result<String, String> {
    let out = crate::spawn::command(system("curl")).args(["-fsSL", "--max-time", "30", url]).stdin(Stdio::null()).output().map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        return Err(format!("{url}: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    String::from_utf8(out.stdout).map_err(|e| e.to_string())
}

fn run(cmd: &mut Command) -> Result<(), String> {
    let out = cmd.stdin(Stdio::null()).output().map_err(|e| format!("{:?}: {e}", cmd.get_program()))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("{:?}: {}", cmd.get_program(), String::from_utf8_lossy(&out.stderr).trim()))
    }
}

fn exe_in(app: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        app.join("Contents/MacOS/Herdr")
    } else {
        app.join(format!("herdr-app{}", std::env::consts::EXE_SUFFIX))
    }
}

/// What `herdr-app --version` says in this folder or bundle (`0.2.0`).
fn version_of(app: &Path) -> Option<String> {
    let out = crate::spawn::command(exe_in(app)).arg("--version").stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() {
        return None;
    }
    text.trim().strip_prefix("herdr-app ").map(str::to_owned)
}

/// `a` is a later version than `b` (semver; `0.2.0-rc.1` comes before `0.2.0`).
pub(crate) fn newer(a: &str, b: &str) -> bool {
    // FORK: fork builds (`0.1.22-fork.12.1`) order by their base version, then
    // their build numbers, and come after the plain version they build on.
    if (a.contains("-fork.") || b.contains("-fork."))
        && let (Some(a), Some(b)) = (fork_order(a), fork_order(b))
    {
        return a > b;
    }
    fn parts(v: &str) -> (Vec<u64>, Option<&str>) {
        let (core, pre) = v.trim_start_matches('v').split_once('-').map_or((v.trim_start_matches('v'), None), |(c, p)| (c, Some(p)));
        (core.split('.').map(|n| n.parse().unwrap_or(0)).collect(), pre)
    }
    let ((ca, pa), (cb, pb)) = (parts(a), parts(b));
    match ca.cmp(&cb) {
        std::cmp::Ordering::Equal => match (pa, pb) {
            (None, Some(_)) => true,
            (Some(x), Some(y)) => x > y,
            _ => false,
        },
        o => o == std::cmp::Ordering::Greater,
    }
}

/// FORK: a plain or fork version's base and build numbers, which order it;
/// None for another pre-release.
pub(crate) fn fork_order(v: &str) -> Option<(Vec<u64>, Vec<u64>)> {
    let numbers = |s: &str| s.split('.').map(|n| n.parse().ok()).collect::<Option<Vec<u64>>>();
    let v = v.trim_start_matches('v');
    let (base, build) = match v.split_once('-') {
        Some((base, suffix)) => (base, numbers(suffix.strip_prefix("fork.")?)?),
        None => (v, Vec::new()),
    };
    Some((numbers(base)?, build))
}

/// A receipt is published only after the archive and its executable were verified.
/// Legacy stages without one are left for the normal checker to download again.
fn staged_version(root: &Path) -> Option<String> {
    let staged = beside(root, ".new");
    let receipt = beside(root, ".new.json");
    let version = std::fs::read(&receipt).ok().and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|value| value["version"].as_str().map(str::to_owned));
    let version = version?;
    if version_of(&staged).as_deref() != Some(&version) {
        tracing::warn!("update: staged executable does not match its verified manifest; discarding it");
        let _ = std::fs::remove_file(receipt);
        let _ = std::fs::remove_dir_all(staged);
        return None;
    }
    Some(version)
}

fn update_requested(target: &str, running: &str, held: bool) -> bool {
    newer(target, running) || (held && target != running)
}

// A hold invalidates any other staged version. A downgrade is authorized only
// while the local feed still holds that exact version.
fn staged_allowed(version: &str, running: &str) -> bool {
    let feed = releases();
    if feed.starts_with("file://")
        && let Ok(text) = curl_text(&format!("{}/app/latest.json", feed.trim_end_matches('/')))
        && let Ok(manifest) = serde_json::from_str::<serde_json::Value>(&text)
        && manifest["hold"].as_bool() == Some(true)
    {
        return manifest["version"].as_str() == Some(version) && version != running;
    }
    newer(version, running)
}

fn startup_target<'a>(running: &str, staged: Option<&'a str>, relaunched: Option<&str>) -> Option<&'a str> {
    if relaunched.is_some() {
        return None;
    }
    staged.filter(|version| staged_allowed(version, running))
}

/// Windows can't rename a folder that is a process's working directory, and a
/// launcher or shortcut may start the app in its own folder. Leave it before
/// the core and terminals inherit it, or no update could ever be put in place.
pub fn leave_install_folder() {
    if !cfg!(windows) {
        return;
    }
    let (Some(root), Ok(cwd)) = (root(), std::env::current_dir()) else { return };
    if cwd.canonicalize().is_ok_and(|cwd| cwd.starts_with(&root))
        && let Some(home) = std::env::home_dir()
        && let Err(e) = std::env::set_current_dir(&home)
    {
        tracing::warn!("update: cannot leave the install folder for {}: {e}", home.display());
    }
}

/// Recover a staged hotfix even when the previous window never quit cleanly.
/// The inherited expected version allows only one automatic relaunch.
pub fn apply_on_startup() -> bool {
    let expected = std::env::var("HERDR_APP_UPDATE_EXPECTED").ok();
    if let Some(expected) = &expected {
        // SAFETY: startup runs before any app threads. Do not leak the guard
        // into the core's environment and every terminal it later starts.
        unsafe { std::env::remove_var("HERDR_APP_UPDATE_EXPECTED") };
        if expected != VERSION {
            tracing::warn!("update: relaunched as {}, expected {expected}; not retrying", VERSION);
        }
        return false;
    }
    let Some(root) = checks_app() else { return false };
    let staged = staged_version(&root);
    let Some(version) = startup_target(VERSION, staged.as_deref(), expected.as_deref()) else { return false };
    match install_and_relaunch(&root, version) {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!("update: cannot install and relaunch: {error}");
            false
        }
    }
}

/// Replaces the install on a normal quit without starting a new window.
pub fn apply() -> std::io::Result<()> {
    if let Some((root, _)) = ready_install() {
        swap(&root)?;
        finish_swap(&root, true);
    }
    Ok(())
}

/// Returns true once the relaunch has been scheduled, not once the new app is ready.
pub fn apply_and_relaunch() -> std::io::Result<bool> {
    let Some((root, version)) = ready_install() else { return Ok(false) };
    install_and_relaunch(&root, &version)?;
    Ok(true)
}

fn ready_install() -> Option<(PathBuf, String)> {
    let ready = ready()?;
    let root = root()?;
    if staged_version(&root).as_deref() != Some(ready.as_str()) || !staged_allowed(&ready, VERSION) {
        return None;
    }
    Some((root, ready))
}

#[cfg(unix)]
fn install_and_relaunch(root: &Path, version: &str) -> std::io::Result<()> {
    swap(root)?;
    finish_swap(root, true);
    if !relaunch_expected(Some(version)) {
        return Err(std::io::Error::other("cannot schedule a relaunch; close and reopen Herdr to switch"));
    }
    Ok(())
}

#[cfg(windows)]
fn install_and_relaunch(root: &Path, version: &str) -> std::io::Result<()> {
    windows_relaunch::install_and_schedule(root, version)
}

fn swap(root: &Path) -> std::io::Result<()> {
    let staged = beside(root, ".new");
    let old = beside(root, ".old");
    let _ = std::fs::remove_dir_all(&old);
    if let Err(e) = std::fs::rename(root, &old) {
        tracing::warn!("update: cannot move {} aside: {e}", root.display());
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&staged, root) {
        tracing::warn!("update: cannot put the new version in place: {e}");
        if let Err(rollback) = std::fs::rename(&old, root) {
            tracing::error!("update: cannot restore the previous version: {rollback}");
        }
        return Err(e);
    }
    Ok(())
}

fn finish_swap(root: &Path, update_core: bool) {
    let _ = std::fs::remove_file(beside(root, ".new.json"));
    *READY.lock().unwrap() = None;
    // The supervised Windows update is App-only. Do not start a Core update
    // or let its completion remove the backup while the helper may need it.
    if update_core {
        let _ = std::fs::write(marker(), "");
    }
}

/// Opens the app again once this process has exited (after `apply`).
pub fn relaunch() -> bool {
    #[cfg(windows)]
    { windows_relaunch::restart() }
    #[cfg(unix)]
    { relaunch_expected(None) }
}

fn relaunch_exe(root: Option<PathBuf>, expected: Option<&str>) -> Option<PathBuf> {
    match (root, expected) {
        (Some(root), _) => Some(exe_in(&root)),
        (None, None) => std::env::current_exe().ok(),
        (None, Some(_)) => None,
    }
}

/// Opens the app again once this process has exited (after `apply`).
#[cfg(unix)]
fn relaunch_expected(expected: Option<&str>) -> bool {
    let root = root();
    let bundle = cfg!(target_os = "macos") && expected.is_none() && root.is_some();
    let target = if bundle { root } else { relaunch_exe(root, expected) };
    let Some(target) = target else { return false };
    let open = if bundle { r#"open "$1""# } else { r#"exec "$1""# };
    let script = format!("while kill -0 \"$0\" 2>/dev/null; do sleep 0.1; done; {open}");
    let spawned = {
        use std::os::unix::process::CommandExt;
        let mut command = Command::new("sh");
        if let Some(expected) = expected {
            command.env("HERDR_APP_UPDATE_EXPECTED", expected);
        }
        command
            .arg("-c")
            .arg(script)
            .arg(std::process::id().to_string())
            .arg(target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
    };
    match spawned {
        Ok(_) => true,
        Err(e) => {
            tracing::warn!("update: cannot reopen the app: {e}");
            false
        }
    }
}

/// Left by `apply`: the next start brings the core up to date too.
fn marker() -> PathBuf {
    crate::mods::app_dir().join(".updated")
}

/// The first start after an app update brings the core to the latest release
/// of this app's generation (`hc update --version`, terminals kept). If the
/// release check fails or offers another generation, keep the minimum pin.
/// Cores before 0.1.5 lack `--version`: they keep their same-generation update
/// path. A core a package manager owns is left alone.
pub fn after_update(connected: std::sync::Arc<crate::hc::Core>) {
    if std::fs::remove_file(marker()).is_err() {
        return;
    }
    CORE.lock().unwrap().updating = true;
    std::thread::spawn(move || {
        let _install = CORE_INSTALL.lock().unwrap();
        if after_update_managed(connected.call("server.status", serde_json::json!({})).map_err(|e| e.to_string())) {
            CORE.lock().unwrap().updating = false;
            return;
        }
        let have = crate::core_bin::version(&crate::core_bin::path()).unwrap_or_default();
        let latest = latest_core().map_err(|e| tracing::warn!("core release check after app update: {e}")).ok();
        let target = after_update_target(have.trim_start_matches("hc "), latest.as_ref(), crate::hc::GENERATION, crate::hc::core_min());
        let result = crate::core_bin::update_to(target);
        let mut core = CORE.lock().unwrap();
        core.updating = false;
        match result {
            Ok(now) => {
                // On Windows a relaunch helper may still need this backup.
                #[cfg(not(windows))]
                if let Some(root) = root() {
                    let _ = std::fs::remove_dir_all(beside(&root, ".old"));
                }
                tracing::info!("herdr-core is {now}");
                core.version = Some(now.trim_start_matches("hc ").to_owned());
                core.error = None;
                if FORK_RELEASE {
                    check_now();
                }
            }
            Err(e) => {
                tracing::warn!("herdr-core update: {e}");
                core.error = Some(e);
            }
        }
    });
}

fn after_update_managed(status: Result<serde_json::Value, String>) -> bool {
    match status {
        Ok(status) => {
            let text = |key: &str| status[key].as_str().map(str::to_owned);
            set_core(text("version").map(|v| v.trim_start_matches("hc ").to_owned()), text("installed_by"));
            core().managed.is_some()
        }
        Err(e) => {
            tracing::warn!("cannot check core ownership after app update: {e}; attempting the core update");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_restart_reopens_source_build_but_update_requires_installation() {
        assert_eq!(relaunch_exe(None, None), std::env::current_exe().ok());
        assert_eq!(relaunch_exe(None, Some("1.0")), None);
        let root = PathBuf::from("install");
        assert_eq!(relaunch_exe(Some(root.clone()), None), Some(exe_in(&root)));
    }

    #[cfg(unix)]
    #[test]
    fn managed_cores_report_new_releases_without_running_updates() {
        const CHILD: &str = "HERDR_TEST_MANAGED_CORE_UPDATE";
        if std::env::var_os(CHILD).is_none() {
            let root = std::env::temp_dir().join(format!("herdr-managed-release-{}", std::process::id()));
            std::fs::create_dir_all(root.join("core")).unwrap();
            std::fs::write(root.join("core/latest.json"), r#"{"version":"0.1.20","generation":1}"#).unwrap();
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "update::tests::managed_cores_report_new_releases_without_running_updates", "--nocapture"])
                .env(CHILD, "1")
                .env("HERDR_RELEASES_URL", format!("file://{}", root.display()))
                .output().unwrap();
            std::fs::remove_dir_all(root).unwrap();
            assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            return;
        }
        crate::core_bin::use_core(PathBuf::from("/nonexistent/herdr-core"));
        for manager in ["nix", "homebrew", "mise", "system package manager"] {
            CORE.lock().unwrap().error = Some("an earlier update failed".into());
            set_core(Some("0.1.18".into()), Some(manager.into()));
            check_core().unwrap();
            assert_eq!(core().ready.as_deref(), Some("0.1.20"));
            update_core();
            let state = core();
            assert_eq!(state.managed.as_deref(), Some(manager));
            assert!(!state.updating);
            assert!(state.error.is_none());
            assert_eq!(state.ready.as_deref(), Some("0.1.20"));
            assert!(after_update_managed(Ok(serde_json::json!({"version":"0.1.18", "installed_by":manager}))));
            assert!(!after_update_managed(Err("connection closed".into())), "a failed ownership lookup must still attempt the update");
        }
        assert!(!after_update_managed(Ok(serde_json::json!({"version":"0.1.18", "installed_by":null}))));
    }

    #[test]
    fn failed_check_clears_success_and_recovery_records_a_new_time() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        // An isolated release server drops the first connection, then recovers.
        // No environment changes, app window, core, or installed files are involved.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for recover in [false, true] {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                }
                assert!(request.starts_with(b"GET /app/latest.json HTTP/1.1\r\n"));
                if recover {
                    let body = format!(r#"{{"version":"{}"}}"#, env!("CARGO_PKG_VERSION"));
                    write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                }
            }
        });
        let home = std::env::temp_dir().join(format!("herdr-offline-check-{}", std::process::id()));
        let mut checked = checked_at(true, 100);
        assert_eq!(checked, Some(100));
        let failed = check_from(&home, &url);
        assert!(failed.is_err(), "a dropped connection must fail: {failed:?}");
        checked = checked_at(failed.is_ok(), 200);
        assert_eq!(checked, None);
        let recovered = check_from(&home, &url);
        assert_eq!(recovered, Ok(None));
        checked = checked_at(recovered.is_ok(), 300);
        assert_eq!(checked, Some(300));
        server.join().unwrap();
    }

    #[test]
    fn develop_and_release_versions_order_by_commit_then_channel() {
        assert!(newer("0.1.22-fork.2217.1", "0.1.22-fork.2216.1"));
        assert!(newer("0.1.22-fork.2217.1", "0.1.22-fork.2216.2"));
        assert!(newer("0.1.22-fork.2217.2", "0.1.22-fork.2217.1"));
        assert!(!newer("0.1.22-fork.2216.2", "0.1.22-fork.2217.1"));
    }

    #[test]
    fn held_target_can_replace_a_newer_running_build() {
        assert!(update_requested("0.1.22-fork.2216.1", "0.1.22-fork.2217.1", true));
        assert!(!update_requested("0.1.22-fork.2216.1", "0.1.22-fork.2217.1", false));
        assert!(!update_requested("0.1.22-fork.2217.1", "0.1.22-fork.2217.1", true));
    }

    #[test]
    fn startup_applies_only_a_newer_version_and_never_relaunches_twice() {
        assert_eq!(startup_target("0.1.7", Some("0.1.8"), None), Some("0.1.8"));
        for staged in [None, Some("0.1.6"), Some("0.1.7")] {
            assert_eq!(startup_target("0.1.7", staged, None), None);
        }
        for expected in ["0.1.7", "0.1.8", "0.1.9"] {
            assert_eq!(startup_target("0.1.7", Some("0.1.8"), Some(expected)), None);
        }
    }

    #[cfg(unix)]
    #[test]
    fn stages_need_a_receipt_and_a_matching_executable() {
        use std::os::unix::fs::PermissionsExt;
        let work = std::env::temp_dir().join(format!("herdr-update-{}", std::process::id()));
        let root = work.join(PACKED);
        let staged = beside(&root, ".new");
        let receipt = beside(&root, ".new.json");
        let exe = exe_in(&staged);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, "#!/bin/sh\necho herdr-app 0.1.8\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(staged_version(&root), None);
        assert!(staged.is_dir()); // Legacy stages are left for the checker.
        std::fs::write(&receipt, r#"{"version":"0.1.8"}"#).unwrap();
        assert_eq!(staged_version(&root).as_deref(), Some("0.1.8"));
        std::fs::write(&receipt, r#"{"version":"0.1.9"}"#).unwrap();
        assert_eq!(staged_version(&root), None);
        assert!(!staged.exists());
        assert!(!receipt.exists());
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, "corrupt").unwrap();
        std::fs::write(&receipt, r#"{"version":"0.1.8"}"#).unwrap();
        assert_eq!(staged_version(&root), None);
        assert!(!staged.exists());
        std::fs::remove_dir_all(work).unwrap();
    }

    // Windows' remove_dir_all deletes the file blocker, so the swap goes through there.
    #[cfg(unix)]
    #[test]
    fn failed_swap_keeps_the_download_and_reports_the_os_error() {
        let work = std::env::temp_dir().join(format!("herdr-update-blocked-{}", std::process::id()));
        let root = work.join(PACKED);
        let staged = beside(&root, ".new");
        let receipt = beside(&root, ".new.json");
        let old = beside(&root, ".old");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&staged).unwrap();
        std::fs::write(&receipt, r#"{"version":"9.9.9"}"#).unwrap();
        // A file at the backup path blocks renaming the installed folder.
        std::fs::write(&old, "blocker").unwrap();
        let error = swap(&root).unwrap_err();
        assert!(error.raw_os_error().is_some(), "{error}");
        assert!(root.is_dir());
        assert!(staged.is_dir());
        assert!(receipt.is_file());
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "blocker");
        std::fs::remove_dir_all(work).unwrap();
    }

    #[test]
    fn failed_install_restores_the_previous_version() {
        let work = std::env::temp_dir().join(format!("herdr-update-rollback-{}", std::process::id()));
        let root = work.join(PACKED);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("previous"), "keep me").unwrap();
        // The missing stage fails only after the installed folder was moved.
        let error = swap(&root).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        assert_eq!(std::fs::read_to_string(root.join("previous")).unwrap(), "keep me");
        assert!(!beside(&root, ".old").exists());
        std::fs::remove_dir_all(work).unwrap();
    }

    #[test]
    fn signature_inspection_fails_closed() {
        let release = include_str!("../scripts/fixtures/codesign/developer-id.txt");
        let adhoc = include_str!("../scripts/fixtures/codesign/adhoc.txt");
        let unsigned = include_str!("../scripts/fixtures/codesign/unsigned.txt");
        assert_eq!(release_signature(true, release), Ok(true));
        assert_eq!(release_signature(true, adhoc), Ok(false));
        assert_eq!(release_signature(false, unsigned), Ok(false));
        for (success, output) in [(false, release), (false, adhoc), (true, unsigned), (true, ""), (false, "codesign: internal error"), (true, "Authority=Apple Development: Someone")] {
            assert!(release_signature(success, output).unwrap_err().starts_with("cannot determine app signature:"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn unknown_signature_does_not_modify_the_bundle() {
        use std::os::unix::process::ExitStatusExt;
        let work = std::env::temp_dir().join(format!("herdr-unknown-signature-{}", std::process::id()));
        let plist = work.join("Contents/Info.plist");
        std::fs::create_dir_all(plist.parent().unwrap()).unwrap();
        std::fs::write(&plist, "unchanged plist").unwrap();
        let signature = std::process::Output {
            status: std::process::ExitStatus::from_raw(1 << 8),
            stdout: Vec::new(),
            stderr: b"codesign: internal error".to_vec(),
        };
        assert_eq!(prepare_macos_bundle(&work, &signature), Err("cannot determine app signature: codesign: internal error".into()));
        assert_eq!(std::fs::read_to_string(plist).unwrap(), "unchanged plist");
        assert_eq!(std::fs::read_dir(work.join("Contents")).unwrap().count(), 1);
        std::fs::remove_dir_all(work).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "downloads the current release; runs real codesign on isolated bundles"]
    fn macos_unpack_preserves_release_signature_and_prepares_dev_builds() {
        let version = env!("CARGO_PKG_VERSION");
        let manifest: serde_json::Value = serde_json::from_str(&curl_text(&format!("{}/app/{version}/manifest.json", releases())).unwrap()).unwrap();
        let work = std::env::temp_dir().join(format!("herdr-signature-test-{}", std::process::id()));
        let signed = work.join("signed");
        let reference = work.join("reference");
        std::fs::create_dir_all(&signed).unwrap();
        std::fs::create_dir_all(&reference).unwrap();
        let entry = &manifest["targets"][target()];
        let app = unpack(entry["url"].as_str().unwrap(), entry["sha256"].as_str().unwrap(), &signed).unwrap();
        let signature = Command::new("/usr/bin/codesign").arg("-dvv").arg(&app).output().unwrap();
        assert_eq!(release_signature(signature.status.success(), &String::from_utf8_lossy(&signature.stderr)), Ok(true));
        run(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(&app)).unwrap();
        run(Command::new("tar").arg("-xzf").arg(signed.join("app.tar.gz")).arg("-C").arg(&reference)).unwrap();
        for file in ["Contents/Info.plist", "Contents/MacOS/Herdr", "Contents/_CodeSignature/CodeResources"] {
            assert_eq!(std::fs::read(app.join(file)).unwrap(), std::fs::read(reference.join(PACKED).join(file)).unwrap(), "{file} was modified");
        }
        for kind in ["adhoc", "unsigned"] {
            let source = reference.join(PACKED);
            let mut codesign = Command::new("/usr/bin/codesign");
            if kind == "adhoc" {
                codesign.args(["--force", "--sign", "-"]);
            } else {
                codesign.arg("--remove-signature");
            }
            run(codesign.arg(&source)).unwrap();
            let archive = work.join(format!("{kind}.tar.gz"));
            run(Command::new("tar").arg("-czf").arg(&archive).arg("-C").arg(&reference).arg(PACKED)).unwrap();
            let dev = work.join(kind);
            std::fs::create_dir_all(&dev).unwrap();
            let sha = sha256(&std::fs::read(&archive).unwrap());
            let app = unpack(&format!("file://{}", archive.display()), &sha, &dev).unwrap();
            let signature = Command::new("/usr/bin/codesign").arg("-dvv").arg(&app).output().unwrap();
            assert!(signature.status.success());
            let signature = String::from_utf8_lossy(&signature.stderr);
            assert_eq!(release_signature(true, &signature), Ok(false));
            assert!(signature.lines().any(|line| line == "Signature=adhoc"));
            run(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(&app)).unwrap();
            let path = Command::new("/usr/libexec/PlistBuddy").args(["-c", "Print :LSEnvironment:PATH"]).arg(app.join("Contents/Info.plist")).output().unwrap();
            assert!(path.status.success());
            assert!(String::from_utf8_lossy(&path.stdout).contains("/opt/homebrew/bin"));
        }
        std::fs::remove_dir_all(work).unwrap();
    }

    #[test]
    fn versions_compare_like_semver() {
        assert!(newer("0.2.0", "0.1.9"));
        assert!(newer("0.10.0", "0.9.0"));
        assert!(newer("1.0.0", "1.0.0-rc.1"));
        assert!(!newer("1.0.0-rc.1", "1.0.0"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.0.9", "0.1.0"));
    }

    #[test]
    fn fork_builds_order_by_build_number_after_their_base() {
        assert!(newer("0.1.22-fork.12.1", "0.1.22-fork.9.1"));
        assert!(newer("0.1.22-fork.12.2", "0.1.22-fork.12.1"));
        assert!(newer("0.1.22-fork.13.1", "0.1.22-fork.12.2"));
        assert!(!newer("0.1.22-fork.12.2", "0.1.22-fork.13.1"));
        assert!(newer("0.1.22-fork.1.1", "0.1.22"));
        assert!(newer("0.1.22-fork.1.1", "0.1.21-fork.99.1"));
        assert!(newer("0.1.23", "0.1.22-fork.99.1"));
        assert!(!newer("0.1.22", "0.1.22-fork.1.1"));
        assert!(!newer("0.1.16-fork.66.1", "0.1.16-fork.67.1"));
        assert!(!newer("0.1.16-fork.67.1", "0.1.16-fork.67.1"));
        // Other pre-releases keep upstream's order.
        assert!(newer("0.1.22", "0.1.22-rc.1"));
    }

    #[test]
    fn fork_releases_install_only_a_waiting_core_they_may_update() {
        let info = |ready: Option<&str>, managed: Option<&str>, updating| CoreInfo {
            ready: ready.map(Into::into),
            managed: managed.map(Into::into),
            updating,
            ..CoreInfo::default()
        };
        assert!(auto_core_update(&info(Some("0.1.22-fork.13.1"), None, false)));
        assert!(!auto_core_update(&info(None, None, false)));
        assert!(!auto_core_update(&info(Some("0.1.22-fork.13.1"), Some("homebrew"), false)));
        assert!(!auto_core_update(&info(Some("0.1.22-fork.13.1"), None, true)));
    }

    #[test]
    fn a_manifest_without_a_newer_version_downloads_nothing() {
        let work = std::env::temp_dir().join(format!("herdr-fork-manifest-{}", std::process::id()));
        std::fs::create_dir_all(&work).unwrap();
        let manifest = work.join("manifest.json");
        std::fs::write(&manifest, format!(r#"{{"version":"{VERSION}","targets":{{}}}}"#)).unwrap();
        let path = manifest.display().to_string().replace('\\', "/");
        let url = format!("file://{}{path}", if path.starts_with('/') { "" } else { "/" });
        assert_eq!(check_manifest(&work.join(PACKED), &url, None), Ok(None));
        assert!(!beside(&work.join(PACKED), ".download").exists());
        std::fs::remove_dir_all(work).unwrap();
    }

    #[test]
    fn after_app_update_targets_latest_only_in_our_generation() {
        let release = |version: &str, generation| CoreRelease { version: version.into(), generation, hold: false };
        let latest = release("0.1.13", Some(1));
        assert_eq!(after_update_target("0.1.12", Some(&latest), 1, "0.1.11"), Some("0.1.13"));
        for have in ["0.1.13", "0.1.14"] {
            assert_eq!(after_update_target(have, Some(&latest), 1, "0.1.11"), Some("0.1.11"));
        }
        for latest in [None, Some(release("0.2.0", Some(2))), Some(release("0.1.13", None))] {
            assert_eq!(after_update_target("0.1.12", latest.as_ref(), 1, "0.1.11"), Some("0.1.11"));
            assert_eq!(after_update_target("0.1.4", latest.as_ref(), 1, "0.1.11"), None);
        }
        assert_eq!(after_update_target("0.1.4", Some(&latest), 1, "0.1.11"), None);
        assert_eq!(after_update_target("0.1.5", Some(&latest), 1, "0.1.11"), Some("0.1.13"));
        assert_eq!(after_update_target("0.1.5", None, 1, "0.1.11"), Some("0.1.11"));
    }

    #[test]
    fn sha256_is_hex() {
        assert_eq!(sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
