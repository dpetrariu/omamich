//! The Immich calls sync makes: duplicate checks, uploads, album membership
//! and downloads.

use std::path::{Path, PathBuf};
use std::time::Duration;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use futures_util::{StreamExt, TryStreamExt};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use super::files;
use crate::error::{Error, Result};
use crate::immich::{self, Immich, require_id};

#[derive(Debug, Clone, PartialEq)]
pub enum Check {
    /// Immich does not have it yet.
    New,
    /// Immich already has it as this asset.
    Exists(String),
    /// Immich has it, but in the trash: it must come back, or the file here
    /// would be "synced" to something about to be purged.
    Trashed(String),
}

pub async fn restore(immich: &Immich, asset_ids: &[String]) -> Result<()> {
    immich.post("/api/trash/restore/assets", json!({ "ids": asset_ids })).await?;
    Ok(())
}

pub async fn check(immich: &Immich, items: &[(String, String)]) -> Result<Vec<(String, Check)>> {
    let assets: Vec<Value> = items.iter().map(|(id, checksum)| json!({ "id": id, "checksum": checksum })).collect();
    let response = immich.post("/api/assets/bulk-upload-check", json!({ "assets": assets })).await?;
    let mut out = Vec::new();
    for result in response.get("results").and_then(|r| r.as_array()).cloned().unwrap_or_default() {
        let Some(id) = result.get("id").and_then(|v| v.as_str()) else { continue };
        let action = result.get("action").and_then(|v| v.as_str()).unwrap_or("accept");
        let asset = result.get("assetId").and_then(|v| v.as_str()).unwrap_or("");
        let trashed = result.get("isTrashed").and_then(|v| v.as_bool()).unwrap_or(false);
        let verdict = if action == "reject" && !asset.is_empty() {
            if trashed { Check::Trashed(asset.to_string()) } else { Check::Exists(asset.to_string()) }
        } else {
            Check::New
        };
        out.push((id.to_string(), verdict));
    }
    Ok(out)
}

