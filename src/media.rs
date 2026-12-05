//! A small HTTP server on 127.0.0.1 that QML image and video elements load
//! from. It adds the API key, so the key never reaches QML, keeps thumbnails
//! on disk, and passes Range requests through for video.
//!
//! Every path starts with a random token: another user on the same machine
//! can connect to the port, but cannot use the key without the token.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use futures_util::StreamExt;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;

use crate::immich::{Immich, valid_id};

const MAX_HEAD: usize = 16 * 1024;
/// Connections served at once. The port is open to every account on this
/// computer and the token is checked only once a request has arrived, so
/// what a stranger can hold open is bounded here, before anything is read.
const MAX_CONNECTIONS: usize = 64;
/// The whole request head must arrive within this, however it is paced.
const HEAD_WITHIN: Duration = Duration::from_secs(3);
/// How long a client may take to accept a piece of a small answer, and of a
/// stream. A paused player stops reading and comes back, so a stream waits
/// long, but not for ever.
const WRITE_WITHIN: Duration = Duration::from_secs(60);
const STREAM_WRITE_WITHIN: Duration = Duration::from_secs(2 * 60 * 60);
/// How long the server may go quiet in the middle of a stream.
const UPSTREAM_IDLE: Duration = Duration::from_secs(60);
/// The most a picture kept in the cache may weigh, and how long it may take.
const CACHED_MAX: usize = 32 * 1024 * 1024;
const CACHED_WITHIN: Duration = Duration::from_secs(60);
/// How long a request waits for one of the fetch slots.
const SLOT_WITHIN: Duration = Duration::from_secs(60);

pub struct Media {
    pub port: u16,
    pub token: String,
    cache_dir: PathBuf,
    immich: Arc<Immich>,
    fetches: Semaphore,
}

