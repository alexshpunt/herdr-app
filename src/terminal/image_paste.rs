//! Prepares remote clipboard images without changing the source or the Core's transfer limit.

use anyhow::{Context as _, Result, bail};
use gpui::{Image, ImageFormat as ClipboardFormat};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader};
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Cursor, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

// The pinned Herdr Core rejects a single put over 8 MiB.
const PUT_LIMIT: usize = 8 * 1024 * 1024;
const DECODE_LIMIT: u64 = 256 * 1024 * 1024;

pub(super) enum Source {
    Clipboard(Image),
    File(PathBuf),
}

#[derive(Debug)]
pub(super) struct Original(PathBuf);

impl Original {
    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn note(&self, host: &str) -> String {
        let safe = |s: &str| {
            let mut out = String::new();
            for ch in s.chars() {
                if ch.is_control() {
                    out.extend(ch.escape_default());
                } else {
                    out.push(ch);
                }
            }
            out
        };
        format!("Full-resolution original on {}: {}", safe(host), safe(&self.0.to_string_lossy()))
    }
}

#[derive(Debug)]
pub(super) struct Sent {
    pub path: String,
    pub original: Option<Original>,
}

#[derive(Debug)]
pub(super) struct Failure {
    pub reason: String,
    pub original: Option<Original>,
}

pub(super) fn raster_path(path: &Path) -> bool {
    matches!(ImageFormat::from_path(path), Ok(
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP
        | ImageFormat::Bmp | ImageFormat::Tiff | ImageFormat::Ico | ImageFormat::Pnm
    ))
}

pub(super) fn source_host() -> String {
    if cfg!(windows) {
        return std::env::var("COMPUTERNAME").ok().filter(|s| !s.is_empty())
            .unwrap_or_else(|| "the Windows computer running Herdr App".into());
    }
    std::process::Command::new("hostname").output().ok().filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok()).map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty()).unwrap_or_else(|| "the computer running Herdr App".into())
}

impl Source {
    pub fn send(self, app_home: &Path, put: impl FnOnce(&Path) -> Result<String, String>) -> Result<Sent, Failure> {
        let mut original = None;
        let mut scratch = None;
        let result = (|| {
            let (path, preview, report_original) = match self {
                Self::File(path) => {
                    let path = std::path::absolute(path).context("couldn't resolve the copied path")?;
                    let bytes = fs::metadata(&path).context("couldn't open the copied image")?;
                    if !bytes.is_file() {
                        bail!("The copied image is not a regular file");
                    }
                    original = Some(Original(path.clone()));
                    let oversized = bytes.len() > PUT_LIMIT as u64;
                    let reader = ImageReader::open(&path)?.with_guessed_format()?;
                    let decoder = open_image(reader).context("couldn't read the copied image")?;
                    let preview = oversized.then(|| oriented_image(decoder).and_then(preview_png)).transpose()?;
                    (path, preview, oversized)
                }
                Self::Clipboard(image) => {
                    let dir = scratch.insert(Scratch::new(app_home).context("couldn't save the clipboard image")?);
                    let path = dir.write("original", image.format.extension(), &image.bytes)
                        .context("couldn't save the clipboard image")?;
                    original = Some(Original(path.clone()));
                    let oversized = image.bytes.len() > PUT_LIMIT;
                    let preview = if image.format == ClipboardFormat::Svg && !oversized {
                        // A fitting SVG already goes through put unchanged, as a file.
                        None
                    } else {
                        let (format, normalize) = bitmap_format(image.format)?;
                        let decoder = open_image(ImageReader::with_format(Cursor::new(image.bytes), format))
                            .context("couldn't read the clipboard image")?;
                        (oversized || normalize).then(|| oriented_image(decoder).and_then(preview_png)).transpose()?
                    };
                    // Report the original even if lossless conversion alone makes an oversized bitmap fit.
                    let report_original = oversized || preview.as_ref().is_some_and(|png| png.resized);
                    (path, preview, report_original)
                }
            };
            let upload = match preview {
                Some(png) => {
                    if scratch.is_none() {
                        scratch = Some(Scratch::new(app_home).context("couldn't stage the image preview")?);
                    }
                    let dir = scratch.as_mut().expect("preview has a staging directory");
                    dir.preview = Some(dir.dir.join("preview.png"));
                    dir.write("preview", "png", &png.bytes).context("couldn't stage the image preview")?
                }
                None => path,
            };
            let there = put(&upload).map_err(anyhow::Error::msg)?;
            Ok(Sent { path: there, original: if report_original { original.take() } else { None } })
        })();
        // Keep clipboard originals when we gave out their name, including on failure.
        // The source of a copied file is never in the staging directory.
        if let Some(dir) = &mut scratch {
            dir.keep_original = match &result {
                Ok(sent) => sent.original.is_some(),
                Err(_) => original.is_some(),
            } && dir.has_original;
        }
        result.map_err(|error: anyhow::Error| Failure { reason: format!("{error:#}"), original })
    }
}

