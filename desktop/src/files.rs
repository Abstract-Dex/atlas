//! One immutable input per operation. Neither Poppler nor the renderer opens a
//! model-supplied path. Only the selected page crosses the helper boundary.
use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{Mode, OFlags};
#[cfg(target_os = "linux")]
use rustix::fs::{ResolveFlags, openat2};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn stop(&self) {
        self.0.store(true, Ordering::Release);
    }
    pub fn check(&self) -> Result<()> {
        ensure!(!self.0.load(Ordering::Acquire), "Cancelled");
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct Source {
    pub root: PathBuf,
    pub relative: PathBuf,
    pub version: [u8; 32],
}

pub(crate) fn open(root: &Path, name: &Path) -> Result<File> {
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let file = entry(root, name, flags)?;
    ensure!(file.metadata()?.is_file(), "Select an ordinary file");
    Ok(file)
}

pub(crate) fn metadata(root: &Path, name: &Path) -> Result<std::fs::Metadata> {
    #[cfg(target_os = "linux")]
    let flags = OFlags::PATH;
    #[cfg(target_os = "macos")]
    let flags = OFlags::RDONLY | OFlags::NONBLOCK;
    Ok(entry(root, name, flags | OFlags::CLOEXEC)?.metadata()?)
}

fn directory(root: &Path, flags: OFlags) -> Result<File> {
    ensure!(root.is_absolute(), "Choose an absolute folder path");
    let flags = flags | OFlags::DIRECTORY;
    #[cfg(target_os = "linux")]
    let dir = openat2(
        rustix::fs::CWD,
        root,
        flags,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )?;
    #[cfg(target_os = "macos")]
    let dir = rustix::fs::open(root, flags | OFlags::NOFOLLOW_ANY, Mode::empty())?;
    Ok(dir.into())
}

fn entry(root: &Path, name: &Path, flags: OFlags) -> Result<File> {
    // Darwin's O_NOFOLLOW_ANY blocks links at every level, but permits "..".
    ensure!(
        name.is_relative()
            && !name
                .components()
                .any(|part| part == std::path::Component::ParentDir),
        "Select a file under the authorized folder"
    );
    let dir = directory(root, flags)?;
    #[cfg(target_os = "linux")]
    let file = openat2(
        dir,
        name,
        flags,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS,
    )?;
    #[cfg(target_os = "macos")]
    let file = rustix::fs::openat(dir, name, flags | OFlags::NOFOLLOW_ANY, Mode::empty())?;
    Ok(file.into())
}

fn copy(root: &Path, name: &Path, mut out: impl Write, cancel: &Cancel) -> Result<[u8; 32]> {
    let mut input = open(root, name)?;
    let mut digest = Sha256::new();
    let mut buf = [0; 65536];
    let mut size = 0;
    loop {
        cancel.check()?;
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size += n;
        ensure!(size <= 256 * 1024 * 1024, "File exceeds 256 MiB");
        digest.update(&buf[..n]);
        out.write_all(&buf[..n])?;
    }
    Ok(digest.finalize().into())
}

impl Source {
    pub fn select(root: PathBuf, path: &Path, cancel: &Cancel) -> Result<Self> {
        let relative = path
            .strip_prefix(&root)
            .context("Choose a file inside the approved folder")?
            .to_owned();
        let version = copy(&root, &relative, std::io::sink(), cancel)?;
        Ok(Self {
            root,
            relative,
            version,
        })
    }

    pub fn checked(&self, out: impl Write, cancel: &Cancel) -> Result<PathBuf> {
        let hash = copy(&self.root, &self.relative, out, cancel)?;
        ensure!(
            hash == self.version,
            "File changed. Select it again to revalidate."
        );
        Ok(self.root.join(&self.relative))
    }
}

pub fn save_new(
    root: &Path,
    name: &str,
    bytes: &[u8],
    authorize: impl Fn() -> Result<()>,
) -> Result<()> {
    ensure!(
        Path::new(name).file_name().is_some_and(|n| n == name),
        "Choose a single file name"
    );
    authorize()?;
    let dir = directory(root, OFlags::RDONLY | OFlags::CLOEXEC)?;
    #[cfg(target_os = "linux")]
    let mut out = File::from(openat2(
        &dir,
        ".",
        OFlags::WRONLY | OFlags::TMPFILE | OFlags::CLOEXEC,
        Mode::from_bits_truncate(0o600),
        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS,
    )?);
    #[cfg(target_os = "macos")]
    let mut out = tempfile::tempfile()?;
    out.write_all(bytes)?;
    out.sync_all()?;
    authorize()?;
    // Publish from the open descriptor, never a replaceable staging name.
    #[cfg(target_os = "linux")]
    rustix::fs::linkat(
        rustix::fs::CWD,
        format!("/proc/self/fd/{}", std::os::fd::AsRawFd::as_raw_fd(&out)),
        &dir,
        name,
        rustix::fs::AtFlags::SYMLINK_FOLLOW,
    )
    .context("Cannot create output. Check for an existing file.")?;
    #[cfg(target_os = "macos")]
    rustix::fs::fclonefileat(&out, &dir, name, rustix::fs::CloneFlags::NOFOLLOW)
        .context("Choose a new filename on the same APFS volume as the temporary directory")?;
    dir.sync_all()?;
    Ok(())
}

pub struct Line {
    pub text: String,
    pub bounds: [f32; 4],
}

pub fn entries(root: &Path, sub: &Path, limit: usize) -> Result<Vec<PathBuf>> {
    let names = raw_entries(root, sub, limit)?;
    ensure!(
        names.iter().all(|name| name.to_str().is_some()),
        "Invalid UTF-8 filename"
    );
    Ok(names)
}

pub fn raw_entries(root: &Path, sub: &Path, limit: usize) -> Result<Vec<PathBuf>> {
    use std::os::unix::ffi::OsStrExt;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let dir = entry(root, sub, flags)?;
    let mut names = Vec::new();
    for entry in rustix::fs::Dir::new(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_bytes();
        if matches!(name, b"." | b"..") {
            continue;
        }
        ensure!(names.len() < limit, "Too many files to verify");
        names.push(sub.join(std::ffi::OsStr::from_bytes(name)));
    }
    names.sort();
    Ok(names)
}

pub fn text(root: &Path, path: &Path, cancel: &Cancel) -> Result<(Source, String)> {
    cancel.check()?;
    let mut buffer = Vec::new();
    open(root, path)?.take(65537).read_to_end(&mut buffer)?;
    ensure!(buffer.len() <= 65536, "Text file exceeds 64 KiB");
    let source = Source {
        root: root.to_owned(),
        relative: path.to_owned(),
        version: Sha256::digest(&buffer).into(),
    };
    Ok((source, String::from_utf8(buffer)?))
}

pub struct Page {
    pub count: u32,
    pub lines: Vec<Line>,
    pub pixels: image::RgbaImage,
    pub highlighted: Option<usize>,
}

// Poll the short-lived process so a closed sidebar can stop even a slow parse.
// Redirect output to an anonymous file to avoid pipe backpressure.
pub(crate) fn helper(cmd: &mut Command, cancel: &Cancel) -> Result<Vec<u8>> {
    use std::io::Seek;
    cancel.check()?;
    let mut output = tempfile::tempfile()?;
    let start = Instant::now();
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(output.try_clone()?)
        .stderr(Stdio::null())
        .spawn()
        .context(if cfg!(target_os = "macos") {
            "For PDF support, install Poppler with brew install poppler"
        } else {
            "Install poppler-utils for PDF support"
        })?;
    loop {
        if cancel.check().is_err()
            || start.elapsed() > Duration::from_secs(20)
            || output.metadata()?.len() > 16 * 1024 * 1024
        {
            let _ = child.kill();
            let _ = child.wait();
            bail!("PDF operation cancelled or limit reached");
        }
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "Cannot read this PDF or page");
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    output.rewind()?;
    let mut data = Vec::new();
    output.take(16 * 1024 * 1024 + 1).read_to_end(&mut data)?;
    ensure!(data.len() <= 16 * 1024 * 1024, "PDF page too complex");
    Ok(data)
}

pub(crate) fn poppler(tool: &str) -> Command {
    // Finder launches apps without Homebrew's bin directory on PATH.
    #[cfg(target_os = "macos")]
    {
        let binary = Path::new("/opt/homebrew/bin").join(tool);
        if binary.is_file() {
            return Command::new(binary);
        }
    }
    Command::new(tool)
}

fn layout(bytes: &[u8], rotated: bool) -> Result<Vec<Line>> {
    let xml = std::str::from_utf8(bytes)?;
    let tree =
        roxmltree::Document::parse(&xml[xml.find("<html").context("Missing PDF layout")?..])?;
    let page = tree
        .descendants()
        .find(|n| n.tag_name().name() == "page")
        .context("No such page")?;
    let value = |n: roxmltree::Node, key: &str| -> Result<f32> {
        let v = n
            .attribute(key)
            .context("Missing coordinate")?
            .parse::<f32>()?;
        ensure!(v.is_finite(), "Invalid coordinate");
        Ok(v)
    };
    let w = value(page, "width")?;
    let h = value(page, "height")?;
    // pdftotext rotates the coordinates, but reports media box dimensions.
    let (w, h) = if rotated { (h, w) } else { (w, h) };
    ensure!(w > 0. && h > 0., "Invalid page dimensions");
    page.descendants()
        .filter(|n| n.tag_name().name() == "line")
        .map(|line| {
            let text = line
                .children()
                .filter(|n| n.tag_name().name() == "word")
                .filter_map(|n| n.text())
                .collect::<Vec<_>>()
                .join(" ");
            let bounds = [
                value(line, "xMin")? / w,
                value(line, "yMin")? / h,
                value(line, "xMax")? / w,
                value(line, "yMax")? / h,
            ]
            .map(|v| v.clamp(0., 1.));
            Ok(Line { text, bounds })
        })
        .collect()
}

pub fn page(source: &Source, number: u32, query: &str, cancel: &Cancel) -> Result<Page> {
    page_at(source, number, query, None, cancel)
}

pub fn page_at(
    source: &Source,
    number: u32,
    query: &str,
    cited: Option<usize>,
    cancel: &Cancel,
) -> Result<Page> {
    ensure!(number > 0, "Pages start at 1");
    let snapshot = tempfile::NamedTempFile::new()?;
    source.checked(snapshot.as_file(), cancel)?;
    let n = number.to_string();
    let info = helper(
        poppler("pdfinfo")
            .args(["-f", &n, "-l", &n])
            .arg(snapshot.path()),
        cancel,
    )?;
    let info = String::from_utf8_lossy(&info);
    let count = info
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix("Pages:"))
        .context("Missing page count")?
        .trim()
        .parse::<u32>()?;
    ensure!(number <= count, "No such page");
    let angle = info
        .lines()
        .rev()
        .find_map(|line| line.split_once(" rot:").map(|(_, v)| v.trim()))
        .context("Missing page rotation")?
        .parse::<i32>()?;
    let text = helper(
        poppler("pdftotext")
            .args(["-bbox-layout", "-f", &n, "-l", &n])
            .arg(snapshot.path())
            .arg("-"),
        cancel,
    )?;
    let lines = layout(&text, angle.rem_euclid(180) == 90)?;
    let png = helper(
        poppler("pdftocairo")
            .args([
                "-png",
                "-singlefile",
                "-scale-to",
                "1200",
                "-f",
                &n,
                "-l",
                &n,
            ])
            .arg(snapshot.path())
            .arg("-"),
        cancel,
    )?;
    let mut pixels =
        image::load_from_memory_with_format(&png, image::ImageFormat::Png)?.into_rgba8();
    let needle = query.trim().to_lowercase();
    ensure!(
        cited.is_none_or(|index| index < lines.len()),
        "Cited line unavailable"
    );
    let highlighted = cited.or_else(|| {
        lines
            .iter()
            .position(|l| !needle.is_empty() && l.text.to_lowercase().contains(&needle))
    });
    if let Some(index) = highlighted {
        let [x, y, right, bottom] = lines[index].bounds;
        let w = pixels.width() as f32;
        let h = pixels.height() as f32;
        for row in (y * h) as u32..(bottom * h) as u32 {
            for col in (x * w) as u32..(right * w) as u32 {
                let p = pixels.get_pixel_mut(col, row);
                p[2] /= 3;
            }
        }
    }
    cancel.check()?;
    Ok(Page {
        count,
        lines,
        pixels,
        highlighted,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn landscape_coordinates_use_the_displayed_axes() -> Result<()> {
        let xml = br#"<html><page width="600" height="800"><line xMin="600" yMin="60" xMax="800" yMax="120"/></page></html>"#;
        assert_eq!(layout(xml, true)?[0].bounds, [0.75, 0.1, 1., 0.2]);
        Ok(())
    }
    #[test]
    fn reject_escape_replacement_and_cancellation() -> Result<()> {
        let dir = crate::test_dir()?;
        let path = dir.path().join("original");
        std::fs::write(&path, b"a")?;
        let cancel = Cancel::default();
        let file = Source::select(dir.path().into(), &path, &cancel)?;
        std::fs::write(&path, b"b")?;
        assert!(file.checked(std::io::sink(), &cancel).is_err());
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&path, &link)?;
        assert!(Source::select(dir.path().into(), &link, &cancel).is_err());
        assert!(open(dir.path(), Path::new("../original")).is_err());
        cancel.stop();
        assert!(Source::select(dir.path().into(), &path, &cancel).is_err());
        Ok(())
    }
    #[test]
    fn intermediate_links_and_parent_traversal_are_rejected() -> Result<()> {
        let temp = crate::test_dir()?;
        let root = temp.path().join("approved");
        std::fs::create_dir(&root)?;
        std::fs::write(temp.path().join("private.txt"), b"private")?;
        std::os::unix::fs::symlink(temp.path(), root.join("link"))?;
        for outside in ["../private.txt", "link/private.txt"] {
            assert!(open(&root, Path::new(outside)).is_err());
            assert!(metadata(&root, Path::new(outside)).is_err());
        }
        assert!(raw_entries(&root, Path::new("link"), 16).is_err());
        assert!(save_new(&root.join("link"), "export", b"data", || Ok(())).is_err());
        Ok(())
    }

    #[test]
    fn export_rejects_dangling_destination_symlink() -> Result<()> {
        let temp = crate::test_dir()?;
        let root = temp.path().join("approved");
        std::fs::create_dir(&root)?;
        let outside = temp.path().join("outside.csv");
        let output = root.join("claim.csv");
        std::os::unix::fs::symlink(&outside, &output)?;
        assert!(save_new(&root, "claim.csv", b"data", || Ok(())).is_err());
        assert!(!outside.exists());
        assert_eq!(std::fs::read_link(output)?, outside);
        Ok(())
    }

    #[test]
    fn exports_require_final_approval_and_never_replace() -> Result<()> {
        let temp = crate::test_dir()?;
        let root = temp.path();
        let cancel = Cancel::default();
        let revoked = save_new(root, "copy", b"secret", || {
            cancel.check()?;
            cancel.stop();
            Ok(())
        });
        assert!(revoked.is_err());
        assert!(!root.join("copy").exists());
        save_new(root, "copy", b"first", || Ok(()))?;
        assert!(save_new(root, "copy", b"second", || Ok(())).is_err());
        assert_eq!(std::fs::read(root.join("copy"))?, b"first");
        Ok(())
    }

    #[test]
    fn sample_pdf_has_highlight_at_actual_text() -> Result<()> {
        let dir = crate::test_dir()?;
        let path = dir.path().join("sample.pdf");
        std::fs::write(&path, include_bytes!("../../tests/fixtures/sample.pdf"))?;
        let cancel = Cancel::default();
        let file = Source::select(dir.path().into(), &path, &cancel)?;
        let preview = page(&file, 1, "eastern plots", &cancel)?;
        assert_eq!(preview.count, 2);
        assert_eq!(
            page_at(&file, 1, "e", Some(1), &cancel)?.highlighted,
            Some(1)
        );
        let line = &preview.lines[preview.highlighted.unwrap()];
        assert!(line.text.contains("eastern plots"));
        assert!(preview.pixels.pixels().any(|p| p[0] > 200 && p[2] < 100));
        assert!(page(&file, 3, "", &cancel).is_err());
        Ok(())
    }
}
