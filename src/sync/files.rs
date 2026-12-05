//! Local-file questions: which files belong to sync, what they hash to, and
//! whether now is a good time to upload them.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use sha1::{Digest, Sha1};

use crate::config::WatchFolder;

/// What Immich accepts. Anything else in a watched folder is left alone.
pub const IMAGE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "jpe", "png", "gif", "webp", "avif", "heic", "heif", "hif", "tif", "tiff", "bmp", "jxl", "jp2",
    "svg", "psd", "insp", "dng", "arw", "cr2", "cr3", "crw", "nef", "nrw", "orf", "raf", "rw2", "pef", "srw", "x3f",
    "3fr", "erf", "kdc", "mrw", "rwl", "sr2", "srf", "iiq", "cap", "fff", "k25", "dcr", "raw", "ori",
];
pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "mov", "m4v", "avi", "mkv", "webm", "3gp", "3gpp", "mts", "m2ts", "mpg", "mpeg", "mp2t", "wmv", "flv",
    "mxf", "vob", "ts", "insv",
];

pub fn extension(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

pub fn is_media(path: &Path) -> bool {
    let ext = extension(path);
    IMAGE_EXTENSIONS.contains(&ext.as_str()) || VIDEO_EXTENSIONS.contains(&ext.as_str())
}

pub fn mime_for(path: &Path) -> &'static str {
    match extension(path).as_str() {
        "jpg" | "jpeg" | "jpe" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "heic" | "hif" => "image/heic",
        "heif" => "image/heif",
        "tif" | "tiff" => "image/tiff",
        "bmp" => "image/bmp",
        "jxl" => "image/jxl",
        "svg" => "image/svg+xml",
        "mp4" | "m4v" | "insv" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "3gp" | "3gpp" => "video/3gpp",
        "mts" | "m2ts" | "ts" | "mp2t" => "video/mp2t",
        "mpg" | "mpeg" => "video/mpeg",
        "wmv" => "video/x-ms-wmv",
        "flv" => "video/x-flv",
        _ => "application/octet-stream",
    }
}

/// Why a file is not synced, or None when it should be.
pub fn rejection(folder: &WatchFolder, path: &Path, size: u64) -> Option<&'static str> {
    let root = Path::new(&folder.path);
    let Ok(relative) = path.strip_prefix(root) else {
        return Some("outside the folder");
    };
    if folder.ignore_hidden
        && relative.components().any(|c| c.as_os_str().to_str().map(|s| s.starts_with('.')).unwrap_or(false))
    {
        return Some("hidden");
    }
    if !is_media(path) {
        return Some("not a photo or video");
    }
    if !folder.extensions.is_empty() && !folder.extensions.contains(&extension(path)) {
        return Some("type not selected for this folder");
    }
    if folder.max_file_size_mb > 0 && size > folder.max_file_size_mb * 1024 * 1024 {
        return Some("larger than this folder's limit");
    }
    None
}

/// Temporary files editors and cameras leave while writing.
pub fn is_partial(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.ends_with(".part")
        || name.ends_with(".crdownload")
        || name.ends_with(".tmp")
        || name.ends_with('~')
        || name.starts_with(".~")
        || name.starts_with(".goutputstream")
}