fn bitmap_format(format: ClipboardFormat) -> Result<(ImageFormat, bool)> {
    use ClipboardFormat::*;
    Ok(match format {
        Png => (ImageFormat::Png, false),
        Jpeg => (ImageFormat::Jpeg, false),
        Gif => (ImageFormat::Gif, false),
        Webp => (ImageFormat::WebP, false),
        Bmp => (ImageFormat::Bmp, true),
        Tiff => (ImageFormat::Tiff, true),
        Ico => (ImageFormat::Ico, true),
        Pnm => (ImageFormat::Pnm, true),
        Svg => bail!("A clipboard SVG is not a raster image; copy it as a file to send it"),
    })
}

fn open_image<R: BufRead + Seek + 'static>(mut reader: ImageReader<R>) -> Result<impl ImageDecoder> {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(32768);
    limits.max_image_height = Some(32768);
    limits.max_alloc = Some(DECODE_LIMIT);
    reader.limits(limits);
    let decoder = reader.into_decoder()?;
    if decoder.total_bytes() > DECODE_LIMIT {
        bail!("The decoded image is too large to prepare");
    }
    Ok(decoder)
}

fn oriented_image(mut decoder: impl ImageDecoder) -> Result<DynamicImage> {
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(image)
}

struct Preview {
    bytes: Vec<u8>,
    resized: bool,
}

fn preview_png(image: DynamicImage) -> Result<Preview> {
    // PNG preserves text edges and transparency. Measure encoded bytes, since neither
    // resolution nor a compression setting guarantees a file will fit through put.
    let color = if image.color().has_alpha() { image::ExtendedColorType::Rgba8 } else { image::ExtendedColorType::Rgb8 };
    let original = if image.color().has_alpha() {
        DynamicImage::ImageRgba8(image.into_rgba8())
    } else {
        DynamicImage::ImageRgb8(image.into_rgb8())
    };
    let (mut width, mut height) = (original.width(), original.height());
    let mut resized = false;
    loop {
        let scaled;
        let pixels = if resized {
            scaled = original.resize_exact(width, height, image::imageops::FilterType::Triangle);
            &scaled
        } else {
            &original
        };
        let mut png = BoundedPng::default();
        PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Adaptive)
            .write_image(pixels.as_bytes(), width, height, color)
            .context("couldn't encode the image preview")?;
        if png.total <= PUT_LIMIT {
            return Ok(Preview { bytes: png.prefix, resized });
        }
        if (width, height) == (1, 1) {
            bail!("The image could not be made small enough to send");
        }
        let scale = (PUT_LIMIT as f64 / png.total as f64).sqrt().clamp(0.1, 0.9);
        width = ((f64::from(width) * scale) as u32).max(1);
        height = ((f64::from(height) * scale) as u32).max(1);
        resized = true;
    }
}

#[derive(Default)]
struct BoundedPng {
    prefix: Vec<u8>,
    total: usize,
}