#[derive(Debug, PartialEq)]
enum Route {
    Thumb { id: String, size: &'static str, version: String },
    Person { id: String, version: String },
    Avatar { id: String },
    Stream { id: String, kind: &'static str },
}

impl Media {
    pub async fn start(immich: Arc<Immich>, cache_dir: PathBuf) -> std::io::Result<Arc<Media>> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|e| std::io::Error::other(e.to_string()))?;
        std::fs::create_dir_all(&cache_dir)?;
        let media = Arc::new(Media {
            port,
            token: hex::encode(bytes),
            cache_dir,
            immich,
            fetches: Semaphore::new(12),
        });
        let server = media.clone();
        let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        tokio::spawn(async move {
            loop {
                // A place first, then the connection: past the limit, new
                // connections wait in the kernel's queue instead of each
                // taking a task and a descriptor here.
                let Ok(slot) = slots.clone().acquire_owned().await else { return };
                let (stream, peer) = match listener.accept().await {
                    Ok(accepted) => accepted,
                    Err(_) => {
                        // Out of descriptors, most likely: wait, do not spin.
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        continue;
                    }
                };
                if !peer.ip().is_loopback() {
                    continue;
                }
                let media = server.clone();
                tokio::spawn(async move {
                    let _ = media.handle(stream).await;
                    drop(slot);
                });
            }
        });
        Ok(media)
    }

    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}/{}", self.port, self.token)
    }

    async fn handle(&self, mut stream: TcpStream) -> std::io::Result<()> {
        let mut head = Vec::with_capacity(1024);
        let mut buf = [0u8; 2048];
        // One deadline for the whole head: a client that sends a byte now
        // and then is not kept for as long as it likes.
        let deadline = tokio::time::Instant::now() + HEAD_WITHIN;
        loop {
            let n = tokio::time::timeout_at(deadline, stream.read(&mut buf))
                .await
                .map_err(|_| std::io::Error::other("timeout"))??;
            if n == 0 {
                return Ok(());
            }
            head.extend_from_slice(&buf[..n]);
            if head.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
            if head.len() > MAX_HEAD {
                return respond_status(&mut stream, 431, "Request Header Fields Too Large").await;
            }
        }
        let text = String::from_utf8_lossy(&head).to_string();
        let mut lines = text.split("\r\n");
        let request_line = lines.next().unwrap_or("");
        let mut parts = request_line.split(' ');
        let method = parts.next().unwrap_or("");
        let target = parts.next().unwrap_or("");
        let mut range = None;
        for line in lines {
            if let Some((name, value)) = line.split_once(':') {
                if name.trim().eq_ignore_ascii_case("range") {
                    range = Some(value.trim().to_string());
                }
            }
        }
        if method != "GET" && method != "HEAD" {
            return respond_status(&mut stream, 405, "Method Not Allowed").await;
        }
        let Some(route) = parse_target(target, &self.token) else {
            return respond_status(&mut stream, 404, "Not Found").await;
        };
        let head_only = method == "HEAD";
        match route {
            Route::Thumb { id, size, version } => {
                let upstream = format!("/api/assets/{id}/thumbnail?size={size}");
                let file = self.cache_path("asset", &id, &format!("{size}-{version}"));
                self.serve_cached(&mut stream, &upstream, &file, head_only).await
            }
            Route::Person { id, version } => {
                let upstream = format!("/api/people/{id}/thumbnail");
                let file = self.cache_path("person", &id, &version);
                self.serve_cached(&mut stream, &upstream, &file, head_only).await
            }
            Route::Avatar { id } => {
                let upstream = format!("/api/users/{id}/profile-image");
                let file = self.cache_path("avatar", &id, "1");
                self.serve_cached(&mut stream, &upstream, &file, head_only).await
            }
            Route::Stream { id, kind } => {
                let upstream = match kind {
                    "video" => format!("/api/assets/{id}/video/playback"),
                    _ => format!("/api/assets/{id}/original"),
                };
                self.serve_stream(&mut stream, &upstream, range, head_only).await
            }
        }
    }

    fn cache_path(&self, kind: &str, id: &str, variant: &str) -> PathBuf {
        let variant: String = variant
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .take(40)
            .collect();
        self.cache_dir.join(kind).join(&id[..2]).join(format!("{id}-{variant}"))
    }

    async fn serve_cached(&self, stream: &mut TcpStream, upstream: &str, file: &Path, head_only: bool) -> std::io::Result<()> {
        if let Ok(bytes) = tokio::fs::read(file).await {
            touch(file);
            return respond_bytes(stream, &bytes, head_only).await;
        }
        let Ok(permit) = tokio::time::timeout(SLOT_WITHIN, self.fetches.acquire()).await else {
            return respond_status(stream, 503, "Busy").await;
        };
        // Another request may have filled the cache while this one waited.
        if let Ok(bytes) = tokio::fs::read(file).await {
            drop(permit);
            return respond_bytes(stream, &bytes, head_only).await;
        }
        let response = match self.immich.raw(upstream, &[]).await {
            Ok(response) => response,
            Err(err) => {
                drop(permit);
                let code = if err.code == crate::error::NOT_FOUND { 404 } else { 502 };
                return respond_status(stream, code, "Upstream").await;
            }
        };
        // Within a size and a time, with the slot held only that long.
        let bytes = match crate::immich::read_body(response, CACHED_MAX, CACHED_WITHIN).await {
            Ok(bytes) => bytes,
            Err(_) => {
                drop(permit);
                return respond_status(stream, 502, "Upstream").await;
            }
        };
        drop(permit);
        // Only a picture is kept: a sign-in page some proxy answered with
        // is passed on once, not cached. Through a new file of its own name
        // that then takes the place, so two requests for one picture never
        // share a half-written file and nothing is written through a link.
        if sniff(&bytes) != "application/octet-stream" {
            let (file, kept) = (file.to_path_buf(), bytes.clone());
            let _ = tokio::task::spawn_blocking(move || crate::paths::write_private(&file, &kept)).await;
        }
        respond_bytes(stream, &bytes, head_only).await
    }

    async fn serve_stream(&self, stream: &mut TcpStream, upstream: &str, range: Option<String>, head_only: bool) -> std::io::Result<()> {
        let mut extra = Vec::new();
        if let Some(range) = range.filter(|r| r.len() < 200 && r.starts_with("bytes=")) {
            extra.push(("Range", range));
        }
        let response = match self.immich.raw(upstream, &extra).await {
            Ok(response) => response,
            Err(_) => return respond_status(stream, 502, "Upstream").await,
        };
        let status = response.status();
        let mut head = format!("HTTP/1.1 {} {}\r\n", status.as_u16(), status.canonical_reason().unwrap_or("OK"));
        for name in ["content-type", "content-length", "content-range", "accept-ranges", "last-modified", "etag"] {
            if let Some(value) = response.headers().get(name).and_then(|v| v.to_str().ok()) {
                if !value.contains('\r') && !value.contains('\n') {
                    head.push_str(&format!("{name}: {value}\r\n"));
                }
            }
        }
        if response.headers().get("accept-ranges").is_none() {
            head.push_str("accept-ranges: bytes\r\n");
        }
        head.push_str("cache-control: no-store\r\nconnection: close\r\n\r\n");
        send(stream, head.as_bytes(), WRITE_WITHIN).await?;
        if head_only {
            return stream.shutdown().await;
        }
        let mut body = response.bytes_stream();
        while let Ok(Some(chunk)) = tokio::time::timeout(UPSTREAM_IDLE, body.next()).await {
            match chunk {
                Ok(chunk) => send(stream, &chunk, STREAM_WRITE_WITHIN).await?,
                Err(_) => break,
            }
        }
        stream.shutdown().await
    }

    /// Bytes on disk, for the settings page.
    pub fn cache_size(&self) -> u64 {
        walkdir::WalkDir::new(&self.cache_dir)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
            .filter_map(|e| e.metadata().ok())
            .map(|m| m.len())
            .sum()
    }

    pub fn clear(&self) -> u64 {
        let size = self.cache_size();
        for kind in ["asset", "person", "avatar"] {
            let _ = std::fs::remove_dir_all(self.cache_dir.join(kind));
        }
        size
    }

    /// Drop the least recently used files until the cache is back under 80 %
    /// of its cap.
    pub fn prune(&self, cap_bytes: u64) -> u64 {
        let mut files: Vec<(SystemTime, u64, PathBuf)> = walkdir::WalkDir::new(&self.cache_dir)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
            .filter_map(|e| {
                let meta = e.metadata().ok()?;
                Some((meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), meta.len(), e.into_path()))
            })
            .collect();
        let mut total: u64 = files.iter().map(|f| f.1).sum();
        if total <= cap_bytes {
            return 0;
        }
        files.sort_by_key(|f| f.0);
        let target = cap_bytes / 10 * 8;
        let mut removed = 0;
        for (_, len, path) in files {
            if total <= target {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(len);
                removed += len;
            }
        }
        removed
    }
}

