//! Asynchronous text files for mods. Writes reject a stale editor snapshot.
use herdr_shell::{HostError, HostValue};
use std::collections::{HashMap, hash_map::Entry};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{LazyLock, Mutex};

pub const LIMIT: u64 = 1024 * 1024;
static WRITES: Mutex<()> = Mutex::new(());
type ReadResult = Result<Option<String>, String>;
type PendingReads = HashMap<(Option<String>, String), Vec<async_channel::Sender<ReadResult>>>;
static READS: LazyLock<Mutex<PendingReads>> = LazyLock::new(Mutex::default);

pub fn read(path: &Path) -> ReadResult {
    let open = || {
        if !std::fs::metadata(path)?.is_file() {
            return Err(std::io::Error::other("Not a regular file"));
        }
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // The path can be replaced with a pipe between metadata and open.
            options.custom_flags(libc::O_NONBLOCK);
        }
        let file = options.open(path)?;
        if !file.metadata()?.is_file() {
            return Err(std::io::Error::other("Not a regular file"));
        }
        Ok(file)
    };
    let file = match open() {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let mut text = String::new();
    file.take(LIMIT + 1)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    if text.len() as u64 > LIMIT {
        return Err("Text file exceeds 1 MiB".into());
    }
    Ok(Some(text))
}

const SAVE_CONFLICT: &str = "The file changed while saving. Reload before saving.";

/// Publish a new snapshot only if the expected text has not changed. The lock
/// serializes saves in this App process. Another process can still replace an
/// existing file between the final comparison and rename; sharing one App home
/// across running Apps is unsupported. New files are published exclusively.
pub(crate) fn write(path: &Path, text: &str, expected: Option<&str>) -> Result<(), String> {
    let _guard = WRITES.lock().map_err(|e| e.to_string())?;
    if text.len() as u64 > LIMIT {
        return Err("Text file exceeds 1 MiB".into());
    }
    if read(path)?.as_deref() != expected {
        return Err(
            "The file changed outside Herdr. Reload before saving; your draft is still here."
                .into(),
        );
    }
    let parent = path.parent().ok_or("File needs a parent directory")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    // Resolve symlinks so replacing the file does not replace the link itself.
    let target = crate::persist::resolve_target(path).map_err(|e| e.to_string())?;
    let (staged, mut file) = StagedFile::create_sibling(&target).map_err(|e| e.to_string())?;
    if expected.is_some() {
        let permissions = std::fs::metadata(&target)
            .map_err(|e| e.to_string())?
            .permissions();
        file.set_permissions(permissions)
            .map_err(|e| e.to_string())?;
    }
    file.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    drop(file);

    if read(&target)?.as_deref() != expected {
        return Err(SAVE_CONFLICT.into());
    }
    staged.publish(&target, expected.is_some())
}

/// Owns the sibling name only after exclusive creation. The open file is
/// dropped first, including on an early return, so Windows can remove it.
struct StagedFile {
    path: std::path::PathBuf,
    moved: bool,
}

impl StagedFile {
    fn create(path: std::path::PathBuf) -> std::io::Result<(Self, std::fs::File)> {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        Ok((Self { path, moved: false }, file))
    }

    fn create_sibling(target: &Path) -> std::io::Result<(Self, std::fs::File)> {
        use std::{
            sync::atomic::{AtomicU64, Ordering},
            time::{SystemTime, UNIX_EPOCH},
        };
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(std::io::Error::other)?;
        let path = target.with_file_name(format!(
            ".herdr-app-write-{}-{:x}-{:x}",
            std::process::id(),
            time.as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        Self::create(path)
    }

    fn publish(mut self, target: &Path, replace: bool) -> Result<(), String> {
        self.moved = if replace {
            std::fs::rename(&self.path, target).map_err(|e| e.to_string())?;
            true
        } else {
            self.publish_new(target).map_err(|error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    SAVE_CONFLICT.into()
                } else {
                    error.to_string()
                }
            })?
        };
        Ok(())
    }

    fn publish_new(&self, target: &Path) -> std::io::Result<bool> {
        let moved = try_move_new(&self.path, target)?;
        if !moved {
            // Some filesystems lack an exclusive rename. A hard link can also
            // publish without clobbering a file created after our final read.
            std::fs::hard_link(&self.path, target)?;
        }
        Ok(moved)
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        if !self.moved
            && let Err(error) = std::fs::remove_file(&self.path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(path = %self.path.display(), %error, "could not remove staged text file");
        }
    }
}

/// Returns false only when this platform or filesystem lacks exclusive rename.
#[cfg(target_os = "linux")]
fn try_move_new(source: &Path, target: &Path) -> std::io::Result<bool> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let source = CString::new(source.as_os_str().as_bytes())?;
    let target = CString::new(target.as_os_str().as_bytes())?;
    // Use the syscall so older libc versions can take the same fallback as
    // older kernels. Both path pointers remain valid for the call.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            source.as_ptr(),
            libc::AT_FDCWD,
            target.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        return Ok(true);
    }
    let error = std::io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP) => Ok(false),
        _ => Err(error),
    }
}