pub fn mtime_secs(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Open a file of a watched folder to read, walking down from `root` one
/// directory at a time and refusing a symlink at every step, not only the
/// last. A path that merely starts with the folder is not enough: someone
/// writing to a shared folder can swap a parent directory for a link to a
/// private one after the file was queued, and the same name would then be
/// read from outside the folder. `root` itself is followed, because the
/// owner chose it. Opening without blocking means a FIFO cannot stall sync.
pub fn open_beneath(root: &Path, path: &Path) -> std::io::Result<std::fs::File> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Component;

    let outside = || std::io::Error::other("outside the folder");
    let relative = path.strip_prefix(root).map_err(|_| outside())?;
    let mut parts: Vec<&std::ffi::OsStr> = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => parts.push(part),
            _ => return Err(outside()),
        }
    }
    let Some((name, dirs)) = parts.split_last() else {
        return Err(outside());
    };
    let open_at = |dir: Option<&OwnedFd>, name: &std::ffi::OsStr, flags: libc::c_int| -> std::io::Result<OwnedFd> {
        let name = CString::new(name.as_bytes()).map_err(|_| outside())?;
        let at = dir.map(|d| d.as_raw_fd()).unwrap_or(libc::AT_FDCWD);
        // SAFETY: a valid NUL-terminated name and a directory fd we own.
        let fd = unsafe { libc::openat(at, name.as_ptr(), flags | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: openat just returned this fd and nothing else holds it.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    };
    let mut dir = open_at(None, root.as_os_str(), libc::O_RDONLY | libc::O_DIRECTORY)?;
    for part in dirs {
        dir = open_at(Some(&dir), part, libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW)?;
    }
    let file = std::fs::File::from(open_at(Some(&dir), name, libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK)?);
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    Ok(file)
}

/// Open a file to upload or hash: beneath its watched folder when it has
/// one. A file the person picked was resolved to its real path when it was
/// queued, so it is walked from `/` with no link allowed anywhere: a parent
/// swapped for a link while it waited cannot redirect it either.
pub fn open_source(root: Option<&Path>, path: &Path) -> std::io::Result<std::fs::File> {
    open_beneath(root.unwrap_or(Path::new("/")), path)
}

/// Size and times of a file to upload, read from the file `open_source`
/// reaches, never from whatever a swapped parent now points to.
pub fn source_metadata(root: Option<&Path>, path: &Path) -> std::io::Result<std::fs::Metadata> {
    open_source(root, path)?.metadata()
}

/// Whether `path` itself is a regular file (a symlink is not).
pub fn is_regular(path: &Path) -> bool {
    std::fs::symlink_metadata(path).map(|m| m.is_file()).unwrap_or(false)
}

/// SHA-1, the hash Immich uses to recognise a file it already has. `root`
/// is the watched folder the file belongs to, if any (see `open_source`).
pub fn sha1_hex(root: Option<&Path>, path: &Path) -> std::io::Result<String> {
    sha1_of(&mut open_source(root, path)?)
}

/// SHA-1 of an open file, from where it stands to its end.
pub fn sha1_of(file: &mut std::fs::File) -> std::io::Result<String> {
    let mut hasher = Sha1::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Immich reports checksums as base64; the index keeps hex.
pub fn base64_to_hex(text: &str) -> Option<String> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut buffer = 0u32;
    let mut bits = 0;
    let mut out = Vec::new();
    for byte in text.bytes() {
        if byte == b'=' {
            break;
        }
        let value = TABLE.iter().position(|&c| c == byte)? as u32;
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Some(hex::encode(out))
}

/// The XMP sidecar next to a photo, under either naming convention.
pub fn sidecar_for(path: &Path) -> Option<PathBuf> {
    let mut with_ext = path.as_os_str().to_owned();
    with_ext.push(".xmp");
    let first = PathBuf::from(with_ext);
    if is_regular(&first) {
        return Some(first);
    }
    let second = path.with_extension("xmp");
    is_regular(&second).then_some(second)
}

/// A file name Immich gave us, made safe to write into a folder.
pub fn safe_file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .map(|c| if c.is_control() || c == '/' || c == '\\' { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.').to_string();
    if cleaned.is_empty() {
        return "photo".to_string();
    }
    // A file name holds 255 bytes, and a download adds a suffix of its own
    // while it is written: 180 bytes at most, cut between characters, with
    // the extension kept.
    const MAX: usize = 180;
    if cleaned.len() <= MAX {
        return cleaned;
    }
    let ext = cleaned.rsplit_once('.').map(|(_, e)| e).filter(|e| !e.is_empty() && e.len() <= 10 && e.is_ascii());
    let room = MAX - ext.map_or(0, |e| e.len() + 1);
    let mut end = room;
    while !cleaned.is_char_boundary(end) {
        end -= 1;
    }
    match ext {
        Some(ext) => format!("{}.{ext}", &cleaned[..end]),
        None => cleaned[..end].to_string(),
    }
}

/// A folder Omamich has to make, open only to the user: it fills with
/// photos (or a diagnostics bundle naming them). One that is already there,
/// chosen and perhaps shared on purpose, is left as it is.
pub fn make_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    if dir.try_exists()? {
        return Ok(());
    }
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        other => other,
    }
}

/// `name.jpg`, then `name (1).jpg`, … — the first that does not exist yet.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let path = Path::new(name);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("photo");
    let ext = path.extension().and_then(|s| s.to_str());
    for n in 1..10_000 {
        let next = match ext {
            Some(ext) => format!("{stem} ({n}).{ext}"),
            None => format!("{stem} ({n})"),
        };
        let candidate = dir.join(next);
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem}-{}", crate::config::new_id()))
}