fn touch(file: &Path) {
    // Recency drives pruning; an hour's precision is plenty and saves writes.
    if let Ok(meta) = std::fs::metadata(file) {
        let stale = meta
            .modified()
            .ok()
            .and_then(|m| m.elapsed().ok())
            .map(|age| age > Duration::from_secs(3600))
            .unwrap_or(true);
        if stale {
            if let Ok(f) = std::fs::File::options().append(true).open(file) {
                let _ = f.set_modified(SystemTime::now());
            }
        }
    }
}

fn parse_target(target: &str, token: &str) -> Option<Route> {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut segments = path.trim_start_matches('/').split('/');
    let given = segments.next()?;
    if !constant_time_eq(given.as_bytes(), token.as_bytes()) {
        return None;
    }
    let kind = segments.next()?;
    let id = segments.next()?.to_string();
    if segments.next().is_some() || !valid_id(&id) {
        return None;
    }
    let param = |name: &str| -> String {
        query
            .split('&')
            .filter_map(|kv| kv.split_once('='))
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v.to_string())
            .unwrap_or_default()
    };
    match kind {
        "thumb" => {
            let size = match param("size").as_str() {
                "preview" => "preview",
                "fullsize" => "fullsize",
                _ => "thumbnail",
            };
            Some(Route::Thumb { id, size, version: param("v") })
        }
        "person" => Some(Route::Person { id, version: param("v") }),
        "avatar" => Some(Route::Avatar { id }),
        "video" => Some(Route::Stream { id, kind: "video" }),
        "original" => Some(Route::Stream { id, kind: "original" }),
        _ => None,
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn sniff(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else if bytes.starts_with(b"\x89PNG") {
        "image/png"
    } else {
        // Immich's thumbnails, previews and faces are JPEG or WebP. Nothing
        // else from the server is handed to the window as a picture: no SVG
        // or other markup for it to parse.
        "application/octet-stream"
    }
}

async fn respond_bytes(stream: &mut TcpStream, bytes: &[u8], head_only: bool) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: {}\r\ncontent-length: {}\r\ncache-control: private, max-age=86400\r\nconnection: close\r\n\r\n",
        sniff(bytes),
        bytes.len()
    );
    send(stream, head.as_bytes(), WRITE_WITHIN).await?;
    if !head_only {
        send(stream, bytes, WRITE_WITHIN).await?;
    }
    stream.shutdown().await
}

/// Write to the client, giving up if it does not take the bytes in time: a
/// client that stops reading does not keep its connection, or the server's.
async fn send(stream: &mut TcpStream, bytes: &[u8], within: Duration) -> std::io::Result<()> {
    tokio::time::timeout(within, stream.write_all(bytes)).await.map_err(|_| std::io::Error::other("the client stopped reading"))?
}

async fn respond_status(stream: &mut TcpStream, code: u16, reason: &str) -> std::io::Result<()> {
    let head = format!("HTTP/1.1 {code} {reason}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
    send(stream, head.as_bytes(), WRITE_WITHIN).await?;
    stream.shutdown().await
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";
    const ID: &str = "95d338b7-e7d1-4a25-89e5-869b16fca112";

    #[test]
    fn routes_need_the_token_and_a_real_id() {
        assert_eq!(
            parse_target(&format!("/{TOKEN}/thumb/{ID}?size=preview&v=abc"), TOKEN),
            Some(Route::Thumb { id: ID.into(), size: "preview", version: "abc".into() })
        );
        assert_eq!(parse_target(&format!("/wrong/thumb/{ID}"), TOKEN), None);
        assert_eq!(parse_target(&format!("/{TOKEN}/thumb/../../etc"), TOKEN), None);
        assert_eq!(parse_target(&format!("/{TOKEN}/video/{ID}"), TOKEN), Some(Route::Stream { id: ID.into(), kind: "video" }));
        assert_eq!(parse_target(&format!("/{TOKEN}/thumb/{ID}/extra"), TOKEN), None);
    }

    #[test]
    fn sniffs_types() {
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xE0]), "image/jpeg");
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), "image/webp");
    }
}