#[cfg(windows)]
fn try_move_new(source: &Path, target: &Path) -> std::io::Result<bool> {
    let source = windows_move_path(source)?;
    let target = windows_move_path(target)?;
    // Both paths name sibling files. Neither replacement nor a copy/delete
    // across volumes is allowed. The null-terminated buffers live for this call.
    if unsafe {
        windows_sys::Win32::Storage::FileSystem::MoveFileExW(source.as_ptr(), target.as_ptr(), 0)
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(true)
}

#[cfg(windows)]
fn windows_move_path(path: &Path) -> std::io::Result<Vec<u16>> {
    use std::{
        os::windows::ffi::OsStrExt,
        path::{Component, Prefix},
    };
    let path = std::path::absolute(path)?;
    let mut wide: Vec<_> = path.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "File path contains a null character",
        ));
    }
    // Preserve the long-path support of std::fs for drives and UNC shares.
    const MAX_PATH: usize = 260;
    if wide.len() >= MAX_PATH
        && let Some(Component::Prefix(prefix)) = path.components().next()
    {
        match prefix.kind() {
            Prefix::Disk(_) => {
                wide.splice(..0, r"\\?\".encode_utf16());
            }
            Prefix::UNC(..) => {
                wide.splice(..2, r"\\?\UNC\".encode_utf16());
            }
            _ => {}
        };
    }
    wide.push(0);
    Ok(wide)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn try_move_new(_: &Path, _: &Path) -> std::io::Result<bool> {
    Ok(false)
}

/// Reads off the UI thread: the text, or null when absent.
pub fn read_with(
    on: Option<String>,
    path: String,
    read: impl FnOnce(Option<&str>, &str) -> ReadResult + Send + 'static,
) -> async_channel::Receiver<ReadResult> {
    let (tx, rx) = async_channel::bounded(1);
    let key = (on, path);
    match READS.lock().unwrap().entry(key.clone()) {
        Entry::Occupied(mut entry) => entry.get_mut().push(tx),
        Entry::Vacant(entry) => {
            entry.insert(vec![tx]);
            std::thread::spawn(move || {
                let result = read(key.0.as_deref(), &key.1);
                let waiting = READS.lock().unwrap().remove(&key).unwrap_or_default();
                for tx in waiting {
                    let _ = tx.try_send(result.clone());
                }
            });
        }
    }
    rx
}

/// A folder's entries on this computer, by name: `{name, folder, modified}`
/// (milliseconds since 1970, null when unknown), or None when it is absent.
fn list(path: &Path) -> Result<Option<Vec<serde_json::Value>>, String> {
    let entries = match std::fs::read_dir(path) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let mut out: Vec<serde_json::Value> = entries
        .flatten()
        .map(|entry| {
            // A link counts as what it points to.
            let meta = std::fs::metadata(entry.path()).ok();
            let modified = meta
                .as_ref()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as f64);
            serde_json::json!({
                "name": entry.file_name().to_string_lossy(),
                "folder": meta.as_ref().is_some_and(std::fs::Metadata::is_dir),
                "modified": modified,
            })
        })
        .collect();
    out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(Some(out))
}

/// Lists a folder off the UI thread (`list`).
pub fn list_with(
    path: String,
) -> impl std::future::Future<Output = Result<HostValue, HostError>> + Send {
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = tx.send_blocking(list(Path::new(&path)));
    });
    async move {
        let value = rx
            .recv()
            .await
            .map_err(|e| HostError::new(e.to_string()))?
            .map_err(HostError::new)?;
        Ok(value.map_or(HostValue::Null, |entries| {
            crate::mods::to_host(&serde_json::Value::Array(entries))
        }))
    }
}

fn write_in_namespace(path: &Path, text: &str, expected: Option<&str>, distro: Option<&str>) -> Result<(), String> {
    if let Some(guest) = distro.and_then(|d| crate::wsl::guest_path(path, d)) {
        let _guard = WRITES.lock().map_err(|e| e.to_string())?;
        if text.len() as u64 > LIMIT || expected.is_some_and(|s| s.len() as u64 > LIMIT) {
            return Err("Text file exceeds 1 MiB".into());
        }
        crate::wsl::write_text(&guest, text, expected)
    } else {
        write(path, text, expected)
    }
}