/// Free space for an ordinary user on the filesystem holding `path` (or its
/// nearest existing parent).
pub fn free_space(path: &Path) -> Option<u64> {
    let mut probe = path.to_path_buf();
    while !probe.exists() {
        probe = probe.parent()?.to_path_buf();
    }
    let c = std::ffi::CString::new(probe.as_os_str().as_encoded_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    if stat.f_blocks == 0 {
        // A filesystem that does not say (some FUSE mounts): unknown, not full.
        return None;
    }
    Some(stat.f_bavail as u64 * stat.f_frsize as u64)
}

/// Remove partial downloads a stopped backend left in `dir`: regular files
/// with the name `remote::download` gives its temporary file, untouched for
/// an hour. One still being written is younger than that.
pub fn clear_stale_parts(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(stem) = name.strip_suffix(".omamich-part") else { continue };
        let nonce = stem.rsplit('.').next().unwrap_or("");
        if !name.starts_with('.') || nonce.len() != 16 || !nonce.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else { continue };
        let old = meta.modified().ok().and_then(|m| m.elapsed().ok()).is_some_and(|age| age.as_secs() > 3600);
        if meta.is_file() && old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// A rename that never replaces what is at `to`, and nothing else.
fn rename_only_noreplace(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput));
    let (src, dst) = (c(from)?, c(to)?);
    if unsafe { libc::renameat2(libc::AT_FDCWD, src.as_ptr(), libc::AT_FDCWD, dst.as_ptr(), libc::RENAME_NOREPLACE) } == 0 {
        return Ok(());
    }
    Err(std::io::Error::last_os_error())
}

/// The file's bytes into a new file at `to`, made only if nothing is there
/// (a link included), then the original goes. A copy that fails takes back
/// only the file it made itself. With `want`, only that very file is copied;
/// and the name is unlinked only while it still leads to the file copied.
fn move_by_copy(from: &Path, to: &Path, want: Option<&Seen>) -> std::io::Result<()> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    // Never a link, and never waiting on a pipe put under the name.
    let mut source = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(from)?;
    let opened = source.metadata()?;
    let copying = Seen::of(&opened);
    if !opened.is_file() || want.is_some_and(|w| *w != copying) {
        return Err(changed());
    }
    let mut target = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(to)?;
    let made = target.metadata().map(|m| (m.dev(), m.ino()));
    // The copy keeps the file's permissions (it is made private first, and
    // opened up only once it is whole), and is the only one left at the end:
    // if the original cannot be removed, the copy goes instead.
    // The original goes only if it is still the file that was opened, under
    // its name, and as long and as old as when the copy began: one written
    // to meanwhile stays, and the copy of it is taken back.
    let copied = std::io::copy(&mut source, &mut target)
        .and_then(|n| source.metadata().map(|m| (n, m)))
        .and_then(|(n, m)| if n == copying.len && Seen::of(&m) == copying { Ok(m) } else { Err(changed()) })
        .and_then(|m| target.set_permissions(std::fs::Permissions::from_mode(m.mode() & 0o777)))
        .and_then(|_| target.sync_all())
        .and_then(|_| match std::fs::symlink_metadata(from) {
            Ok(now) if Seen::of(&now) == copying => std::fs::remove_file(from),
            Ok(_) => Err(changed()),
            Err(err) => Err(err),
        });
    if let Err(err) = copied {
        let still_ours = matches!((&made, std::fs::symlink_metadata(to)), (Ok(id), Ok(now)) if (now.dev(), now.ino()) == *id);
        if still_ours {
            let _ = std::fs::remove_file(to);
        }
        return Err(err);
    }
    Ok(())
}