/// A file's time as Immich wants it. A date no calendar holds (a file can
/// carry any number as its time) becomes now, never a panic.
fn iso(meta_time: std::time::SystemTime) -> String {
    let dt = match meta_time.duration_since(std::time::UNIX_EPOCH) {
        Ok(since) => i64::try_from(since.as_secs()).ok().and_then(|secs| chrono::DateTime::from_timestamp(secs, since.subsec_nanos())),
        Err(before) => i64::try_from(before.duration().as_secs()).ok().and_then(|secs| chrono::DateTime::from_timestamp(-secs, 0)),
    }
    .filter(|dt| (1..=9999).contains(&chrono::Datelike::year(dt)))
    .unwrap_or_else(chrono::Utc::now);
    dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// The largest sidecar read into memory. An XMP file is a few kilobytes.
const SIDECAR_MAX: u64 = 4 * 1024 * 1024;
/// An upload is given up when no byte has left for this long, or when the
/// server has not answered this long after the last one.
const UPLOAD_STALL: Duration = Duration::from_secs(300);
/// How long the server may take to answer after the last byte was read.
const UPLOAD_SETTLE: Duration = Duration::from_secs(1800);
/// A download is given up when no byte has arrived for this long.
const DOWNLOAD_STALL: Duration = Duration::from_secs(60);
/// Kept free on the drive a download goes to.
pub const SPACE_FLOOR: u64 = 256 * 1024 * 1024;
const SPACE_CHECK_EVERY: u64 = 32 * 1024 * 1024;

/// The message of a download stopped for want of space; the album pass
/// stops on it instead of trying every other file too.
pub const NO_SPACE: &str = "Not enough free space on the drive";

pub fn out_of_space(err: &Error) -> bool {
    err.message.starts_with(NO_SPACE)
}

/// Upload one file. `progress` is advanced as bytes leave. `root` is the
/// watched folder the file came from, if any: the file and its sidecar are
/// opened beneath it (see `files::open_source`).
pub async fn upload(
    immich: &Immich,
    root: Option<&Path>,
    path: &Path,
    sidecar: Option<&Path>,
    progress: Arc<AtomicU64>,
) -> Result<String> {
    let file = files::open_source(root, path)?;
    let meta = file.metadata()?;
    let modified = meta.modified().unwrap_or(std::time::SystemTime::now());
    let created = meta.created().ok().filter(|c| *c < modified).unwrap_or(modified);
    // The name travels in a header of the upload: no line breaks or other
    // control characters in it, whatever the file is called here.
    let name: String = path.file_name().and_then(|n| n.to_str()).unwrap_or("photo").chars().map(|c| if c.is_control() { '_' } else { c }).collect();
    let file = tokio::fs::File::from_std(file);
    let counter = progress.clone();
    let stream = tokio_util::io::ReaderStream::with_capacity(file, 256 * 1024).inspect_ok(move |chunk| {
        counter.fetch_add(chunk.len() as u64, Ordering::Relaxed);
    });
    let part = reqwest::multipart::Part::stream_with_length(reqwest::Body::wrap_stream(stream), meta.len())
        .file_name(name)
        .mime_str(files::mime_for(path))
        .map_err(|e| Error::internal(e.to_string()))?;
    let mut form = reqwest::multipart::Form::new()
        .part("assetData", part)
        .text("fileCreatedAt", iso(created))
        .text("fileModifiedAt", iso(modified))
        .text("isFavorite", "false");
    if let Some(sidecar) = sidecar {
        // Only a sidecar of a sidecar's size: whatever else lies under
        // that name is not read into memory.
        let read = files::open_source(root, sidecar).and_then(|f| {
            if f.metadata()?.len() > SIDECAR_MAX {
                return Err(std::io::Error::other("sidecar too large"));
            }
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut std::io::Read::take(f, SIDECAR_MAX), &mut bytes).map(|_| bytes)
        });
        if let Ok(bytes) = read {
            if let Ok(part) = reqwest::multipart::Part::bytes(bytes)
                .file_name(sidecar.file_name().and_then(|n| n.to_str()).unwrap_or("sidecar.xmp").to_string())
                .mime_str("application/xml")
            {
                form = form.part("sidecarData", part);
            }
        }
    }
    let (base, key) = immich.base().await?;
    let sending = immich
        .http()
        .post(format!("{base}/api/assets"))
        .header("x-api-key", key)
        .header("Accept", "application/json")
        .multipart(form)
        .send();
    tokio::pin!(sending);
    // An upload has no fixed length of time, but it must keep moving: it is
    // dropped when nothing has left, and no answer has come, for a while.
    let mut seen = progress.load(Ordering::Relaxed);
    let mut still = Duration::ZERO;
    let step = Duration::from_secs(10);
    let response = loop {
        tokio::select! {
            response = &mut sending => break response,
            _ = tokio::time::sleep(step) => {
                let now = progress.load(Ordering::Relaxed);
                if now != seen {
                    seen = now;
                    still = Duration::ZERO;
                } else {
                    still += step;
                    // Once the whole file has been handed over, what is left
                    // is the server (or a proxy in front of it) storing it,
                    // which for a large video takes far longer.
                    let limit = if now >= meta.len() { UPLOAD_SETTLE } else { UPLOAD_STALL };
                    if still >= limit {
                        immich.reset_route().await;
                        return Err(Error::new(crate::error::NETWORK, "The upload stopped moving; the server took too long"));
                    }
                }
            }
        }
    };
    let response = match response {
        Ok(response) => response,
        Err(err) => {
            immich.reset_route().await;
            return Err(immich::network_error(&err));
        }
    };
    let value = immich::read_json(response).await?;
    value
        .get("id")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| Error::new(crate::error::SERVER, "Immich did not say which asset it created"))
}

/// The album with this name, created when it does not exist yet.
pub async fn ensure_album(immich: &Immich, name: &str) -> Result<String> {
    let albums = immich.get("/api/albums").await?;
    if let Some(found) = albums.as_array().and_then(|list| {
        list.iter().find(|a| a.get("albumName").and_then(|n| n.as_str()) == Some(name))
    }) {
        if let Some(id) = found.get("id").and_then(|v| v.as_str()) {
            return Ok(id.to_string());
        }
    }
    let created = immich.post("/api/albums", json!({ "albumName": name })).await?;
    created
        .get("id")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| Error::new(crate::error::SERVER, "Immich did not return the new album"))
}