pub fn write_text(
    path: String,
    text: String,
    expected: Option<String>,
) -> impl std::future::Future<Output = Result<HostValue, HostError>> + Send {
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        // Guest writes must retain POSIX permissions; do not save through UNC.
        let _ = tx.send_blocking(write_in_namespace(Path::new(&path), &text, expected.as_deref(), crate::wsl::active()));
    });
    async move {
        rx.recv()
            .await
            .map_err(|e| HostError::new(e.to_string()))?
            .map_err(HostError::new)?;
        Ok(HostValue::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guest_write_paths_preserve_linux_names_and_leave_host_files_native() {
        let host = Path::new(r"C:\Herdr\settings.json");
        let literal = Path::new(r"/home/alice/back\slash.txt");
        assert_eq!(crate::wsl::guest_path(host, "Ubuntu"), None);
        assert_eq!(crate::wsl::guest_path(literal, "Ubuntu").as_deref(), literal.to_str());
    }

    #[test]
    fn creates_updates_and_rejects_stale_text() {
        let root = crate::test_tmp().join(format!(
            "herdr-app-files-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = root.join(".brain/todo.md");
        assert_eq!(read(&path).unwrap(), None);
        write(&path, "- [ ] Task\n", None).unwrap();
        assert!(write(&path, "overwrite", None).is_err());
        write(&path, "- [x] Task\n", Some("- [ ] Task\n")).unwrap();
        assert!(write(&path, "stale", Some("- [ ] Task\n")).is_err());
        assert_eq!(read(&path).unwrap().unwrap(), "- [x] Task\n");
        std::fs::remove_dir_all(root).unwrap();
    }

    fn test_directory(name: &str) -> std::path::PathBuf {
        let root = crate::test_tmp().join(format!(
            "herdr-app-files-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn first_publish_does_not_replace_a_file_created_after_the_final_read() {
        let root = test_directory("publish-race");
        let target = root.join("settings.json");
        let (staged, mut file) = StagedFile::create_sibling(&target).unwrap();
        let sibling = staged.path.clone();
        file.write_all(b"our draft").unwrap();
        drop(file);

        assert_eq!(read(&target).unwrap(), None);
        // Model the other process winning between the last read and publish.
        std::fs::write(&target, "their draft").unwrap();
        assert_eq!(staged.publish(&target, false), Err(SAVE_CONFLICT.into()));
        assert_eq!(read(&target).unwrap().as_deref(), Some("their draft"));
        assert!(!sibling.try_exists().unwrap());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_colliding_stage_name_remains_owned_by_its_creator() {
        let root = test_directory("stage-collision");
        let sibling = root.join(".herdr-app-write-occupied");
        let (owner, mut file) = StagedFile::create(sibling.clone()).unwrap();
        file.write_all(b"their draft").unwrap();
        drop(file);

        let error = StagedFile::create(sibling.clone())
            .err()
            .expect("exclusive creation must fail");
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(read(&sibling).unwrap().as_deref(), Some("their draft"));
        drop(owner);
        assert!(!sibling.try_exists().unwrap());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn creates_a_unicode_file_in_a_path_longer_than_win32_max_path() {
        let root = test_directory("long-path");
        let mut path = root.clone();
        while path.as_os_str().len() <= 260 {
            path.push("long-parent-directory");
        }
        path.push("Résumé.txt");
        write(&path, "first", None).unwrap();
        assert_eq!(read(&path).unwrap().as_deref(), Some("first"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_to_a_fifo_is_rejected_without_waiting_for_a_writer() {
        use std::{ffi::CString, os::unix::{ffi::OsStrExt, fs::symlink}, time::Duration};
        let root = crate::test_tmp().join(format!("herdr-app-preview-fifo-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let fifo = root.join("pipe");
        let path = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        let link = root.join("preview");
        symlink(fifo, &link).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || { let _ = tx.send(read(&link)); });
        let result = rx.recv_timeout(Duration::from_secs(2));
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(result.unwrap().unwrap_err(), "Not a regular file");
    }

    #[test]
    fn same_file_reads_share_outstanding_work_only_on_the_same_machine() {
        let (release, blocked) = std::sync::mpsc::channel();
        let path = "duplicate-preview-test".to_string();
        let first = read_with(None, path.clone(), move |_, _| {
            blocked.recv().unwrap();
            Ok(Some("first".into()))
        });
        let second = read_with(None, path.clone(), |_, _| Ok(Some("duplicate".into())));
        let remote = read_with(Some("remote".into()), path.clone(), |_, _| Ok(Some("remote".into())));
        release.send(()).unwrap();
        assert_eq!(first.recv_blocking().unwrap().unwrap().as_deref(), Some("first"));
        assert_eq!(second.recv_blocking().unwrap().unwrap().as_deref(), Some("first"));
        assert_eq!(remote.recv_blocking().unwrap().unwrap().as_deref(), Some("remote"));
        let again = read_with(None, path, |_, _| Ok(Some("new".into())));
        assert_eq!(again.recv_blocking().unwrap().unwrap().as_deref(), Some("new"));
    }
}