/// Move `from` to `to` without ever replacing what is at `to`: one step
/// where the filesystem has it, a hard link (refused when the name is
/// taken) where it does not, and a copy into a file made exclusively where
/// there are no links either or the two are on different drives.
pub fn move_noreplace(from: &Path, to: &Path) -> std::io::Result<()> {
    match rename_only_noreplace(from, to) {
        Ok(()) => Ok(()),
        Err(err) if matches!(err.raw_os_error(), Some(libc::EINVAL) | Some(libc::ENOSYS)) => match std::fs::hard_link(from, to) {
            Ok(()) => {
                let _ = std::fs::remove_file(from);
                Ok(())
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Err(err),
            Err(_) => move_by_copy(from, to, None),
        },
        Err(err) if err.raw_os_error() == Some(libc::EXDEV) => move_by_copy(from, to, None),
        Err(err) => Err(err),
    }
}

/// A file as it was when it was looked at: which file, how long, changed when.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Seen {
    device: u64,
    inode: u64,
    pub len: u64,
    pub mtime: i64,
}

impl Seen {
    pub fn of(meta: &std::fs::Metadata) -> Seen {
        use std::os::unix::fs::MetadataExt;
        Seen { device: meta.dev(), inode: meta.ino(), len: meta.len(), mtime: mtime_secs(meta) }
    }
}

fn changed() -> std::io::Error {
    std::io::Error::other("the file changed while it was being moved, so it was left")
}

/// `move_noreplace`, for the one file `want` describes. What the name leads
/// to by the time of the move may be another file, or the same one written
/// to since: the move is checked by what arrived, and a file that is not the
/// one meant goes back where it was.
fn move_seen_noreplace(from: &Path, to: &Path, want: &Seen) -> std::io::Result<()> {
    let arrived = |at: &Path| std::fs::symlink_metadata(at).is_ok_and(|m| m.is_file() && Seen::of(&m) == *want);
    match rename_only_noreplace(from, to) {
        Ok(()) => {
            if arrived(to) {
                return Ok(());
            }
            // Back under its name, unless something took the name meanwhile:
            // then it stays where it is, which is at least not lost.
            match rename_only_noreplace(to, from) {
                Ok(()) => Err(changed()),
                Err(_) => Err(std::io::Error::other(format!("the file changed while it was being moved; it is now at {}", to.display()))),
            }
        }
        Err(err) if matches!(err.raw_os_error(), Some(libc::EINVAL) | Some(libc::ENOSYS)) => match std::fs::hard_link(from, to) {
            // The old name goes only while it still leads to that file. If
            // it does not (something else has the name now) or cannot be
            // removed, the new name is taken back and nothing is in the trash.
            Ok(()) if arrived(to) && arrived(from) => match std::fs::remove_file(from) {
                Ok(()) => Ok(()),
                Err(err) => {
                    let _ = std::fs::remove_file(to);
                    Err(err)
                }
            },
            Ok(()) => {
                let _ = std::fs::remove_file(to);
                Err(changed())
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Err(err),
            Err(_) => move_by_copy(from, to, Some(want)),
        },
        Err(err) if err.raw_os_error() == Some(libc::EXDEV) => move_by_copy(from, to, Some(want)),
        Err(err) => Err(err),
    }
}

/// Give a finished file its name in `dir`: `name`, or `name (1)`, … — the
/// first that is free at the moment the file takes it. Looking for a free
/// name and taking it are one step here, so a file that appears under a
/// name meanwhile (somebody's, or another download's) is never replaced;
/// the next name is tried instead. Returns the name the file got.
pub fn publish_unique(from: &Path, dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    let path = Path::new(name);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("photo");
    let ext = path.extension().and_then(|s| s.to_str());
    for n in 0..10_000 {
        let candidate = dir.join(match (n, ext) {
            (0, _) => name.to_string(),
            (n, Some(ext)) => format!("{stem} ({n}).{ext}"),
            (n, None) => format!("{stem} ({n})"),
        });
        match move_noreplace(from, &candidate) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::other("too many files of that name"))
}

/// Move a file to the desktop trash rather than deleting it, so a mirrored
/// deletion can always be undone from the file manager. Only the file `seen`
/// describes is moved: another one found under the name is left there.
pub fn move_to_trash(path: &Path, seen: &Seen) -> std::io::Result<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| crate::paths::home().join(".local/share"))
        .join("Trash");
    trash_into(&base, path, seen)
}