pub async fn add_to_album(immich: &Immich, album_id: &str, asset_ids: &[String]) -> Result<()> {
    require_id(album_id)?;
    if asset_ids.is_empty() {
        return Ok(());
    }
    immich.put(&format!("/api/albums/{album_id}/assets"), json!({ "ids": asset_ids })).await?;
    Ok(())
}

pub async fn album_exists(immich: &Immich, album_id: &str) -> Result<bool> {
    require_id(album_id)?;
    match immich.get(&format!("/api/albums/{album_id}?withoutAssets=true")).await {
        Ok(_) => Ok(true),
        Err(e) if e.code == crate::error::NOT_FOUND || e.code == crate::error::INVALID_PARAMS => Ok(false),
        Err(e) => Err(e),
    }
}

#[derive(Debug, Clone)]
pub struct RemoteAsset {
    pub id: String,
    pub file_name: String,
    pub checksum_hex: String,
}

pub async fn album_assets(immich: &Immich, album_id: &str) -> Result<Vec<RemoteAsset>> {
    require_id(album_id)?;
    let album = immich.get(&format!("/api/albums/{album_id}")).await?;
    let mut out = Vec::new();
    for asset in album.get("assets").and_then(|a| a.as_array()).cloned().unwrap_or_default() {
        if asset.get("isTrashed").and_then(|v| v.as_bool()) == Some(true) {
            continue;
        }
        let (Some(id), Some(name), Some(checksum)) = (
            asset.get("id").and_then(|v| v.as_str()),
            asset.get("originalFileName").and_then(|v| v.as_str()),
            asset.get("checksum").and_then(|v| v.as_str()),
        ) else {
            // An asset the list does not describe fully is not "gone from
            // the album": the whole answer is refused, so nothing is
            // mirrored from a list with holes in it.
            return Err(Error::new(crate::error::SERVER, "Immich's album list left out a file's name or checksum"));
        };
        out.push(RemoteAsset {
            id: id.to_string(),
            file_name: files::safe_file_name(name),
            checksum_hex: files::base64_to_hex(checksum).unwrap_or_default(),
        });
    }
    // Some servers only list assets through the search endpoint for large albums.
    if out.is_empty() && album.get("assetCount").and_then(|v| v.as_u64()).unwrap_or(0) > 0 {
        let mut page = 1;
        loop {
            let result = immich
                .post("/api/search/metadata", json!({ "albumIds": [album_id], "page": page, "size": 500 }))
                .await?;
            let items = result.pointer("/assets/items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
            for asset in &items {
                if let (Some(id), Some(name), Some(checksum)) = (
                    asset.get("id").and_then(|v| v.as_str()),
                    asset.get("originalFileName").and_then(|v| v.as_str()),
                    asset.get("checksum").and_then(|v| v.as_str()),
                ) {
                    out.push(RemoteAsset {
                        id: id.to_string(),
                        file_name: files::safe_file_name(name),
                        checksum_hex: files::base64_to_hex(checksum).unwrap_or_default(),
                    });
                } else {
                    return Err(Error::new(crate::error::SERVER, "Immich's album list left out a file's name or checksum"));
                }
            }
            if result.pointer("/assets/nextPage").map(|v| v.is_null()).unwrap_or(true) || page > 200 {
                break;
            }
            page += 1;
        }
    }
    Ok(out)
}

/// Save an asset's original as `target`, or under the next free name beside
/// it if that one is taken by the time the file is whole. Returns the name
/// it got.
///
/// The bytes go to a temporary file of this download's own first (a random
/// name, made only if nothing is there), so a dropped connection never
/// leaves half a photo, two downloads never share a file, and nothing that
/// was already there is removed or written through. The download stops when
/// the server goes quiet, when the drive runs short of space, and when more
/// arrives than the server announced.
pub async fn download(immich: &Immich, asset_id: &str, target: &Path, progress: Option<Arc<AtomicU64>>) -> Result<PathBuf> {
    require_id(asset_id)?;
    let dir = target.parent().unwrap_or(Path::new(".")).to_path_buf();
    let name = target.file_name().and_then(|n| n.to_str()).unwrap_or("download").to_string();
    let no_space = || Error::new(crate::error::INTERNAL, format!("{NO_SPACE} for {name}"));
    if files::free_space(&dir).is_some_and(|free| free < SPACE_FLOOR) {
        return Err(no_space());
    }
    let response = immich.raw(&format!("/api/assets/{asset_id}/original"), &[]).await?;
    let announced = response.content_length();
    if let (Some(size), Some(free)) = (announced, files::free_space(&dir)) {
        if size.saturating_add(SPACE_FLOOR) > free {
            // This file does not fit; others may. Not the full-drive error,
            // which ends the whole pass.
            return Err(Error::new(crate::error::INTERNAL, format!("{name} is larger than the free space on the drive")));
        }
    }
    let mut nonce = [0u8; 8];
    getrandom::fill(&mut nonce).map_err(|e| Error::internal(e.to_string()))?;
    let tmp = dir.join(format!(".{}.{}.omamich-part", files::safe_file_name(&name), hex::encode(nonce)));
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt;
        tokio::fs::File::from_std(std::fs::OpenOptions::new().write(true).create_new(true).custom_flags(libc::O_NOFOLLOW).open(&tmp)?)
    };
    let mut written = 0u64;
    let mut unchecked = 0u64;
    let mut body = response.bytes_stream();
    let result: Result<()> = async {
        loop {
            let chunk = match tokio::time::timeout(DOWNLOAD_STALL, body.next()).await {
                Ok(Some(chunk)) => chunk.map_err(|e| immich::network_error(&e))?,
                Ok(None) => break,
                Err(_) => return Err(Error::new(crate::error::NETWORK, "The download stopped moving; the server took too long")),
            };
            if announced.is_some_and(|size| written + chunk.len() as u64 > size) {
                return Err(Error::new(crate::error::SERVER, "Immich sent more than the size it announced"));
            }
            unchecked += chunk.len() as u64;
            if unchecked >= SPACE_CHECK_EVERY {
                unchecked = 0;
                if files::free_space(&dir).is_some_and(|free| free < SPACE_FLOOR) {
                    return Err(no_space());
                }
            }
            if let Err(err) = file.write_all(&chunk).await {
                return Err(if err.raw_os_error() == Some(libc::ENOSPC) { no_space() } else { err.into() });
            }
            written += chunk.len() as u64;
            if let Some(p) = &progress {
                p.fetch_add(chunk.len() as u64, Ordering::Relaxed);
            }
        }
        if announced.is_some_and(|size| written < size) {
            return Err(Error::new(crate::error::NETWORK, "The server stopped sending before the end"));
        }
        file.flush().await?;
        file.sync_all().await?;
        Ok(())
    }
    .await;
    drop(file);
    if let Err(err) = result {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(err);
    }
    let (from, into, wanted) = (tmp.clone(), dir.clone(), name.clone());
    let published = tokio::task::spawn_blocking(move || files::publish_unique(&from, &into, &wanted)).await;
    match published {
        Ok(Ok(path)) => Ok(path),
        Ok(Err(err)) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            Err(err.into())
        }
        Err(err) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            Err(Error::internal(err.to_string()))
        }
    }
}

pub async fn trash(immich: &Immich, asset_ids: &[String]) -> Result<()> {
    immich.delete("/api/assets", Some(json!({ "ids": asset_ids, "force": false }))).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_time_no_calendar_holds_does_not_panic() {
        use std::time::{Duration, UNIX_EPOCH};
        assert_eq!(iso(UNIX_EPOCH + Duration::from_secs(1_700_000_000)), "2023-11-14T22:13:20.000Z");
        // `touch -d @9000000000000`: accepted by the filesystem, beyond any date.
        for far in [9_000_000_000_000u64, u64::MAX / 4] {
            let text = iso(UNIX_EPOCH + Duration::from_secs(far));
            assert!(text.starts_with("20") && text.ends_with('Z'), "{text}");
        }
        assert!(iso(UNIX_EPOCH - Duration::from_secs(86_400)).starts_with("1969-12-31"));
    }
}