impl Write for BoundedPng {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let room = PUT_LIMIT - self.prefix.len();
        self.prefix.extend_from_slice(&buf[..buf.len().min(room)]);
        self.total += buf.len();
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Scratch {
    dir: PathBuf,
    preview: Option<PathBuf>,
    has_original: bool,
    keep_original: bool,
}

impl Scratch {
    fn new(home: &Path) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::path::absolute(home)?.join("clipboard-images");
        fs::create_dir_all(&root)?;
        loop {
            let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = root.join(format!("{stamp}-{}-{id}", std::process::id()));
            match private_dir(&dir) {
                Ok(()) => return Ok(Self { dir, preview: None, has_original: false, keep_original: false }),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }

    fn write(&mut self, name: &str, extension: &str, bytes: &[u8]) -> io::Result<PathBuf> {
        let path = self.dir.join(format!("{name}.{extension}"));
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        options.open(&path)?.write_all(bytes)?;
        self.has_original |= name == "original";
        Ok(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let cleanup = if !self.keep_original {
            fs::remove_dir_all(&self.dir)
        } else if let Some(preview) = &self.preview {
            fs::remove_file(preview)
        } else {
            return;
        };
        if let Err(error) = cleanup && error.kind() != io::ErrorKind::NotFound {
            tracing::warn!("couldn't remove clipboard image staging files: {error}");
        }
    }
}

#[cfg(unix)]
fn private_dir(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    fs::DirBuilder::new().mode(0o700).create(path)
}

#[cfg(windows)]
fn private_dir(path: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::{Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW, SECURITY_ATTRIBUTES};
    use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;

    // Protect the DACL from a custom App home's inherited ACL. The owner and
    // SYSTEM can read the original and the temporary preview; child files inherit this.
    let sddl: Vec<_> = "D:P(A;OICI;FA;;;OW)(A;OICI;FA;;;SY)\0".encode_utf16().collect();
    let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut descriptor = std::ptr::null_mut();
    // Windows allocates the descriptor; free it after CreateDirectoryW copies it.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), 1, &mut descriptor, std::ptr::null_mut()) == 0 {
            return Err(io::Error::last_os_error());
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let created = CreateDirectoryW(path.as_ptr(), &attributes);
        let result = if created == 0 { Err(io::Error::last_os_error()) } else { Ok(()) };
        LocalFree(descriptor);
        result
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    fn test_home() -> Scratch {
        Scratch::new(&std::env::temp_dir().join("herdr-image-paste-tests")).unwrap()
    }

    fn raster(width: u32, height: u32) -> DynamicImage {
        // A repeatable detailed image with transparency and an opaque landmark.
        let mut state = 0xdec0_1234u32;
        DynamicImage::ImageRgba8(RgbaImage::from_fn(width, height, |x, y| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            if x < width / 10 && y < height / 10 {
                Rgba([255, 0, 0, 255])
            } else {
                Rgba(state.to_le_bytes())
            }
        }))
    }

    fn encode(image: &DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, format).unwrap();
        bytes.into_inner()
    }

    fn clipboard(format: ClipboardFormat, bytes: Vec<u8>) -> Source {
        Source::Clipboard(Image { id: 1, format, bytes })
    }

    #[gpui::test]
    fn oversized_image_pastes_only_the_preview_on_the_original_stream(cx: &mut gpui::TestAppContext) {
        use super::super::{TerminalView, Uploaded};
        use gpui::AppContext;

        let (core, take_input) = crate::hc::offline_with_input();
        let terminal = cx.new(|cx| TerminalView::attach(core, "remote/t1".into(), (40, 6), cx));
        terminal.update(cx, |terminal, cx| {
            let channel = 7;
            let mut grid = terminal.grid.borrow_mut();
            grid.channel = Some(channel);
            grid.vt.write(b"\x1b[?2004h");
            drop(grid);

            let uploaded = || vec![Uploaded::Image(Ok(Sent {
                path: "/remote/preview.png".into(),
                original: Some(Original("/source/original.bmp".into())),
            }))];
            terminal.finish_sends(uploaded(), "source-host", true, cx);
            assert_eq!(take_input(), [(channel, b"\x1b[200~/remote/preview.png \x1b[201~".to_vec())]);

            terminal.finish_sends(uploaded(), "source-host", false, cx);
            assert!(take_input().is_empty(), "a stale transfer must not type into the new stream");
        });
    }

    #[test]
    fn fitting_images_are_sent_byte_for_byte_including_the_exact_limit() {
        let home = test_home();
        let image = raster(63, 39);
        let small = encode(&image, ImageFormat::Png);
        let mut at_limit = small.clone();
        // Trailing bytes are accepted by the image reader and must not be re-encoded away.
        at_limit.resize(PUT_LIMIT, 0);
        for bytes in [&small, &at_limit] {
            let from_clipboard = clipboard(ClipboardFormat::Png, bytes.clone());
            let mut staged = None;
            let sent = from_clipboard.send(&home.dir, |path| {
                assert_eq!(&fs::read(path).unwrap(), bytes);
                staged = Some(path.to_owned());
                Ok("/remote/one.png".into())
            }).unwrap();
            assert!(sent.original.is_none());
            assert!(!staged.unwrap().exists());
        }

        let file = home.dir.join("small copied.png");
        fs::write(&file, small).unwrap();
        let sent = Source::File(file.clone()).send(&home.dir, |path| {
            assert_eq!(path, file);
            Ok("/remote/two.png".into())
        }).unwrap();
        assert!(sent.original.is_none() && file.is_file());
    }