fn trash_into(base: &Path, path: &Path, seen: &Seen) -> std::io::Result<PathBuf> {
    let files = base.join("files");
    let info = base.join("info");
    // The trash is the user's alone (the spec asks for 0700): the names in it,
    // and the paths in its .trashinfo files, say what was there.
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&files)?;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&info)?;
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("photo").to_string();
    let absolute = std::fs::canonicalize(path)?;
    const PATH_SET: &percent_encoding::AsciiSet =
        &percent_encoding::NON_ALPHANUMERIC.remove(b'/').remove(b'-').remove(b'_').remove(b'.').remove(b'~');
    let encoded = percent_encoding::utf8_percent_encode(&absolute.to_string_lossy(), PATH_SET).to_string();
    let stamp = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S");
    let stem = Path::new(&name).file_stem().and_then(|s| s.to_str()).unwrap_or("photo").to_string();
    let ext = Path::new(&name).extension().and_then(|s| s.to_str()).map(str::to_string);
    // A name in the trash is taken by making its .trashinfo, which succeeds
    // only if there is none, and then moving the file in without replacing.
    // A name somebody else holds at either step (an info file left behind
    // included) is passed over for the next; an info file made here is taken
    // back whenever the move does not happen.
    for n in 0..10_000 {
        let target_name = match (n, &ext) {
            (0, _) => name.clone(),
            (n, Some(ext)) => format!("{stem} ({n}).{ext}"),
            (n, None) => format!("{stem} ({n})"),
        };
        let target = files.join(&target_name);
        let info_file = info.join(format!("{target_name}.trashinfo"));
        if !matches!(target.try_exists(), Ok(false)) {
            continue;
        }
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&info_file) {
                Ok(f) => f,
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            };
            if let Err(err) = f.write_all(format!("[Trash Info]\nPath={encoded}\nDeletionDate={stamp}\n").as_bytes()) {
                let _ = std::fs::remove_file(&info_file);
                return Err(err);
            }
        }
        match move_seen_noreplace(path, &target, seen) {
            Ok(()) => return Ok(target),
            Err(err) => {
                // Unless the file ended up in the trash after all.
                if !matches!(target.try_exists(), Ok(false)) && err.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(err);
                }
                let _ = std::fs::remove_file(&info_file);
                if err.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(err);
                }
            }
        }
    }
    Err(std::io::Error::other("the trash holds too many files of that name"))
}

/// NetworkManager's view of the active connection.
pub fn is_metered() -> bool {
    // Never waited on for long: a NetworkManager that hangs must not stop
    // the loop that asks.
    let Ok(output) = std::process::Command::new("timeout")
        .args(["5", "nmcli", "-t", "-f", "GENERAL.METERED", "dev", "show"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
    else {
        return false;
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(|l| l.trim_start_matches("GENERAL.METERED:").starts_with("yes"))
}

pub fn on_battery() -> bool {
    let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") else {
        return false;
    };
    let mut has_battery = false;
    for entry in entries.flatten() {
        let dir = entry.path();
        let kind = std::fs::read_to_string(dir.join("type")).unwrap_or_default();
        match kind.trim() {
            "Mains" | "USB" => {
                if std::fs::read_to_string(dir.join("online")).unwrap_or_default().trim() == "1" {
                    return false;
                }
            }
            "Battery" => {
                let status = std::fs::read_to_string(dir.join("status")).unwrap_or_default();
                if status.trim() == "Discharging" {
                    has_battery = true;
                }
            }
            _ => {}
        }
    }
    has_battery
}

/// Inside "HH:MM"–"HH:MM", wrapping past midnight.
pub fn in_quiet_hours(start: &str, end: &str, now_minutes: u32) -> bool {
    let parse = |s: &str| -> Option<u32> {
        let (h, m) = s.split_once(':')?;
        Some(h.parse::<u32>().ok()? * 60 + m.parse::<u32>().ok()?)
    };
    let (Some(s), Some(e)) = (parse(start), parse(end)) else {
        return false;
    };
    if s == e {
        return false;
    }
    if s < e { now_minutes >= s && now_minutes < e } else { now_minutes >= s || now_minutes < e }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(path: &Path) -> Seen {
        Seen::of(&std::fs::symlink_metadata(path).unwrap())
    }

    #[test]
    fn only_the_file_that_was_looked_at_goes_to_the_trash() {
        let dir = tempfile::tempdir().unwrap();
        let trash = dir.path().join("Trash");
        let photo = dir.path().join("a.jpg");
        std::fs::write(&photo, b"downloaded").unwrap();
        let looked = seen(&photo);
        // Another file takes the name before the move: same size, same second.
        std::fs::rename(&photo, dir.path().join("aside")).unwrap();
        std::fs::write(&photo, b"mine now!!").unwrap();
        assert!(trash_into(&trash, &photo, &looked).is_err());
        assert_eq!(std::fs::read(&photo).unwrap(), b"mine now!!");
        assert_eq!(std::fs::read_dir(trash.join("files")).unwrap().count(), 0);
        assert_eq!(std::fs::read_dir(trash.join("info")).unwrap().count(), 0);
        // Written to since it was looked at: longer now.
        let looked = seen(&photo);
        std::fs::write(&photo, b"mine now, and longer").unwrap();
        assert!(trash_into(&trash, &photo, &looked).is_err());
        assert_eq!(std::fs::read(&photo).unwrap(), b"mine now, and longer");
        assert_eq!(std::fs::read_dir(trash.join("files")).unwrap().count(), 0);
        // A file written to while it is copied (same file, longer at the
        // end) stays, and no copy of it is left.
        let grows = dir.path().join("grows.jpg");
        std::fs::write(&grows, b"as it was").unwrap();
        let mut stale = seen(&grows);
        stale.len -= 1;
        assert!(move_by_copy(&grows, &dir.path().join("copy.jpg"), None).is_ok());
        std::fs::write(&grows, b"as it was").unwrap();
        assert!(move_by_copy(&grows, &dir.path().join("copy2.jpg"), Some(&stale)).is_err());
        assert!(grows.exists() && !dir.path().join("copy2.jpg").exists());
        // The copying move (another drive) takes only that file too.
        let looked = seen(&dir.path().join("aside"));
        assert!(move_by_copy(&photo, &dir.path().join("b.jpg"), Some(&looked)).is_err());
        assert!(photo.exists() && !dir.path().join("b.jpg").exists());
        // Unchanged, it goes.
        let moved = trash_into(&trash, &photo, &seen(&photo)).unwrap();
        assert!(!photo.exists() && moved.exists());
    }

    #[test]
    fn symlinks_are_never_read_as_photos() {
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("id_ed25519");
        std::fs::write(&secret, b"private key").unwrap();
        let link = dir.path().join("leak.jpg");
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        assert!(open_source(None, &link).is_err() && sha1_hex(None, &link).is_err());
        assert!(!is_regular(&link) && is_regular(&secret));
        std::os::unix::fs::symlink(&secret, dir.path().join("photo.jpg.xmp")).unwrap();
        assert_eq!(sidecar_for(&dir.path().join("photo.jpg")), None);
    }

    #[test]
    fn a_parent_swapped_for_a_symlink_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("watched");
        let private = dir.path().join("private");
        std::fs::create_dir_all(root.join("drop")).unwrap();
        std::fs::create_dir_all(&private).unwrap();
        std::fs::write(root.join("drop/x.jpg"), b"shared").unwrap();
        std::fs::write(private.join("x.jpg"), b"private").unwrap();
        let path = root.join("drop/x.jpg");
        assert!(open_beneath(&root, &path).is_ok());

        // The path still starts with the folder, but drop/ now leads outside.
        std::fs::rename(root.join("drop"), dir.path().join("moved")).unwrap();
        std::os::unix::fs::symlink(&private, root.join("drop")).unwrap();
        assert!(std::fs::File::open(&path).is_ok(), "a plain open follows the parent link");
        assert!(open_beneath(&root, &path).is_err());
        assert!(sha1_hex(Some(&root), &path).is_err());
        assert!(open_source(Some(&root), &path).is_err());
        assert!(source_metadata(Some(&root), &path).is_err());

        // A hand-picked file is queued by its real path and opened from `/`
        // with no link allowed, so the same swap cannot redirect it either.
        let real = std::fs::canonicalize(dir.path().join("moved/x.jpg")).unwrap();
        assert!(open_source(None, &real).is_ok());
        assert!(open_source(None, &path).is_err());
    }

    #[test]
    fn open_beneath_stays_inside_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("watched");
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::write(root.join("a/b/photo.jpg"), b"ok").unwrap();
        std::fs::write(dir.path().join("outside.jpg"), b"no").unwrap();
        assert!(open_beneath(&root, &root.join("a/b/photo.jpg")).is_ok());
        assert!(open_beneath(&root, &root.join("a/../../outside.jpg")).is_err());
        assert!(open_beneath(&root, &dir.path().join("outside.jpg")).is_err());
        assert!(open_beneath(&root, &root).is_err());
        assert!(open_beneath(&root, &root.join("a")).is_err(), "a directory is not a photo");

        // The folder the person chose may itself be reached through a link.
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        assert!(open_beneath(&alias, &alias.join("a/b/photo.jpg")).is_ok());

        // A FIFO named like a photo is refused instead of blocking the open.
        let fifo = root.join("a/pipe.jpg");
        let name = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(open_beneath(&root, &fifo).is_err());
    }

    #[test]
    fn folders_omamich_makes_are_private_and_chosen_ones_are_left_alone() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let dir = tempfile::tempdir().unwrap();
        let made = dir.path().join("Pictures/Immich");
        make_private_dir(&made).unwrap();
        assert_eq!(mode(&made), 0o700);
        let chosen = dir.path().join("Shared");
        std::fs::create_dir(&chosen).unwrap();
        std::fs::set_permissions(&chosen, std::fs::Permissions::from_mode(0o755)).unwrap();
        make_private_dir(&chosen).unwrap();
        assert_eq!(mode(&chosen), 0o755);
    }

    fn folder() -> WatchFolder {
        WatchFolder { path: "/p".into(), ..Default::default() }
    }

    #[test]
    fn rules() {
        let f = folder();
        assert_eq!(rejection(&f, Path::new("/p/a.jpg"), 1), None);
        assert_eq!(rejection(&f, Path::new("/p/.thumbs/a.jpg"), 1), Some("hidden"));
        assert_eq!(rejection(&f, Path::new("/p/a.txt"), 1), Some("not a photo or video"));
        assert_eq!(rejection(&f, Path::new("/q/a.jpg"), 1), Some("outside the folder"));
        let limited = WatchFolder { max_file_size_mb: 1, extensions: vec!["png".into()], ..f.clone() };
        assert_eq!(rejection(&limited, Path::new("/p/a.jpg"), 1), Some("type not selected for this folder"));
        assert_eq!(rejection(&limited, Path::new("/p/a.png"), 2 * 1024 * 1024), Some("larger than this folder's limit"));
    }

    #[test]
    fn quiet_hours_wrap_midnight() {
        assert!(in_quiet_hours("22:00", "07:00", 23 * 60));
        assert!(in_quiet_hours("22:00", "07:00", 60));
        assert!(!in_quiet_hours("22:00", "07:00", 12 * 60));
        assert!(in_quiet_hours("09:00", "17:00", 10 * 60));
        assert!(!in_quiet_hours("", "", 10));
    }

    #[test]
    fn the_trash_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let dir = tempfile::tempdir().unwrap();
        unsafe { std::env::set_var("XDG_DATA_HOME", dir.path().join("data")) };
        let photo = dir.path().join("a.jpg");
        std::fs::write(&photo, b"x").unwrap();
        let moved = move_to_trash(&photo, &seen(&photo)).unwrap();
        let trash = dir.path().join("data/Trash");
        assert!(moved.exists() && !photo.exists());
        assert_eq!((mode(&trash), mode(&trash.join("files")), mode(&trash.join("info"))), (0o700, 0o700, 0o700));
        assert_eq!(mode(&trash.join("info/a.jpg.trashinfo")), 0o600);
    }

    #[test]
    fn checksums() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.jpg");
        std::fs::write(&file, b"hello").unwrap();
        assert_eq!(sha1_hex(None, &file).unwrap(), "aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d");
        assert_eq!(base64_to_hex("qvTGHdzF6KLavt4PO0gs2a6pQ00=").unwrap(), "aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d");
    }

    #[test]
    fn names_are_safe_and_unique() {
        assert_eq!(safe_file_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_file_name(".hidden.jpg"), "hidden.jpg");
        assert_eq!(safe_file_name(""), "photo");
        // Long names fit in a file name, cut between characters, extension kept.
        let long = safe_file_name(&format!("{}.jpeg", "é".repeat(300)));
        assert!(long.len() <= 180 && long.ends_with(".jpeg") && long.starts_with('é'), "{long}");
        assert!(safe_file_name(&"x".repeat(500)).len() <= 180);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.jpg"), b"").unwrap();
        assert_eq!(unique_path(dir.path(), "a.jpg"), dir.path().join("a (1).jpg"));
    }

    #[test]
    fn sidecars() {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("a.jpg");
        std::fs::write(&photo, b"").unwrap();
        assert!(sidecar_for(&photo).is_none());
        std::fs::write(dir.path().join("a.xmp"), b"").unwrap();
        assert_eq!(sidecar_for(&photo).unwrap(), dir.path().join("a.xmp"));
    }

    #[test]
    fn a_finished_download_takes_a_free_name_and_never_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        std::fs::write(folder.join("a.jpg"), b"someone's").unwrap();
        // A link under the next name is somebody's too.
        std::fs::write(folder.join("elsewhere"), b"untouched").unwrap();
        std::os::unix::fs::symlink(folder.join("elsewhere"), folder.join("a (1).jpg")).unwrap();
        std::fs::write(folder.join(".tmp1"), b"first").unwrap();
        std::fs::write(folder.join(".tmp2"), b"second").unwrap();
        // Two downloads that both looked and found "a.jpg" taken end up apart.
        let one = publish_unique(&folder.join(".tmp1"), folder, "a.jpg").unwrap();
        let two = publish_unique(&folder.join(".tmp2"), folder, "a.jpg").unwrap();
        assert_eq!(one, folder.join("a (2).jpg"));
        assert_eq!(two, folder.join("a (3).jpg"));
        assert_eq!(std::fs::read(folder.join("a.jpg")).unwrap(), b"someone's");
        assert_eq!(std::fs::read(folder.join("elsewhere")).unwrap(), b"untouched");
        assert_eq!(std::fs::read(&one).unwrap(), b"first");
        assert_eq!(std::fs::read(&two).unwrap(), b"second");
        assert!(!folder.join(".tmp1").exists() && !folder.join(".tmp2").exists());
        // The copy used across drives refuses a taken name the same way.
        std::fs::write(folder.join(".tmp3"), b"third").unwrap();
        let err = move_by_copy(&folder.join(".tmp3"), &folder.join("a.jpg"), None).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(folder.join("a.jpg")).unwrap(), b"someone's");
        move_by_copy(&folder.join(".tmp3"), &folder.join("b.jpg"), None).unwrap();
        assert_eq!(std::fs::read(folder.join("b.jpg")).unwrap(), b"third");
        assert!(!folder.join(".tmp3").exists());
    }

    #[test]
    fn the_trash_never_replaces_and_gets_past_a_name_left_behind() {
        let dir = tempfile::tempdir().unwrap();
        let trash = dir.path().join("Trash");
        std::fs::create_dir_all(trash.join("files")).unwrap();
        std::fs::create_dir_all(trash.join("info")).unwrap();
        std::fs::write(trash.join("files/p.jpg"), b"earlier").unwrap();
        // An info file with no file: it used to block that name for ever.
        std::fs::write(trash.join("info/p (1).jpg.trashinfo"), b"left behind").unwrap();
        let photo = dir.path().join("p.jpg");
        std::fs::write(&photo, b"photo").unwrap();
        let moved = trash_into(&trash, &photo, &seen(&photo)).unwrap();
        assert_eq!(moved, trash.join("files/p (2).jpg"));
        assert_eq!(std::fs::read(&moved).unwrap(), b"photo");
        assert!(!photo.exists());
        assert_eq!(std::fs::read(trash.join("files/p.jpg")).unwrap(), b"earlier");
        assert_eq!(std::fs::read(trash.join("info/p (1).jpg.trashinfo")).unwrap(), b"left behind");
        let info = std::fs::read_to_string(trash.join("info/p (2).jpg.trashinfo")).unwrap();
        assert!(info.contains("Path=") && info.contains("p.jpg"));
        // A move that fails after its info file was made takes the info back.
        let late = dir.path().join("late.jpg");
        std::fs::write(&late, b"x").unwrap();
        if unsafe { libc::geteuid() } != 0 {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(trash.join("files"), std::fs::Permissions::from_mode(0o555)).unwrap();
            assert!(trash_into(&trash, &late, &seen(&late)).is_err());
            std::fs::set_permissions(trash.join("files"), std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(!trash.join("info/late.jpg.trashinfo").exists());
            assert!(late.exists());
        }
    }
}