    #[test]
    fn oversized_bitmap_sends_one_bounded_readable_preview_and_keeps_its_bytes() {
        let home = test_home();
        let (width, height) = (2340, 1200);
        let image = raster(width, height);
        let large = encode(&image, ImageFormat::Bmp);
        assert!(large.len() > PUT_LIMIT);
        let mut staged = None;
        let sent = clipboard(ClipboardFormat::Bmp, large.clone()).send(&home.dir, |path| {
            staged = Some(path.to_owned());
            let bytes = fs::read(path).unwrap();
            assert!(bytes.len() <= PUT_LIMIT);
            let preview = image::load_from_memory(&bytes).unwrap().to_rgba8();
            assert!(preview.width() < width && preview.width() > width / 2);
            assert!((preview.width() * height).abs_diff(preview.height() * width) <= width + height);
            assert_eq!(preview.get_pixel(10, 10), &Rgba([255, 0, 0, 255]));
            assert!(preview.pixels().any(|pixel| pixel[3] < 255));
            Ok("/remote/preview.png".into())
        }).unwrap();
        assert_eq!(sent.path, "/remote/preview.png");
        let original = sent.original.unwrap();
        assert_eq!(fs::read(original.path()).unwrap(), large);
        assert!(!staged.unwrap().exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(fs::metadata(original.path()).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(fs::metadata(original.path().parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        }
    }

    #[test]
    fn an_oversized_copied_file_stays_in_place_even_if_put_fails() {
        let home = test_home();
        let file = home.dir.join("O'Brien screenshot.png");
        let mut bytes = encode(&raster(80, 90), ImageFormat::Png);
        bytes.resize(PUT_LIMIT + 1, 0);
        fs::write(&file, &bytes).unwrap();
        for refusal in [None, Some("peer went away")] {
            let result = Source::File(file.clone()).send(&home.dir, |path| {
                assert_ne!(path, file);
                assert!(fs::metadata(path).unwrap().len() <= PUT_LIMIT as u64);
                refusal.map_or_else(|| Ok("/remote/preview.png".into()), |reason| Err(reason.into()))
            });
            let original = match result {
                Ok(sent) => sent.original.unwrap(),
                Err(error) => {
                    assert_eq!(error.reason, refusal.unwrap());
                    error.original.unwrap()
                }
            };
            assert_eq!(original.path(), file);
            assert_eq!(fs::read(&file).unwrap(), bytes);
            assert!(original.note("viewer-pc").contains("viewer-pc"));
            assert!(original.note("viewer-pc").contains("O'Brien screenshot.png"));
        }
    }

    #[test]
    fn bad_clipboard_data_and_put_errors_leave_a_retrievable_original() {
        let home = test_home();
        let bad = b"not a bitmap".to_vec();
        let broken = clipboard(ClipboardFormat::Bmp, bad.clone())
            .send(&home.dir, |_| panic!("bad data must not be sent")).unwrap_err();
        assert_eq!(fs::read(broken.original.unwrap().path()).unwrap(), bad);

        let unsupported = vec![b'x'; PUT_LIMIT + 1];
        let error = clipboard(ClipboardFormat::Svg, unsupported.clone())
            .send(&home.dir, |_| panic!("an oversized SVG must not be sent")).unwrap_err();
        assert_eq!(fs::read(error.original.unwrap().path()).unwrap(), unsupported);

        let png = encode(&raster(16, 20), ImageFormat::Png);
        let result = clipboard(ClipboardFormat::Png, png.clone())
            .send(&home.dir, |_| Err("peer disconnected".into())).unwrap_err();
        assert_eq!(result.reason, "peer disconnected");
        assert_eq!(fs::read(result.original.unwrap().path()).unwrap(), png);
    }

    #[test]
    fn small_clipboard_tiff_and_bmp_keep_their_pixels() {
        let home = test_home();
        let original = DynamicImage::ImageRgba8(RgbaImage::from_pixel(2, 3, Rgba([12, 34, 56, 255])));
        for (format, clip) in [(ImageFormat::Bmp, ClipboardFormat::Bmp), (ImageFormat::Tiff, ClipboardFormat::Tiff)] {
            let sent = clipboard(clip, encode(&original, format)).send(&home.dir, |path| {
                assert_eq!(path.extension().unwrap(), "png");
                assert_eq!(image::open(path).unwrap().to_rgba8(), original.to_rgba8());
                Ok("/remote/bitmap.png".into())
            }).unwrap();
            assert!(sent.original.is_none());
        }
    }

    #[test]
    fn source_notes_do_not_emit_terminal_controls_or_native_paste_markers() {
        let note = Original(PathBuf::from("a b'c\x1b[201~\r\n.png")).note("viewer\tpc");
        assert!(note.contains("a b'c"));
        assert!(!note.chars().any(char::is_control));
        assert!(!note.starts_with('/') && !note.starts_with("file:"));
    }
}
