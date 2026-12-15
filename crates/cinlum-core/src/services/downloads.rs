use crate::error::{CinlumError, Result};
use crate::models::{DownloadItem, DownloadStatus, MediaItem, ProgressOwner};
use crate::storage::{DownloadClaim, DownloadResumeState, Storage, scoped_download_id};
use futures_util::StreamExt;
use reqwest::{Client, StatusCode, header};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::sync::{Semaphore, watch};

const MAX_CONCURRENT_DOWNLOADS: usize = 4;
const MAX_QUEUED_DOWNLOADS: usize = 128;

fn download_filename(title: &str, id: &str) -> String {
    let mut prefix = String::new();
    for character in title.chars() {
        let character = if character.is_alphanumeric() || character == ' ' || character == '-' {
            character
        } else {
            '_'
        };
        if prefix.len() + character.len_utf8() > 80 {
            break;
        }
        prefix.push(character);
    }
    let prefix = if prefix.trim().is_empty() {
        "media"
    } else {
        prefix.trim()
    };
    format!(
        "{}-{}.mkv",
        prefix,
        crate::encoding::hex_lower(&Sha256::digest(id.as_bytes()))
    )
}

pub(crate) fn source_fingerprint(
    dl: &DownloadItem,
    url: &str,
    headers: &[(String, String)],
) -> String {
    // Persist only a digest, never the URL's tokens or authentication headers.
    let identity = serde_json::to_vec(&(&dl.id, &dl.local_path, url, headers))
        .expect("download identity contains only serializable strings");
    crate::encoding::hex_lower(&Sha256::digest(identity))
}

fn final_url_digest(url: &str) -> String {
    crate::encoding::hex_lower(&Sha256::digest(url.as_bytes()))
}

pub(crate) const RESTART_REQUIRED: &str = "The original download source could not be verified. Choose Restart or remove the partial download before downloading again.";

fn valid_etag(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 2
        && bytes[0] == b'"'
        && bytes[bytes.len() - 1] == b'"'
        && bytes[1..bytes.len() - 1]
            .iter()
            .all(|byte| *byte == 0x21 || (0x23..=0x7e).contains(byte))
}

fn strong_etag(headers: &header::HeaderMap) -> Option<String> {
    headers
        .get(header::ETAG)?
        .to_str()
        .ok()
        .filter(|value| valid_etag(value))
        .map(str::to_owned)
}

struct ResponsePlan {
    offset: u64,
    total_bytes: Option<u64>,
    response_bytes: Option<u64>,
    etag: Option<String>,
}

fn response_plan(
    status: StatusCode,
    headers: &header::HeaderMap,
    content_length: Option<u64>,
    requested_offset: u64,
    previous: Option<&DownloadResumeState>,
) -> Result<ResponsePlan> {
    let invalid = || CinlumError::Protocol {
        message: "Invalid media range response. Choose Restart to download from the beginning."
            .into(),
    };
    if content_length.is_some_and(|length| length == 0 || length > i64::MAX as u64) {
        return Err(invalid());
    }
    if headers.get(header::CONTENT_ENCODING).is_some_and(|value| {
        !value
            .to_str()
            .ok()
            .is_some_and(|encoding| encoding.eq_ignore_ascii_case("identity"))
    }) {
        return Err(invalid());
    }
    if status == StatusCode::OK {
        return Ok(ResponsePlan {
            offset: 0,
            total_bytes: content_length,
            response_bytes: content_length,
            etag: strong_etag(headers),
        });
    }
    if status != StatusCode::PARTIAL_CONTENT {
        return Err(invalid());
    }
    let range = headers
        .get(header::CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(invalid)?;
    let mut fields = range.split_whitespace();
    if !fields
        .next()
        .is_some_and(|unit| unit.eq_ignore_ascii_case("bytes"))
    {
        return Err(invalid());
    }
    let interval = fields.next().ok_or_else(invalid)?;
    if fields.next().is_some() {
        return Err(invalid());
    }
    let (interval, total) = interval.split_once('/').ok_or_else(invalid)?;
    let (start, end) = interval.split_once('-').ok_or_else(invalid)?;
    let parse = |value: &str| {
        if value.is_empty() || !value.bytes().all(|character| character.is_ascii_digit()) {
            return Err(invalid());
        }
        value.parse::<u64>().map_err(|_| invalid())
    };
    let (start, end, total) = (parse(start)?, parse(end)?, parse(total)?);
    if start != requested_offset || end < start || end >= total || total > i64::MAX as u64 {
        return Err(invalid());
    }
    let response_bytes = end - start + 1;
    if content_length.is_some_and(|length| length != response_bytes) {
        return Err(invalid());
    }
    let etag = strong_etag(headers);
    if requested_offset > 0
        && !previous.is_some_and(|state| {
            etag.as_deref() == Some(state.etag.as_str()) && total == state.total_bytes
        })
    {
        return Err(invalid());
    }
    Ok(ResponsePlan {
        offset: start,
        total_bytes: Some(total),
        response_bytes: Some(response_bytes),
        etag,
    })
}

fn prefix_digest(hash: &Sha256) -> String {
    crate::encoding::hex_lower(&hash.clone().finalize())
}

// Hash the open file once per attempt, then extend that same hash with the
// accepted response bytes. Keep the handle through the request to catch
// path replacement even when the new file has the same length.
async fn open_download_prefix(
    path: PathBuf,
    offset: u64,
    expected: String,
    control: watch::Receiver<DownloadControl>,
) -> Result<Option<(same_file::Handle, Sha256)>> {
    tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let mut file = std::fs::File::open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.len() != offset {
            return Err(changed_prefix());
        }
        let mut remaining = offset;
        let mut hash = Sha256::new();
        let mut buffer = vec![0; 128 * 1024];
        while remaining > 0 {
            if *control.borrow() != DownloadControl::Running {
                return Ok(None);
            }
            let len = remaining.min(buffer.len() as u64) as usize;
            file.read_exact(&mut buffer[..len])?;
            hash.update(&buffer[..len]);
            remaining -= len as u64;
        }
        if prefix_digest(&hash) != expected {
            return Err(changed_prefix());
        }
        Ok(Some((same_file::Handle::from_file(file)?, hash)))
    })
    .await
    .map_err(std::io::Error::other)?
}

// Only checkpoint flushed response bytes. Reading the destination to create
// the evidence here would accidentally bless an unrelated replacement.
async fn flush_download(
    file: &mut tokio::fs::File,
    storage: &Storage,
    dl: &DownloadItem,
    state: Option<&mut DownloadResumeState>,
    hash: &Sha256,
) -> Result<()> {
    file.flush().await?;
    if let Some(state) = state
        && dl.downloaded_bytes < dl.total_bytes
    {
        let digest = prefix_digest(hash);
        if state.prefix_sha256 != digest {
            state.prefix_sha256 = digest;
            storage.set_download_resume_state(&dl.id, &dl.profile_id, Some(state))?;
        }
    }
    Ok(())
}

fn changed_prefix() -> CinlumError {
    CinlumError::Protocol {
        message: "The saved download changed. Choose Restart to download from the beginning."
            .into(),
    }
}

async fn open_download_destination(
    path: &Path,
    offset: u64,
    resume: bool,
    prefix: Option<same_file::Handle>,
    control: watch::Receiver<DownloadControl>,
    claim: Option<Arc<DownloadClaim>>,
) -> Result<Option<tokio::fs::File>> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        let _claim = claim;
        // Synchronize the actual filesystem open with cancellation. Dropping
        // a Tokio fs future alone cannot cancel a queued blocking operation.
        let state = control.borrow();
        match *state {
            DownloadControl::Running => {}
            DownloadControl::Paused => return Ok(None),
            DownloadControl::Deleted => {
                return Err(CinlumError::NotFound {
                    message: "Download deleted.".into(),
                });
            }
        }
        let file = if offset == 0 && !resume {
            std::fs::File::create(path)?
        } else {
            let file = std::fs::OpenOptions::new()
                .append(true)
                .create(offset == 0)
                .open(path)?;
            if file.metadata()?.len() != offset
                || (offset > 0 && Some(same_file::Handle::from_file(file.try_clone()?)?) != prefix)
            {
                return Err(changed_prefix());
            }
            file
        };
        Ok(Some(tokio::fs::File::from_std(file)))
    })
    .await
    .map_err(|error| CinlumError::Internal {
        message: error.to_string(),
    })?
}

fn response_body_matches(plan: &ResponsePlan, downloaded_bytes: u64, file_length: u64) -> bool {
    file_length == downloaded_bytes
        && downloaded_bytes
            .checked_sub(plan.offset)
            .is_some_and(|body_length| {
                plan.response_bytes
                    .is_none_or(|length| length == body_length)
            })
}

fn response_is_complete(plan: &ResponsePlan, downloaded_bytes: u64, file_length: u64) -> bool {
    downloaded_bytes > 0
        && response_body_matches(plan, downloaded_bytes, file_length)
        && plan
            .total_bytes
            .is_none_or(|length| length == downloaded_bytes)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DownloadControl {
    Running,
    Paused,
    Deleted,
}

type ActiveDownloads = Mutex<HashMap<String, watch::Sender<DownloadControl>>>;

struct DownloadRegistration {
    id: String,
    active: Weak<ActiveDownloads>,
    claim: Arc<DownloadClaim>,
}

impl Drop for DownloadRegistration {
    fn drop(&mut self) {
        if let Some(active) = self.active.upgrade() {
            active.lock().unwrap().remove(&self.id);
        }
    }
}

fn persist_download(
    storage: &Storage,
    dl: &DownloadItem,
    control: &watch::Receiver<DownloadControl>,
) -> Result<()> {
    // Keep the watch read guard until the write finishes. Deletion obtains the
    // corresponding write guard first, so a late worker cannot recreate its row.
    let state = control.borrow();
    if *state != DownloadControl::Deleted {
        storage.upsert_download(dl)?;
    }
    Ok(())
}

async fn save_worker_status(
    storage: &Storage,
    dl: &DownloadItem,
    control: &watch::Receiver<DownloadControl>,
) -> bool {
    // Each attempt reacquires the deletion guard. Never hold it during backoff.
    let terminal = matches!(
        dl.status,
        DownloadStatus::Completed | DownloadStatus::Paused | DownloadStatus::Failed
    );
    for attempt in 0..3 {
        match persist_download(storage, dl, control) {
            Ok(()) => return true,
            Err(_) if terminal && attempt < 2 => {
                tokio::time::sleep(Duration::from_millis(50 << attempt)).await;
            }
            Err(error) => {
                tracing::warn!(%error, "Could not persist download status");
                return false;
            }
        }
    }
    false
}

// Only the worker that validated the response can produce this result. A file
// of the expected length on its own is never evidence of a finished transfer.
struct VerifiedCompletion {
    item: DownloadItem,
    stamp: FileStamp,
}

struct FileStamp {
    file: same_file::Handle,
    modified: std::time::SystemTime,
}

impl VerifiedCompletion {
    fn matches(&self, row: &DownloadItem) -> bool {
        self.item.id == row.id
            && self.item.profile_id == row.profile_id
            && self.item.server_id == row.server_id
            && self.item.item_id == row.item_id
            && self.item.version_id == row.version_id
            && self.item.progress_owner == row.progress_owner
            && self.item.local_path == row.local_path
    }

    fn file_is_current(&self) -> bool {
        self.item.local_path.as_ref().is_some_and(|path| {
            same_file::Handle::from_path(path).is_ok_and(|current| {
                current == self.stamp.file
                    && current.as_file().metadata().is_ok_and(|metadata| {
                        metadata.is_file()
                            && metadata.len() == self.item.downloaded_bytes as u64
                            && metadata.modified().ok() == Some(self.stamp.modified)
                    })
            })
        })
    }
}

// Bridge the writer's close with a read-only handle. File IDs can be reused
// after the last handle closes. Sample the write time after closing the writer
// because Windows can defer that update while the file is open for writing.
fn close_download(writer: std::fs::File, path: &Path) -> std::io::Result<(u64, Option<FileStamp>)> {
    let changed = || std::io::Error::other("Download changed while closing the file.");
    let written = writer.metadata()?.len();
    let writer = same_file::Handle::from_file(writer)?;
    let reader = same_file::Handle::from_path(path)?;
    if writer != reader {
        return Err(changed());
    }
    drop(writer);
    let current = same_file::Handle::from_path(path)?;
    let metadata = current.as_file().metadata()?;
    if current != reader || !metadata.is_file() || metadata.len() != written {
        return Err(changed());
    }
    Ok((
        written,
        metadata.modified().ok().map(|modified| FileStamp {
            file: current,
            modified,
        }),
    ))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RetryMode {
    Resume,
    Restart,
}

pub(crate) type LinkedSource = (
    Arc<crate::clients::plex::PlexClient>,
    crate::ServerConnection,
);

pub(crate) struct DownloadRequest {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub linked_source: Option<LinkedSource>,
}

pub struct DownloadManager {
    http: Client,
    storage: Arc<Storage>,
    active_cancels: Arc<ActiveDownloads>,
    pending_completions: Arc<Mutex<HashMap<String, VerifiedCompletion>>>,
    slots: Arc<Semaphore>,
}

impl DownloadManager {
    pub fn new(storage: Arc<Storage>) -> Self {
        Self {
            http: Client::builder()
                .redirect(crate::clients::http_policy::credential_redirect_policy())
                .no_gzip()
                .no_brotli()
                .no_deflate()
                .no_zstd()
                .connect_timeout(Duration::from_secs(10))
                .read_timeout(Duration::from_secs(30))
                .build()
                .expect("valid download HTTP client configuration"),
            storage,
            active_cancels: Arc::new(Mutex::new(HashMap::new())),
            pending_completions: Arc::default(),
            slots: Arc::new(Semaphore::new(MAX_CONCURRENT_DOWNLOADS)),
        }
    }

    pub(crate) fn list_downloads(&self, profile_id: &str) -> Result<Vec<DownloadItem>> {
        // If even the final retries fail, callers must still be able to resume
        // the orphaned row. Check registration and storage under the same lock
        // used by spawn_download to publish the queued row and worker.
        let active = self.active_cancels.lock().unwrap();
        let registry = self.storage.download_registry()?;
        let mut rows = self.storage.list_downloads(profile_id)?;
        for row in &mut rows {
            if matches!(
                row.status,
                DownloadStatus::Downloading | DownloadStatus::Queued
            ) && !active.contains_key(&row.id)
                && !registry.is_live(&row.id)?
            {
                row.status = DownloadStatus::Failed;
                row.error_message = Some(
                    "Download stopped before its status could be saved. Retry the download.".into(),
                );
            }
        }
        Ok(rows)
    }

    fn same_source(
        &self,
        row: &DownloadItem,
        url: &str,
        headers: &[(String, String)],
    ) -> Result<bool> {
        Ok(self
            .storage
            .download_resume_state(&row.id, &row.profile_id)?
            .is_some_and(|state| state.source_fingerprint == source_fingerprint(row, url, headers)))
    }

    pub(crate) fn enqueue(
        &self,
        item: &MediaItem,
        request: DownloadRequest,
        download_dir: PathBuf,
        owner: ProgressOwner,
        version_id: &str,
    ) -> Result<DownloadItem> {
        let profile_id = owner.profile_id.clone();
        let edition = scoped_download_id(&profile_id, &item.server_id, &item.id, version_id);
        let scoped = crate::storage::account_download_id(&edition, &owner);
        let rows = self.storage.list_downloads(&profile_id)?;
        let mut previous = rows.iter().find(|row| row.id == scoped).or_else(|| {
            rows.iter().find(|row| {
                row.progress_owner.as_ref() == Some(&owner)
                    && crate::storage::matches_download_edition(row, &edition)
            })
        });
        if previous.is_none()
            && let Some(legacy) = rows.iter().find(|row| row.id == edition)
        {
            let compatible = match &legacy.progress_owner {
                Some(saved) => *saved == owner,
                None => {
                    legacy.status != DownloadStatus::Completed
                        && self.same_source(legacy, &request.url, &request.headers)?
                }
            };
            if compatible {
                previous = Some(legacy);
            }
        }
        // Keep compatible v2 rows and their partial files in place. New downloads
        // get distinct files even for two users sharing the same server and profile.
        let id = previous.as_ref().map_or(scoped, |row| row.id.clone());
        let file_path = match previous.and_then(|row| row.local_path.clone()) {
            Some(path) if !self.storage.shared_download_path(&id, &path)? => PathBuf::from(path),
            _ => download_dir.join(download_filename(&item.title, &id)),
        };
        if let Some(directory) = file_path.parent() {
            std::fs::create_dir_all(directory)?;
        }

        let dl = DownloadItem {
            id: id.clone(),
            server_id: item.server_id.clone(),
            item_id: item.id.clone(),
            title: item.title.clone(),
            subtitle: item.subtitle.clone(),
            media_type: item.media_type,
            thumb_url: item.thumb_url.clone(),
            status: DownloadStatus::Queued,
            progress: 0.0,
            downloaded_bytes: 0,
            total_bytes: 0,
            local_path: Some(file_path.to_string_lossy().into_owned()),
            error_message: None,
            profile_id,
            version_id: Some(version_id.to_owned()),
            duration_ms: item.duration_ms,
            progress_owner: Some(owner),
        };
        self.register_request(dl, request, None)
    }

    pub(crate) fn retry(
        &self,
        mut row: DownloadItem,
        session: crate::PlaybackSessionInfo,
        duration_ms: i64,
        directory: PathBuf,
        mode: RetryMode,
        linked_source: Option<LinkedSource>,
    ) -> Result<DownloadItem> {
        let path = match &row.local_path {
            Some(path) if !self.storage.shared_download_path(&row.id, path)? => PathBuf::from(path),
            _ => directory.join(download_filename(&row.title, &row.id)),
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        row.local_path = Some(path.to_string_lossy().into_owned());
        row.progress_owner = session.progress_owner;
        row.version_id = Some(session.version_id);
        row.duration_ms = duration_ms;
        row.status = DownloadStatus::Queued;
        row.error_message = None;
        let headers = session
            .headers
            .into_iter()
            .map(|kv| (kv.key, kv.value))
            .collect();
        self.register_request(
            row,
            DownloadRequest {
                url: session.stream_url,
                headers,
                linked_source,
            },
            Some(mode),
        )
    }

    #[cfg(test)]
    fn spawn_download(
        &self,
        dl: DownloadItem,
        stream_url: String,
        headers: Vec<(String, String)>,
    ) -> Result<DownloadItem> {
        self.register_download(dl, stream_url, headers, None)
    }

    pub(crate) fn recover_completion(
        &self,
        selected: &DownloadItem,
    ) -> Result<Option<DownloadItem>> {
        let active = self.active_cancels.lock().unwrap();
        if active.contains_key(&selected.id)
            || !self
                .pending_completions
                .lock()
                .unwrap()
                .contains_key(&selected.id)
        {
            return Ok(None);
        }
        let registry = self.storage.download_registry()?;
        registry.require_idle(&selected.id)?;
        let Some(stored) = self
            .storage
            .list_downloads(&selected.profile_id)?
            .into_iter()
            .find(|row| row.id == selected.id)
        else {
            return Ok(None);
        };
        let Some(path) = &stored.local_path else {
            return Ok(None);
        };
        if stored.status == DownloadStatus::Completed
            || self.storage.shared_download_path(&stored.id, path)?
        {
            return Ok(None);
        }
        self.promote_verified(&stored, selected)
    }

    // Callers hold the registration lock and re-read the stored row so a
    // deletion, restart or ownership change cannot be undone by a late retry.
    fn promote_verified(
        &self,
        stored: &DownloadItem,
        selected: &DownloadItem,
    ) -> Result<Option<DownloadItem>> {
        let mut pending = self.pending_completions.lock().unwrap();
        let Some(verified) = pending.get(&stored.id) else {
            return Ok(None);
        };
        if !verified.matches(stored) || !verified.matches(selected) || !verified.file_is_current() {
            return Ok(None);
        }
        self.storage.upsert_download(&verified.item)?;
        let completed = verified.item.clone();
        pending.remove(&stored.id);
        Ok(Some(completed))
    }

    #[cfg(test)]
    fn register_download(
        &self,
        dl: DownloadItem,
        url: String,
        headers: Vec<(String, String)>,
        retry: Option<RetryMode>,
    ) -> Result<DownloadItem> {
        self.register_request(
            dl,
            DownloadRequest {
                url,
                headers,
                linked_source: None,
            },
            retry,
        )
    }

    fn register_request(
        &self,
        mut dl: DownloadItem,
        request: DownloadRequest,
        mut retry: Option<RetryMode>,
    ) -> Result<DownloadItem> {
        let DownloadRequest {
            url: stream_url,
            headers,
            linked_source,
        } = request;
        let (tx, mut rx) = watch::channel(DownloadControl::Running);
        let claim;
        {
            let mut active = self.active_cancels.lock().unwrap();
            if active.contains_key(&dl.id) {
                return Err(CinlumError::InvalidInput {
                    message: "This download is already queued or running.".into(),
                });
            }
            let mut registry = self.storage.download_registry()?;
            claim = registry.claim(&dl.id)?;
            // The resolved edition may have finished while metadata was loading.
            // Recheck under the worker registry lock before replacing its row.
            if let Some(existing) = self
                .storage
                .list_downloads(&dl.profile_id)?
                .into_iter()
                .find(|row| row.id == dl.id)
            {
                if retry.is_some() && existing.status == DownloadStatus::Completed {
                    return Err(CinlumError::InvalidInput {
                        message: "This download has already completed.".into(),
                    });
                }
                let reconnecting = retry.is_some()
                    && matches!(
                        existing.status,
                        DownloadStatus::Paused | DownloadStatus::Failed
                    )
                    && existing
                        .progress_owner
                        .as_ref()
                        .zip(dl.progress_owner.as_ref())
                        .is_some_and(|(saved, current)| {
                            crate::storage::legacy_plex_download_owner(saved, current)
                        });
                if existing.progress_owner.is_some()
                    && existing.progress_owner != dl.progress_owner
                    && !reconnecting
                {
                    return Err(CinlumError::InvalidInput {
                        message: "The download account changed. Please retry.".into(),
                    });
                }
                // Download on a detail page can select the same account/edition
                // as a previous transfer. It is not consent to discard that file.
                if retry.is_none()
                    && existing.status != DownloadStatus::Completed
                    && (dl.progress_owner.is_some()
                        || matches!(
                            existing.status,
                            DownloadStatus::Paused | DownloadStatus::Failed
                        ))
                {
                    retry = Some(RetryMode::Resume);
                }
                let adopting_legacy = (existing.progress_owner.is_none()
                    && dl.progress_owner.is_some())
                    || reconnecting;
                // A failed range request can leave bytes on disk even when the
                // last persisted counter was zero. Resume never replaces them.
                if retry.is_some() {
                    let metadata = match dl.local_path.as_deref().map(std::fs::metadata).transpose()
                    {
                        Ok(metadata) => metadata,
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                        Err(e) => return Err(e.into()),
                    };
                    if retry == Some(RetryMode::Resume)
                        && let Some(completed) = self.promote_verified(&existing, &dl)?
                    {
                        return Ok(completed);
                    }
                    let len = metadata.map_or(0, |m| m.len());
                    dl.total_bytes = existing.total_bytes;
                    if retry == Some(RetryMode::Resume)
                        && (len > 0 || existing.downloaded_bytes > 0)
                    {
                        let state = self
                            .storage
                            .download_resume_state(&dl.id, &dl.profile_id)?
                            .filter(|state| {
                                existing.local_path == dl.local_path
                                    && len > 0
                                    && len < state.total_bytes
                                    && valid_etag(&state.etag)
                                    && !state.prefix_sha256.is_empty()
                                    && !state.final_url_digest.is_empty()
                                    && state.source_fingerprint
                                        == source_fingerprint(&dl, &stream_url, &headers)
                            })
                            .ok_or_else(|| CinlumError::InvalidInput {
                                message: RESTART_REQUIRED.into(),
                            })?;
                        dl.total_bytes = state.total_bytes as i64;
                    }
                    dl.downloaded_bytes = len as i64;
                    dl.progress = if dl.total_bytes > 0 {
                        (len as f64 / dl.total_bytes as f64).min(1.0)
                    } else {
                        0.0
                    };
                }
                if retry != Some(RetryMode::Restart)
                    && adopting_legacy
                    && (existing.local_path != dl.local_path
                        || !self.same_source(&existing, &stream_url, &headers)?)
                {
                    return Err(CinlumError::InvalidInput {
                        message: RESTART_REQUIRED.into(),
                    });
                }
                if existing.status == DownloadStatus::Completed
                    && existing
                        .local_path
                        .as_deref()
                        .is_some_and(|path| Path::new(path).is_file())
                {
                    return Ok(existing);
                }
            } else if retry.is_some() {
                // cancel_and_delete holds this same registry lock through removal.
                return Err(CinlumError::NotFound {
                    message: "The download was deleted.".into(),
                });
            }
            if active.len() >= MAX_QUEUED_DOWNLOADS {
                return Err(CinlumError::InvalidInput {
                    message: "The download queue is full. Wait for a download to finish.".into(),
                });
            }
            self.storage.queue_download(&dl)?;
            active.insert(dl.id.clone(), tx);
        }
        let queued = dl.clone();
        let registration = DownloadRegistration {
            id: dl.id.clone(),
            active: Arc::downgrade(&self.active_cancels),
            claim,
        };

        let http = self.http.clone();
        let storage = self.storage.clone();
        let slots = self.slots.clone();
        let pending_completions = self.pending_completions.clone();

        tokio::spawn(async move {
            let worker = registration;
            let _permit = tokio::select! {
                biased;
                _ = rx.changed() => {
                    dl.status = DownloadStatus::Paused;
                    save_worker_status(&storage, &dl, &rx).await;
                    return;
                }
                permit = slots.acquire() => permit.expect("download semaphore is not closed"),
            };
            let path = match &dl.local_path {
                Some(p) => PathBuf::from(p),
                None => {
                    dl.status = DownloadStatus::Failed;
                    dl.error_message = Some("Download has no destination path.".into());
                    save_worker_status(&storage, &dl, &rx).await;
                    return;
                }
            };

            let mut existing_len = tokio::fs::metadata(&path)
                .await
                .map(|m| m.len())
                .unwrap_or(0);

            let fingerprint = source_fingerprint(&dl, &stream_url, &headers);
            let mut previous = match storage.download_resume_state(&dl.id, &dl.profile_id) {
                // Restart ignores the validator for the first request. The
                // old prefix remains resumable until a valid replacement opens.
                Ok(_) if retry == Some(RetryMode::Restart) => None,
                Ok(previous) => previous.filter(|state| {
                    state.source_fingerprint == fingerprint
                        && valid_etag(&state.etag)
                        && !state.final_url_digest.is_empty()
                        && existing_len > 0
                        && existing_len < state.total_bytes
                }),
                Err(error) => {
                    dl.status = DownloadStatus::Failed;
                    dl.error_message = Some(error.to_string());
                    save_worker_status(&storage, &dl, &rx).await;
                    return;
                }
            };
            let resume = retry == Some(RetryMode::Resume);
            if resume
                && (existing_len != dl.downloaded_bytes as u64
                    || (existing_len > 0 && previous.is_none()))
            {
                dl.status = DownloadStatus::Failed;
                dl.error_message = Some(RESTART_REQUIRED.into());
                save_worker_status(&storage, &dl, &rx).await;
                return;
            }
            dl.status = DownloadStatus::Downloading;
            save_worker_status(&storage, &dl, &rx).await;
            let mut last_persisted = tokio::time::Instant::now();
            let mut prefix = None;
            let mut hash = Sha256::new();
            loop {
                let requested_offset = previous.as_ref().map_or(0, |_| existing_len);
                if let Some(state) = &previous
                    && prefix.is_none()
                {
                    match open_download_prefix(
                        path.clone(),
                        requested_offset,
                        state.prefix_sha256.clone(),
                        rx.clone(),
                    )
                    .await
                    {
                        Ok(Some((handle, verified))) => {
                            prefix = Some(handle);
                            hash = verified;
                        }
                        Ok(None) => {
                            dl.status = DownloadStatus::Paused;
                            save_worker_status(&storage, &dl, &rx).await;
                            return;
                        }
                        Err(error) => {
                            dl.status = DownloadStatus::Failed;
                            dl.error_message = Some(error.to_string());
                            save_worker_status(&storage, &dl, &rx).await;
                            return;
                        }
                    }
                }

                let mut req = http
                    .get(&stream_url)
                    .header(header::ACCEPT_ENCODING, "identity");
                for (k, v) in &headers {
                    req = req.header(k, v);
                }
                if let Some(state) = &previous {
                    req = req
                        .header(header::RANGE, format!("bytes={}-", requested_offset))
                        .header(header::IF_RANGE, &state.etag);
                }

                let response = tokio::select! {
                    biased;
                    _ = rx.changed() => {
                        dl.status = DownloadStatus::Paused;
                        save_worker_status(&storage, &dl, &rx).await;
                        return;
                    }
                    response = async {
                        // Recheck after acquiring the slot, including every Range retry.
                        let _guard = match &linked_source {
                            Some((plex, server)) => Some(plex.recheck_mount(server).await?),
                            None => None,
                        };
                        req.send().await.map_err(CinlumError::from)
                    } => response,
                };
                let resp = match response {
                    Ok(r)
                        if resume
                            && requested_offset > 0
                            && (matches!(
                                r.status(),
                                StatusCode::OK | StatusCode::RANGE_NOT_SATISFIABLE
                            ) || (r.status() == StatusCode::PARTIAL_CONTENT
                                && previous.as_ref().is_some_and(|old| {
                                    old.final_url_digest != final_url_digest(r.url().as_str())
                                }))) =>
                    {
                        let _ = storage.set_download_resume_state(&dl.id, &dl.profile_id, None);
                        dl.status = DownloadStatus::Failed;
                        dl.error_message = Some(format!("HTTP {}. {RESTART_REQUIRED}", r.status()));
                        save_worker_status(&storage, &dl, &rx).await;
                        return;
                    }
                    Ok(r)
                        if previous.as_ref().is_some_and(|old| {
                            old.final_url_digest != final_url_digest(r.url().as_str())
                        }) && matches!(
                            r.status(),
                            StatusCode::PARTIAL_CONTENT | StatusCode::RANGE_NOT_SATISFIABLE
                        ) =>
                    {
                        // A redirect selected another resource. Never append its bytes
                        // to the old prefix, even when both resources share an ETag.
                        previous = None;
                        prefix = None;
                        if let Err(error) =
                            storage.set_download_resume_state(&dl.id, &dl.profile_id, None)
                        {
                            dl.status = DownloadStatus::Failed;
                            dl.error_message = Some(error.to_string());
                            save_worker_status(&storage, &dl, &rx).await;
                            return;
                        }
                        continue;
                    }
                    Ok(r) if r.status().is_success() => r,
                    Ok(r) => {
                        if requested_offset > 0 && r.status() == StatusCode::RANGE_NOT_SATISFIABLE {
                            let _ = storage.set_download_resume_state(&dl.id, &dl.profile_id, None);
                        }
                        dl.status = DownloadStatus::Failed;
                        dl.error_message = Some(format!("HTTP {}", r.status()));
                        save_worker_status(&storage, &dl, &rx).await;
                        return;
                    }
                    Err(e) => {
                        dl.status = DownloadStatus::Failed;
                        dl.error_message = Some(e.to_string());
                        save_worker_status(&storage, &dl, &rx).await;
                        return;
                    }
                };

                let plan = match response_plan(
                    resp.status(),
                    resp.headers(),
                    resp.content_length(),
                    requested_offset,
                    previous.as_ref(),
                ) {
                    Ok(plan) => plan,
                    Err(error) => {
                        if requested_offset > 0 {
                            let _ = storage.set_download_resume_state(&dl.id, &dl.profile_id, None);
                        }
                        dl.status = DownloadStatus::Failed;
                        dl.error_message = Some(error.to_string());
                        save_worker_status(&storage, &dl, &rx).await;
                        return;
                    }
                };
                let mut file = match open_download_destination(
                    &path,
                    plan.offset,
                    resume,
                    prefix.take(),
                    rx.clone(),
                    Some(worker.claim.clone()),
                )
                .await
                {
                    Ok(Some(f)) => f,
                    Ok(None) => {
                        dl.status = DownloadStatus::Paused;
                        save_worker_status(&storage, &dl, &rx).await;
                        return;
                    }
                    Err(e) => {
                        if requested_offset > 0 {
                            let _ = storage.set_download_resume_state(&dl.id, &dl.profile_id, None);
                        }
                        dl.status = DownloadStatus::Failed;
                        dl.error_message = Some(e.to_string());
                        save_worker_status(&storage, &dl, &rx).await;
                        return;
                    }
                };

                // A restart only replaces the verified file at open. Until
                // then a pause or failed request must leave it recoverable.
                pending_completions.lock().unwrap().remove(&dl.id);
                dl.total_bytes = plan.total_bytes.unwrap_or(0) as i64;
                dl.downloaded_bytes = plan.offset as i64;
                dl.progress = if dl.total_bytes > 0 {
                    dl.downloaded_bytes as f64 / dl.total_bytes as f64
                } else {
                    0.0
                };

                if plan.offset == 0 {
                    hash = Sha256::new();
                }
                let mut resume_state = plan
                    .etag
                    .as_ref()
                    .zip(plan.total_bytes.filter(|total| *total > 0))
                    .map(|(etag, total_bytes)| DownloadResumeState {
                        source_fingerprint: fingerprint.clone(),
                        final_url_digest: final_url_digest(resp.url().as_str()),
                        prefix_sha256: prefix_digest(&hash),
                        etag: etag.clone(),
                        total_bytes,
                    });
                // A fresh destination is now empty. Replace or clear the old
                // validator before writing any new bytes. An interruption here
                // leaves no prefix that could be resumed with a stale validator.
                if let Err(error) =
                    storage.set_download_resume_state(&dl.id, &dl.profile_id, resume_state.as_ref())
                {
                    dl.status = DownloadStatus::Failed;
                    dl.error_message = Some(error.to_string());
                    save_worker_status(&storage, &dl, &rx).await;
                    return;
                }

                let mut stream = resp.bytes_stream();

                loop {
                    let chunk = tokio::select! {
                        biased;
                        _ = rx.changed() => {
                            dl.status = DownloadStatus::Paused;
                            break;
                        }
                        chunk = stream.next() => chunk,
                    };
                    let Some(chunk_res) = chunk else { break };
                    match chunk_res {
                        Ok(chunk) => {
                            let next_length =
                                dl.downloaded_bytes.checked_add_unsigned(chunk.len() as u64);
                            if next_length.is_none_or(|length| {
                                plan.response_bytes
                                    .is_some_and(|expected| length as u64 - plan.offset > expected)
                                    || plan
                                        .total_bytes
                                        .is_some_and(|expected| length as u64 > expected)
                            }) {
                                let _ =
                                    storage.set_download_resume_state(&dl.id, &dl.profile_id, None);
                                resume_state = None;
                                dl.status = DownloadStatus::Failed;
                                dl.error_message = Some("The media response exceeded its declared length. Retry the download.".into());
                                break;
                            }
                            if let Err(e) = file.write_all(&chunk).await {
                                dl.status = DownloadStatus::Failed;
                                dl.error_message = Some(e.to_string());
                                break;
                            }
                            if resume_state.is_some() {
                                hash.update(&chunk);
                            }
                            dl.downloaded_bytes =
                                next_length.expect("the downloaded length was checked");
                            if dl.total_bytes > 0 {
                                dl.progress =
                                    (dl.downloaded_bytes as f64 / dl.total_bytes as f64).min(1.0);
                            }
                            if last_persisted.elapsed().as_millis() > 500 {
                                if let Err(error) = flush_download(
                                    &mut file,
                                    &storage,
                                    &dl,
                                    resume_state.as_mut(),
                                    &hash,
                                )
                                .await
                                {
                                    dl.status = DownloadStatus::Failed;
                                    dl.error_message = Some(error.to_string());
                                    break;
                                }
                                save_worker_status(&storage, &dl, &rx).await;
                                last_persisted = tokio::time::Instant::now();
                            }
                        }
                        Err(e) => {
                            dl.status = DownloadStatus::Failed;
                            dl.error_message = Some(e.without_url().to_string());
                            break;
                        }
                    }
                }

                // Tokio can finish write_all while a blocking write is still
                // pending. Drain it on every exit before releasing the claim.
                if let Err(error) =
                    flush_download(&mut file, &storage, &dl, resume_state.as_mut(), &hash).await
                {
                    dl.status = DownloadStatus::Failed;
                    dl.error_message = Some(error.to_string());
                }
                if dl.status != DownloadStatus::Downloading {
                    save_worker_status(&storage, &dl, &rx).await;
                    return;
                }

                let final_length = async {
                    let writer = file.into_std().await;
                    let destination = path.clone();
                    tokio::task::spawn_blocking(move || close_download(writer, &destination))
                        .await
                        .map_err(std::io::Error::other)?
                }
                .await;
                match final_length {
                    Ok((file_length, stamp))
                        if response_is_complete(&plan, dl.downloaded_bytes as u64, file_length) =>
                    {
                        dl.status = DownloadStatus::Completed;
                        dl.progress = 1.0;
                        if !save_worker_status(&storage, &dl, &rx).await
                            && let Some(stamp) = stamp
                        {
                            // Deletion retires this worker under the same watch
                            // guard before clearing pending results.
                            let state = rx.borrow();
                            if *state != DownloadControl::Deleted {
                                pending_completions
                                    .lock()
                                    .unwrap()
                                    .insert(dl.id.clone(), VerifiedCompletion { item: dl, stamp });
                            }
                        }
                        return;
                    }
                    Ok((file_length, stamp))
                        if response_body_matches(
                            &plan,
                            dl.downloaded_bytes as u64,
                            file_length,
                        ) && plan.total_bytes.is_some_and(|total| file_length < total)
                            && resume_state.is_some() =>
                    {
                        // A server may cap each 206. Advance only after flushing a
                        // complete, validated range, and keep the same If-Range.
                        existing_len = file_length;
                        prefix = stamp.map(|stamp| stamp.file);
                        previous = resume_state;
                        continue;
                    }
                    Ok((file_length, _)) => {
                        if file_length != dl.downloaded_bytes as u64 {
                            let _ = storage.set_download_resume_state(&dl.id, &dl.profile_id, None);
                        }
                        dl.status = DownloadStatus::Failed;
                        dl.error_message = Some("The media response ended before the complete file was received. Retry the download.".into());
                    }
                    Err(error) => {
                        dl.status = DownloadStatus::Failed;
                        dl.error_message = Some(error.to_string());
                    }
                }
                save_worker_status(&storage, &dl, &rx).await;
                break;
            }
        });
        Ok(queued)
    }

    pub fn pause(&self, download_id: &str, profile_id: &str) {
        let _ = self.pause_checked(download_id, profile_id);
    }

    pub fn pause_checked(&self, download_id: &str, profile_id: &str) -> Result<()> {
        // Registration and deletion also hold this lock. Never overwrite a
        // deletion signal, and report a worker that exited before the send.
        let active = self.active_cancels.lock().unwrap();
        if !self.storage.owns_download(download_id, profile_id)? {
            return Err(CinlumError::NotFound {
                message: "Download not found in this profile.".into(),
            });
        }
        let unavailable = || CinlumError::InvalidInput {
            message: "No running worker here can pause this download. Refresh Downloads.".into(),
        };
        let tx = active.get(download_id).ok_or_else(unavailable)?;
        if *tx.borrow() != DownloadControl::Running {
            return Err(unavailable());
        }
        tx.send(DownloadControl::Paused).map_err(|_| unavailable())
    }

    fn retire_worker(
        &self,
        tx: &watch::Sender<DownloadControl>,
        download_id: &str,
        profile_id: &str,
    ) -> Result<()> {
        // Persist a resumable state outside the deletion transaction. The watch
        // write lock excludes persist_download until the old worker is permanently
        // retired. Its registration still blocks replacements until it exits.
        let mut result = Ok(());
        tx.send_if_modified(|state| {
            result = self
                .storage
                .pause_download_for_deletion(download_id, profile_id);
            if result.is_err() {
                return false;
            }
            *state = DownloadControl::Deleted;
            true
        });
        result
    }

    pub(crate) fn delete_profile(&self, profile_id: &str) -> Result<()> {
        self.storage.require_deletable_profile(profile_id)?;
        let active = self.active_cancels.lock().unwrap();
        let registry = self.storage.download_registry()?;
        let rows = self.storage.list_downloads(profile_id)?;
        // Check foreign owners first so refusing deletion doesn't interrupt
        // any of this manager's own workers.
        for row in &rows {
            if !active.contains_key(&row.id) {
                registry.require_idle(&row.id)?;
            }
        }
        let link = self.storage.plex_link_lock(profile_id, true)?;
        for row in rows {
            if let Some(tx) = active.get(&row.id) {
                self.retire_worker(tx, &row.id, profile_id)?;
            }
        }
        let result = self
            .storage
            .delete_retired_profile(profile_id, &registry, link);
        // File removal can partially succeed even when SQL rolls back. Drop
        // handles to unlinked files, retaining retry evidence for survivors.
        self.pending_completions
            .lock()
            .unwrap()
            .retain(|_, verified| {
                verified.item.profile_id != profile_id
                    || (result.is_err() && verified.file_is_current())
            });
        result
    }

    pub fn cancel_and_delete(&self, download_id: &str, profile_id: &str) -> Result<()> {
        let active = self.active_cancels.lock().unwrap();
        let registry = self.storage.download_registry()?;
        if !self.storage.owns_download(download_id, profile_id)? {
            return Ok(());
        }
        if let Some(tx) = active.get(download_id) {
            self.retire_worker(tx, download_id, profile_id)?;
        } else {
            registry.require_idle(download_id)?;
        }
        let result = self
            .storage
            .remove_retired_download(download_id, profile_id, &registry);
        // An unlink can succeed even if committing the row deletion fails.
        let mut pending = self.pending_completions.lock().unwrap();
        if result.is_ok()
            || pending
                .get(download_id)
                .is_some_and(|verified| !verified.file_is_current())
        {
            pending.remove(download_id);
        }
        result
    }
}

impl Drop for DownloadManager {
    fn drop(&mut self) {
        // Workers only hold a Weak registry reference. Dropping all senders wakes
        // queued, header-waiting and body-waiting workers so they can close files.
        self.active_cancels.lock().unwrap().clear();
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    use crate::models::MediaType;
    use tokio::{io::AsyncReadExt, net::TcpListener, sync::oneshot, task::JoinHandle};

    struct Server {
        url: String,
        ready: Option<oneshot::Receiver<String>>,
        task: JoinHandle<()>,
    }

    impl Drop for Server {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    impl Server {
        async fn new(response: &'static [u8]) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/media", listener.local_addr().unwrap());
            let (ready, receive_ready) = oneshot::channel();
            let task = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0; 4096];
                let mut used = 0;
                while !request[..used]
                    .windows(4)
                    .any(|window| window == b"\r\n\r\n")
                {
                    let read = socket.read(&mut request[used..]).await.unwrap();
                    assert!(read > 0, "fixture expects a complete bounded HTTP request");
                    used += read;
                }
                if !response.is_empty() {
                    socket.write_all(response).await.unwrap();
                }
                let _ = ready.send(String::from_utf8_lossy(&request[..used]).to_ascii_lowercase());
                // Deliberately keep both headers and bodies capable of stalling.
                std::future::pending::<()>().await;
            });
            Self {
                url,
                ready: Some(receive_ready),
                task,
            }
        }

        async fn wait_ready(&mut self) -> String {
            tokio::time::timeout(Duration::from_secs(2), self.ready.take().unwrap())
                .await
                .unwrap()
                .unwrap()
        }
    }

    fn test_digest(bytes: &[u8]) -> String {
        crate::encoding::hex_lower(&Sha256::digest(bytes))
    }

    fn setup() -> (tempfile::TempDir, Arc<Storage>, DownloadManager) {
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(Storage::open(dir.path().join("downloads.sqlite3")).unwrap());
        let manager = DownloadManager::new(storage.clone());
        (dir, storage, manager)
    }

    fn item(dir: &std::path::Path, storage: &Storage, id: &str) -> DownloadItem {
        DownloadItem {
            id: id.into(),
            server_id: "server".into(),
            item_id: id.into(),
            title: "Media".into(),
            subtitle: None,
            media_type: MediaType::Movie,
            thumb_url: None,
            status: DownloadStatus::Queued,
            progress: 0.0,
            downloaded_bytes: 0,
            total_bytes: 0,
            local_path: Some(dir.join(format!("{id}.mkv")).to_string_lossy().into_owned()),
            error_message: None,
            profile_id: storage.active_profile().unwrap().id,
            version_id: None,
            duration_ms: 0,
            progress_owner: None,
        }
    }

    #[tokio::test]
    async fn queued_linked_download_rechecks_permission_after_acquiring_slot() {
        let (dir, storage, manager) = setup();
        let held = manager
            .slots
            .acquire_many(MAX_CONCURRENT_DOWNLOADS as u32)
            .await
            .unwrap();
        let account = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let file = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", file.local_addr().unwrap());
        let client = crate::clients::plex::PlexClient::with_fixture_proxy(&format!(
            "http://{}",
            account.local_addr().unwrap()
        ))
        .with_linked_member(|_| Ok(Some("member".into())));
        let source = serde_json::from_value(serde_json::json!({
            "id":"server","name":"Server","server_type":"Plex","base_url":base,
            "alternate_urls":[],"access_token":"fixture","machine_id":"id","is_owned":true,
            "is_online":true,"profile_id":"default","plex_linked":true
        }))
        .unwrap();
        let row = item(dir.path(), &storage, "linked");
        manager
            .register_request(
                row.clone(),
                DownloadRequest {
                    url: format!("{base}/media"),
                    headers: vec![],
                    linked_source: Some((Arc::new(client), source)),
                },
                None,
            )
            .unwrap();
        tokio::task::yield_now().await;
        assert!(
            tokio::time::timeout(Duration::from_millis(30), account.accept())
                .await
                .is_err()
        );
        drop(held);
        let (mut socket, _) = tokio::time::timeout(Duration::from_secs(3), account.accept())
            .await
            .unwrap()
            .unwrap();
        let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
        assert!(request.starts_with("GET http://account.invalid/api/v2/resources?"));
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]")
            .await
            .unwrap();
        wait_idle(&manager).await;
        assert_eq!(
            storage.list_downloads(&row.profile_id).unwrap()[0].status,
            DownloadStatus::Failed
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(30), file.accept())
                .await
                .is_err()
        );
    }

    async fn wait_idle(manager: &DownloadManager) {
        tokio::time::timeout(Duration::from_secs(2), async {
            while !manager.active_cancels.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    }

    #[test]
    fn completion_tracks_the_written_file_through_close_and_retry() {
        let (dir, storage, _) = setup();
        let mut dl = item(dir.path(), &storage, "final");
        dl.downloaded_bytes = 3;
        let path = PathBuf::from(dl.local_path.as_ref().unwrap());
        let other = dir.path().join("other.mkv");
        std::fs::write(&other, b"bad").unwrap();
        let open_writer = || {
            use std::io::Write;
            let mut writer = std::fs::File::create(&path).unwrap();
            writer.write_all(b"new").unwrap();
            writer
        };
        // A path resolving to a different file of the same length at close.
        assert!(close_download(open_writer(), &other).is_err());
        let (_, stamp) = close_download(open_writer(), &path).unwrap();
        let mut completed = VerifiedCompletion {
            item: dl,
            stamp: stamp.unwrap(),
        };
        assert!(completed.file_is_current());
        // Also reject a different file even if its length and timestamp agree.
        let replacement = std::fs::File::options().write(true).open(&other).unwrap();
        replacement.set_modified(completed.stamp.modified).unwrap();
        drop(replacement);
        completed.item.local_path = Some(other.to_string_lossy().into_owned());
        assert!(!completed.file_is_current());
    }

    #[tokio::test]
    async fn rejected_final_status_is_retryable_and_deleted_rows_stay_deleted() {
        let (dir, storage, manager) = setup();
        let mut dl = item(dir.path(), &storage, "final");
        dl.version_id = Some("edition".into());
        let db = rusqlite::Connection::open(dir.path().join("downloads.sqlite3")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER reject_final BEFORE UPDATE OF status ON downloads
            WHEN NEW.status='completed' BEGIN SELECT RAISE(ABORT,'fixture'); END;",
        )
        .unwrap();
        let server = Server::new(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nnew").await;
        manager
            .spawn_download(dl.clone(), server.url.clone(), vec![])
            .unwrap();
        wait_idle(&manager).await;
        assert_eq!(
            storage.list_downloads(&dl.profile_id).unwrap()[0].status,
            DownloadStatus::Downloading
        );
        let row = manager.list_downloads(&dl.profile_id).unwrap().remove(0);
        assert_eq!(row.status, DownloadStatus::Failed);
        assert!(row.error_message.is_some());
        let session = serde_json::from_value::<crate::PlaybackSessionInfo>(serde_json::json!({
            "stream_url":server.url, "version_id":"edition", "is_direct_play":true, "is_offline":false,
            "headers":[], "audio_streams":[], "subtitle_streams":[], "chapters":[], "markers":[], "resume_position_ms":0
        })).unwrap();
        let retry = || {
            manager.retry(
                row.clone(),
                session.clone(),
                0,
                dir.path().into(),
                RetryMode::Resume,
                None,
            )
        };
        assert!(retry().is_err()); // A failed manual retry retains the verified result.
        db.execute_batch("DROP TRIGGER reject_final").unwrap();
        drop(server);
        // A new manager sees exactly the same bytes, but owns no verification.
        assert!(
            DownloadManager::new(storage.clone())
                .retry(
                    row.clone(),
                    session.clone(),
                    0,
                    dir.path().into(),
                    RetryMode::Resume,
                    None
                )
                .is_err()
        );
        let finished = retry().unwrap();
        assert_eq!(finished.status, DownloadStatus::Completed);
        assert_eq!(finished.downloaded_bytes, 3);
        assert_eq!(finished.progress, 1.0);
        assert!(manager.active_cancels.lock().unwrap().is_empty());
        assert!(manager.pending_completions.lock().unwrap().is_empty());
        let (tx, rx) = watch::channel(DownloadControl::Running);
        assert_eq!(
            manager.list_downloads(&dl.profile_id).unwrap()[0].status,
            DownloadStatus::Completed
        );
        manager.retire_worker(&tx, &dl.id, &dl.profile_id).unwrap();
        manager.cancel_and_delete(&dl.id, &dl.profile_id).unwrap();
        save_worker_status(&storage, &finished, &rx).await;
        assert!(manager.list_downloads(&dl.profile_id).unwrap().is_empty());
    }

    #[tokio::test]
    async fn transient_completion_write_failure_retries_before_worker_exit() {
        let (dir, storage, _manager) = setup();
        let mut row = item(dir.path(), &storage, "transient");
        storage.upsert_download(&row).unwrap();
        let db = rusqlite::Connection::open(dir.path().join("downloads.sqlite3")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER reject_final BEFORE UPDATE OF status ON downloads
            WHEN NEW.status='completed' BEGIN SELECT RAISE(ABORT,'fixture'); END;",
        )
        .unwrap();
        row.status = DownloadStatus::Completed;
        let (_tx, rx) = watch::channel(DownloadControl::Running);
        let retry = save_worker_status(&storage, &row, &rx);
        let recover = async {
            tokio::task::yield_now().await;
            db.execute_batch("DROP TRIGGER reject_final").unwrap();
        };
        let (saved, ()) = tokio::join!(biased; retry, recover);
        assert!(saved);
        assert_eq!(
            storage.list_downloads(&row.profile_id).unwrap()[0].status,
            DownloadStatus::Completed
        );
    }

    #[tokio::test]
    async fn retry_registration_cannot_restore_a_deleted_selection() {
        let (dir, storage, manager) = setup();
        let mut row = item(dir.path(), &storage, "deleted");
        row.status = DownloadStatus::Paused;
        storage.upsert_download(&row).unwrap();
        manager.cancel_and_delete(&row.id, &row.profile_id).unwrap();
        for mode in [RetryMode::Resume, RetryMode::Restart] {
            assert!(matches!(
                manager.register_download(row.clone(), "http://fixture".into(), vec![], Some(mode)),
                Err(CinlumError::NotFound { .. })
            ));
        }
        assert!(manager.active_cancels.lock().unwrap().is_empty());
        assert!(storage.list_downloads(&row.profile_id).unwrap().is_empty());
    }

    #[tokio::test]
    async fn resume_of_owned_partial_requires_a_verified_source() {
        let (dir, storage, manager) = setup();
        let mut row = item(dir.path(), &storage, "partial");
        row.status = DownloadStatus::Paused;
        row.downloaded_bytes = 4;
        row.progress_owner = Some(ProgressOwner {
            profile_id: row.profile_id.clone(),
            server_id: row.server_id.clone(),
            account: "fixture".into(),
        });
        std::fs::write(row.local_path.as_ref().unwrap(), b"part").unwrap();
        storage.upsert_download(&row).unwrap();
        assert!(matches!(manager.register_download(
            row.clone(), "http://fixture/changed".into(), vec![], Some(RetryMode::Resume)
        ), Err(CinlumError::InvalidInput{ message }) if message.contains("Restart")));
        assert_eq!(
            storage.list_downloads(&row.profile_id).unwrap()[0].status,
            DownloadStatus::Paused
        );
        assert_eq!(std::fs::read(row.local_path.unwrap()).unwrap(), b"part");
    }

    #[tokio::test]
    async fn failed_restart_registration_preserves_the_resumable_prefix() {
        let (dir, storage, manager) = setup();
        let mut row = item(dir.path(), &storage, "rollback");
        row.status = DownloadStatus::Paused;
        row.downloaded_bytes = 3;
        std::fs::write(row.local_path.as_ref().unwrap(), b"old").unwrap();
        storage.upsert_download(&row).unwrap();
        let server = Server::new(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-5/6\r\nContent-Length: 3\r\nETag: \"a\"\r\n\r\nnew").await;
        storage
            .set_download_resume_state(
                &row.id,
                &row.profile_id,
                Some(&DownloadResumeState {
                    source_fingerprint: source_fingerprint(&row, &server.url, &[]),
                    final_url_digest: final_url_digest(&server.url),
                    prefix_sha256: test_digest(b"old"),
                    etag: "\"a\"".into(),
                    total_bytes: 6,
                }),
            )
            .unwrap();
        let db = rusqlite::Connection::open(dir.path().join("downloads.sqlite3")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER reject_queue BEFORE UPDATE ON downloads
            WHEN NEW.status='queued' BEGIN SELECT RAISE(ABORT,'fixture'); END;",
        )
        .unwrap();
        row.status = DownloadStatus::Queued;
        let register =
            |mode| manager.register_download(row.clone(), server.url.clone(), vec![], Some(mode));
        assert!(register(RetryMode::Restart).is_err());
        assert_eq!(
            storage.list_downloads(&row.profile_id).unwrap()[0].status,
            DownloadStatus::Paused
        );
        assert!(manager.active_cancels.lock().unwrap().is_empty());
        assert_eq!(
            storage
                .download_resume_state(&row.id, &row.profile_id)
                .unwrap()
                .unwrap()
                .etag,
            "\"a\""
        );
        db.execute_batch("DROP TRIGGER reject_queue").unwrap();
        register(RetryMode::Resume).unwrap();
        wait_idle(&manager).await;
        assert_eq!(
            storage.list_downloads(&row.profile_id).unwrap()[0].status,
            DownloadStatus::Completed
        );
        assert_eq!(std::fs::read(row.local_path.unwrap()).unwrap(), b"oldnew");
    }

    #[tokio::test]
    async fn empty_media_is_never_complete_and_declared_zero_does_not_truncate() {
        for (declared, body) in [
            (
                true,
                b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".as_slice(),
            ),
            (
                false,
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n".as_slice(),
            ),
        ] {
            let (dir, storage, manager) = setup();
            let row = item(dir.path(), &storage, "empty");
            let path = row.local_path.as_ref().unwrap();
            if declared {
                std::fs::write(path, b"old").unwrap();
            }
            let server = Server::new(body).await;
            manager
                .spawn_download(row.clone(), server.url.clone(), vec![])
                .unwrap();
            wait_idle(&manager).await;
            assert_eq!(
                storage.list_downloads(&row.profile_id).unwrap()[0].status,
                DownloadStatus::Failed
            );
            if declared {
                assert_eq!(std::fs::read(path).unwrap(), b"old");
            }
        }
    }

    #[tokio::test]
    async fn restart_keeps_verified_completion_until_destination_replacement() {
        for (response, replaces) in [
            (
                b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\n\r\n".as_slice(),
                false,
            ),
            (b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nnew", true),
        ] {
            let (dir, storage, manager) = setup();
            let mut row = item(dir.path(), &storage, "verified");
            row.status = DownloadStatus::Failed;
            storage.upsert_download(&row).unwrap();
            let path = Path::new(row.local_path.as_ref().unwrap());
            std::fs::write(path, b"old").unwrap();
            let file = std::fs::File::options().write(true).open(path).unwrap();
            let (_, stamp) = close_download(file, path).unwrap();
            let mut completed = row.clone();
            completed.status = DownloadStatus::Completed;
            completed.downloaded_bytes = 3;
            completed.total_bytes = 3;
            completed.progress = 1.0;
            manager.pending_completions.lock().unwrap().insert(
                row.id.clone(),
                VerifiedCompletion {
                    item: completed,
                    stamp: stamp.unwrap(),
                },
            );
            let server = Server::new(response).await;
            manager
                .register_download(
                    row.clone(),
                    server.url.clone(),
                    vec![],
                    Some(RetryMode::Restart),
                )
                .unwrap();
            wait_idle(&manager).await;
            if replaces {
                assert_eq!(std::fs::read(path).unwrap(), b"new");
            } else {
                assert_eq!(std::fs::read(path).unwrap(), b"old");
                let retry = manager.recover_completion(&row).unwrap().unwrap();
                assert_eq!(retry.status, DownloadStatus::Completed);
                assert_eq!(retry.downloaded_bytes, 3);
            }
            assert!(manager.pending_completions.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn restart_keeps_validator_until_replacement_and_omits_range_headers() {
        for (response, replaces) in [
            (b"".as_slice(), false),
            (b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n", false),
            (
                b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\n\r\n",
                false,
            ),
            (
                b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nETag: \"b\"\r\n\r\nnew",
                true,
            ),
        ] {
            let (dir, storage, manager) = setup();
            let mut dl = item(dir.path(), &storage, "restart");
            dl.status = DownloadStatus::Failed;
            let path = dl.local_path.as_ref().unwrap();
            std::fs::write(path, b"old").unwrap();
            storage.upsert_download(&dl).unwrap();
            let mut server = Server::new(response).await;
            storage
                .set_download_resume_state(
                    &dl.id,
                    &dl.profile_id,
                    Some(&DownloadResumeState {
                        source_fingerprint: source_fingerprint(&dl, &server.url, &[]),
                        final_url_digest: final_url_digest(&server.url),
                        prefix_sha256: test_digest(b"old"),
                        etag: "\"a\"".into(),
                        total_bytes: 6,
                    }),
                )
                .unwrap();
            let validator = || {
                storage
                    .download_resume_state(&dl.id, &dl.profile_id)
                    .unwrap()
                    .unwrap()
                    .etag
            };
            let queued = manager
                .register_download(
                    dl.clone(),
                    server.url.clone(),
                    vec![],
                    Some(RetryMode::Restart),
                )
                .unwrap();
            assert_eq!(queued.id, dl.id);
            assert_eq!(validator(), "\"a\"");
            let request = server.wait_ready().await;
            assert!(!request.contains("range:"));
            if response.is_empty() {
                manager.pause_checked(&dl.id, &dl.profile_id).unwrap();
            }
            wait_idle(&manager).await;
            if replaces {
                assert_eq!(std::fs::read(path).unwrap(), b"new");
                assert_eq!(validator(), "\"b\"");
            } else {
                assert_eq!(std::fs::read(path).unwrap(), b"old");
                assert_eq!(validator(), "\"a\"");
            }
        }
    }

    #[tokio::test]
    async fn restart_never_writes_new_bytes_under_an_old_validator() {
        let (dir, storage, manager) = setup();
        let dl = item(dir.path(), &storage, "validator");
        let path = dl.local_path.as_ref().unwrap();
        std::fs::write(path, b"old").unwrap();
        storage.upsert_download(&dl).unwrap();
        let server = Server::new(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nnew").await;
        storage
            .set_download_resume_state(
                &dl.id,
                &dl.profile_id,
                Some(&DownloadResumeState {
                    source_fingerprint: source_fingerprint(&dl, &server.url, &[]),
                    final_url_digest: final_url_digest(&server.url),
                    prefix_sha256: test_digest(b"old"),
                    etag: "\"a\"".into(),
                    total_bytes: 6,
                }),
            )
            .unwrap();
        let db = rusqlite::Connection::open(dir.path().join("downloads.sqlite3")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER reject_clear BEFORE DELETE ON download_resume
            BEGIN SELECT RAISE(ABORT,'fixture'); END;",
        )
        .unwrap();
        manager
            .register_download(
                dl.clone(),
                server.url.clone(),
                vec![],
                Some(RetryMode::Restart),
            )
            .unwrap();
        wait_idle(&manager).await;
        assert_eq!(
            storage.list_downloads(&dl.profile_id).unwrap()[0].status,
            DownloadStatus::Failed
        );
        assert!(std::fs::read(path).unwrap().is_empty());
    }

    #[tokio::test]
    async fn reconnecting_plex_resume_requires_matching_digest_and_partial_source() {
        let (dir, storage, manager) = setup();
        let mut row = item(dir.path(), &storage, "movie");
        let bare = ProgressOwner {
            profile_id: row.profile_id.clone(),
            server_id: row.server_id.clone(),
            account: "a".repeat(64),
        };
        let edition = scoped_download_id(&row.profile_id, &row.server_id, &row.item_id, "A");
        row.id = crate::storage::account_download_id(&edition, &bare);
        row.progress_owner = Some(bare.clone());
        row.version_id = Some("A".into());
        row.status = DownloadStatus::Paused;
        let path = row.local_path.clone().unwrap();
        std::fs::write(&path, b"old").unwrap();
        storage.upsert_download(&row).unwrap();
        let server = Server::new(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-5/6\r\nContent-Length: 3\r\nETag: \"a\"\r\n\r\nnew").await;
        storage
            .set_download_resume_state(
                &row.id,
                &row.profile_id,
                Some(&DownloadResumeState {
                    source_fingerprint: source_fingerprint(&row, &server.url, &[]),
                    final_url_digest: final_url_digest(&server.url),
                    prefix_sha256: test_digest(b"old"),
                    etag: "\"a\"".into(),
                    total_bytes: 6,
                }),
            )
            .unwrap();
        let retry = |digest: &str, url: &str| {
            let mut selected = row.clone();
            selected.progress_owner = Some(ProgressOwner {
                account: format!("manual-plex:{digest}"),
                ..bare.clone()
            });
            manager.register_download(selected, url.into(), vec![], Some(RetryMode::Resume))
        };
        assert!(retry(&"b".repeat(64), &server.url).is_err());
        assert!(retry(&bare.account, "http://different.invalid").is_err());
        retry(&bare.account, &server.url).unwrap();
        wait_idle(&manager).await;
        assert_eq!(std::fs::read(path).unwrap(), b"oldnew");
    }

    #[tokio::test]
    async fn ownerless_partial_requires_matching_source_before_reuse() {
        for same_source in [false, true] {
            let (dir, storage, manager) = setup();
            let mut legacy = item(dir.path(), &storage, "movie");
            legacy.id =
                scoped_download_id(&legacy.profile_id, &legacy.server_id, &legacy.item_id, "A");
            legacy.status = DownloadStatus::Paused;
            let path = legacy.local_path.as_ref().unwrap();
            std::fs::write(path, b"old").unwrap();
            storage.upsert_download(&legacy).unwrap();
            let server = if same_source {
                Server::new(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-5/6\r\nContent-Length: 3\r\nETag: \"a\"\r\n\r\nnew").await
            } else {
                Server::new(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nnew").await
            };
            storage
                .set_download_resume_state(
                    &legacy.id,
                    &legacy.profile_id,
                    Some(&DownloadResumeState {
                        source_fingerprint: source_fingerprint(
                            &legacy,
                            if same_source {
                                &server.url
                            } else {
                                "http://fixture/old"
                            },
                            &[],
                        ),
                        final_url_digest: final_url_digest(&server.url),
                        prefix_sha256: test_digest(b"old"),
                        etag: "\"a\"".into(),
                        total_bytes: 6,
                    }),
                )
                .unwrap();
            let provider: crate::ServerConnection = serde_json::from_value(serde_json::json!({
                "id":"server","name":"Server","server_type":"Plex","base_url":"http://localhost",
                "alternate_urls":[],"access_token":"fixture","machine_id":"id","is_owned":true,"is_online":true,"profile_id":"default"
            })).unwrap();
            let media = crate::clients::plex::parse_plex_item(
                &provider,
                &serde_json::json!({"ratingKey":"movie","title":"Media","type":"movie"}),
            );
            let queued = manager
                .enqueue(
                    &media,
                    DownloadRequest {
                        url: server.url.clone(),
                        headers: vec![],
                        linked_source: None,
                    },
                    dir.path().into(),
                    (&provider).into(),
                    "A",
                )
                .unwrap();
            wait_idle(&manager).await;
            assert_eq!(queued.id == legacy.id, same_source);
            assert_eq!(queued.local_path == legacy.local_path, same_source);
            assert_eq!(
                std::fs::read(queued.local_path.unwrap()).unwrap(),
                if same_source {
                    &b"oldnew"[..]
                } else {
                    &b"new"[..]
                }
            );
            if !same_source {
                assert_eq!(std::fs::read(path).unwrap(), b"old");
                let old = storage
                    .list_downloads(&legacy.profile_id)
                    .unwrap()
                    .into_iter()
                    .find(|row| row.id == legacy.id)
                    .unwrap();
                assert!(old.progress_owner.is_none());
                assert_eq!(old.status, DownloadStatus::Paused);
            }
        }
    }

    #[test]
    fn checked_pause_reports_missing_and_closed_workers() {
        let (dir, storage, manager) = setup();
        let dl = item(dir.path(), &storage, "no-worker");
        storage.upsert_download(&dl).unwrap();
        assert!(manager.pause_checked(&dl.id, &dl.profile_id).is_err());
        let (tx, rx) = watch::channel(DownloadControl::Running);
        drop(rx);
        manager
            .active_cancels
            .lock()
            .unwrap()
            .insert(dl.id.clone(), tx);
        assert!(manager.pause_checked(&dl.id, &dl.profile_id).is_err());
    }

    #[tokio::test]
    async fn another_instance_cannot_repair_replace_or_delete_live_workers() {
        const CHILD_DIRECTORY: &str = "CINLUM_TEST_DOWNLOAD_OBSERVER";
        let observe = |directory: &Path| {
            let other = Arc::new(Storage::open(directory.join("downloads.sqlite3")).unwrap());
            let manager = DownloadManager::new(other.clone());
            let profile = other.active_profile().unwrap().id;
            let rows = manager.list_downloads(&profile).unwrap();
            assert_eq!(rows.len(), 2);
            for row in rows {
                let expected = if row.item_id == "queued" {
                    DownloadStatus::Queued
                } else {
                    DownloadStatus::Downloading
                };
                assert_eq!(row.status, expected);
                assert!(manager.pause_checked(&row.id, &profile).is_err());
                assert!(manager.cancel_and_delete(&row.id, &profile).is_err());
                assert!(other.remove_download(&row.id, &profile).is_err());
                assert!(
                    manager
                        .register_download(
                            row,
                            "http://fixture".into(),
                            vec![],
                            Some(RetryMode::Restart)
                        )
                        .is_err()
                );
            }
            assert!(manager.delete_profile(&profile).is_err());
            assert!(other.delete_profile(&profile).is_err());
        };

        if let Some(directory) = std::env::var_os(CHILD_DIRECTORY) {
            observe(Path::new(&directory));
            return;
        }
        let (dir, storage, manager) = setup();
        let profile = storage
            .create_profile("other".into(), None, None, None)
            .unwrap();
        storage.switch_profile(&profile.id, None).unwrap();
        let mut server = Server::new(b"").await;
        let running = item(dir.path(), &storage, "running");
        let path = running.local_path.as_ref().unwrap();
        std::fs::write(path, b"partial").unwrap();
        manager
            .spawn_download(running.clone(), server.url.clone(), vec![])
            .unwrap();
        server.wait_ready().await;
        let permits = manager
            .slots
            .acquire_many((MAX_CONCURRENT_DOWNLOADS - 1) as u32)
            .await
            .unwrap();
        let queued = item(dir.path(), &storage, "queued");
        manager
            .spawn_download(queued.clone(), server.url.clone(), vec![])
            .unwrap();
        observe(dir.path());

        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        {
            // Run the same assertions in a fresh process with no shared Rust state.
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "services::downloads::lifecycle_tests::another_instance_cannot_repair_replace_or_delete_live_workers"])
                .env(CHILD_DIRECTORY, dir.path())
                .output().unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "{output:?}"
            );
        }
        assert_eq!(std::fs::read(path).unwrap(), b"partial");
        assert_eq!(storage.list_downloads(&profile.id).unwrap().len(), 2);
        let shared = storage.plex_link_lock(&profile.id, false).unwrap();
        assert!(manager.delete_profile(&profile.id).is_err());
        drop(shared);
        // Both workers must still be running and able to accept a pause.
        manager.pause_checked(&running.id, &profile.id).unwrap();
        manager.pause_checked(&queued.id, &profile.id).unwrap();
        drop(permits);
        wait_idle(&manager).await;
        assert!(
            storage
                .list_downloads(&profile.id)
                .unwrap()
                .iter()
                .all(|row| row.status == DownloadStatus::Paused)
        );
        manager.delete_profile(&profile.id).unwrap();
        assert!(!Path::new(path).exists());
        assert!(
            manager
                .spawn_download(running, server.url.clone(), vec![])
                .is_err()
        );
    }

    #[test]
    fn startup_recovers_only_released_download_claims_and_defers_live_cleanup() {
        let (dir, storage, _manager) = setup();
        let path = dir.path().join("downloads.sqlite3");
        let mut live = item(dir.path(), &storage, "live");
        live.id = scoped_download_id(&live.profile_id, &live.server_id, &live.item_id, "");
        let mut abandoned = item(dir.path(), &storage, "abandoned");
        abandoned.id = scoped_download_id(
            &abandoned.profile_id,
            &abandoned.server_id,
            &abandoned.item_id,
            "",
        );
        abandoned.status = DownloadStatus::Downloading;
        let claim = storage
            .download_registry()
            .unwrap()
            .claim(&live.id)
            .unwrap();
        let stale = storage
            .download_registry()
            .unwrap()
            .claim(&abandoned.id)
            .unwrap();
        storage.upsert_download(&live).unwrap();
        storage.upsert_download(&abandoned).unwrap();
        {
            // Model a terminated process leaving the unlocked file in place.
            let _registry = storage.download_registry().unwrap();
            drop(stale);
        }
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute(
            "INSERT INTO pending_profile_cleanup VALUES (?1,?2)",
            rusqlite::params![live.id, live.local_path],
        )
        .unwrap();
        let reopened = Storage::open(&path).unwrap();
        let rows = reopened.list_downloads(&live.profile_id).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows.iter().find(|row| row.id == live.id).unwrap().status,
            DownloadStatus::Queued
        );
        assert_eq!(
            rows.iter()
                .find(|row| row.id == abandoned.id)
                .unwrap()
                .status,
            DownloadStatus::Paused
        );
        drop(claim);
        let restarted = Storage::open(&path).unwrap();
        assert!(!restarted.owns_download(&live.id, &live.profile_id).unwrap());
        assert!(
            restarted
                .owns_download(&abandoned.id, &abandoned.profile_id)
                .unwrap()
        );
    }

    #[tokio::test]
    async fn pause_cancels_a_request_stalled_before_headers() {
        let (dir, storage, manager) = setup();
        let mut server = Server::new(b"").await;
        let dl = item(dir.path(), &storage, "headers");
        manager
            .spawn_download(dl.clone(), server.url.clone(), vec![])
            .unwrap();
        server.wait_ready().await;
        assert!(manager.pause_checked(&dl.id, "other-profile").is_err());
        manager.pause_checked(&dl.id, &dl.profile_id).unwrap();
        wait_idle(&manager).await;
        assert_eq!(
            storage.list_downloads(&dl.profile_id).unwrap()[0].status,
            DownloadStatus::Paused
        );
        assert_eq!(manager.slots.available_permits(), MAX_CONCURRENT_DOWNLOADS);
    }

    #[tokio::test]
    async fn delete_cancels_stalled_body_without_recreating_record_or_file() {
        let (dir, storage, manager) = setup();
        let mut server = Server::new(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nx").await;
        let dl = item(dir.path(), &storage, "body");
        manager
            .spawn_download(dl.clone(), server.url.clone(), vec![])
            .unwrap();
        server.wait_ready().await;
        tokio::time::timeout(Duration::from_secs(2), async {
            while !std::path::Path::new(dl.local_path.as_ref().unwrap()).exists() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        manager.cancel_and_delete(&dl.id, &dl.profile_id).unwrap();
        wait_idle(&manager).await;
        assert!(storage.list_downloads(&dl.profile_id).unwrap().is_empty());
        assert!(!std::path::Path::new(dl.local_path.as_ref().unwrap()).exists());
    }

    #[tokio::test]
    async fn resolved_completed_edition_is_reused_unless_file_is_missing() {
        let (dir, storage, manager) = setup();
        let mut queued = item(dir.path(), &storage, "edition");
        queued.id = scoped_download_id(&queued.profile_id, &queued.server_id, &queued.item_id, "A");
        let mut completed = queued.clone();
        completed.status = DownloadStatus::Completed;
        let path = completed.local_path.as_ref().unwrap();
        std::fs::write(path, b"keep").unwrap();
        storage.upsert_download(&completed).unwrap();
        let server = Server::new(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nnew").await;
        let result = manager
            .spawn_download(queued.clone(), server.url.clone(), vec![])
            .unwrap();
        assert_eq!(result.status, DownloadStatus::Completed);
        assert!(manager.active_cancels.lock().unwrap().is_empty());
        assert_eq!(std::fs::read(path).unwrap(), b"keep");
        std::fs::remove_file(path).unwrap();
        let retry = manager
            .spawn_download(queued, server.url.clone(), vec![])
            .unwrap();
        assert_eq!(retry.status, DownloadStatus::Queued);
        wait_idle(&manager).await;
        assert_eq!(std::fs::read(path).unwrap(), b"new");
    }

    #[tokio::test]
    async fn duplicate_enqueue_does_not_replace_the_active_cancellation_handle() {
        let (dir, storage, manager) = setup();
        let mut server = Server::new(b"").await;
        let dl = item(dir.path(), &storage, "duplicate");
        manager
            .spawn_download(dl.clone(), server.url.clone(), vec![])
            .unwrap();
        server.wait_ready().await;
        assert!(
            manager
                .spawn_download(dl.clone(), server.url.clone(), vec![])
                .is_err()
        );
        manager.pause(&dl.id, &dl.profile_id);
        wait_idle(&manager).await;
        assert_eq!(storage.list_downloads(&dl.profile_id).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn dropping_manager_releases_stalled_workers_and_database() {
        let (dir, storage, manager) = setup();
        let mut server = Server::new(b"").await;
        manager
            .spawn_download(
                item(dir.path(), &storage, "drop"),
                server.url.clone(),
                vec![],
            )
            .unwrap();
        server.wait_ready().await;
        let weak_storage = Arc::downgrade(&storage);
        drop(manager);
        drop(storage);
        tokio::time::timeout(Duration::from_secs(2), async {
            while weak_storage.upgrade().is_some() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn profile_deletion_stops_workers_preserves_shared_files_and_blocks_late_open() {
        let (dir, storage, manager) = setup();
        let mut server = Server::new(b"").await;
        let original = item(dir.path(), &storage, "original");
        storage.upsert_download(&original).unwrap();
        std::fs::write(original.local_path.as_ref().unwrap(), b"keep").unwrap();
        assert!(manager.delete_profile(&original.profile_id).is_err());
        let profile = storage
            .create_profile("other".into(), None, None, None)
            .unwrap();
        let mut shared = item(dir.path(), &storage, "shared");
        shared.profile_id = profile.id.clone();
        shared.status = DownloadStatus::Completed;
        shared.local_path = original.local_path.clone();
        storage.upsert_download(&shared).unwrap();
        let mut dl = item(dir.path(), &storage, "running");
        dl.profile_id = profile.id.clone();
        manager
            .spawn_download(dl.clone(), server.url.clone(), vec![])
            .unwrap();
        server.wait_ready().await;
        let permits = manager
            .slots
            .acquire_many((MAX_CONCURRENT_DOWNLOADS - 1) as u32)
            .await
            .unwrap();
        let mut queued = item(dir.path(), &storage, "queued");
        queued.profile_id = profile.id.clone();
        manager
            .spawn_download(queued.clone(), server.url.clone(), vec![])
            .unwrap();
        tokio::task::yield_now().await;
        assert_eq!(manager.slots.available_permits(), 0);
        let mut finished = item(dir.path(), &storage, "complete");
        finished.profile_id = profile.id.clone();
        finished.status = DownloadStatus::Completed;
        std::fs::write(finished.local_path.as_ref().unwrap(), b"completed").unwrap();
        storage.upsert_download(&finished).unwrap();
        let control = manager.active_cancels.lock().unwrap()[&dl.id].subscribe();
        manager.delete_profile(&profile.id).unwrap();
        drop(permits);
        wait_idle(&manager).await;
        assert!(!Path::new(queued.local_path.as_ref().unwrap()).exists());
        assert!(!Path::new(finished.local_path.as_ref().unwrap()).exists());
        let path = Path::new(dl.local_path.as_ref().unwrap());
        assert!(
            open_download_destination(path, 0, false, None, control.clone(), None)
                .await
                .is_err()
        );
        persist_download(&storage, &dl, &control).unwrap();
        assert!(storage.list_downloads(&profile.id).unwrap().is_empty());
        assert!(!path.exists());
        assert_eq!(
            std::fs::read(original.local_path.unwrap()).unwrap(),
            b"keep"
        );
    }

    #[tokio::test]
    async fn profile_delete_rollback_leaves_running_and_queued_downloads_retryable() {
        let (dir, storage, manager) = setup();
        let profile = storage
            .create_profile("other".into(), None, None, None)
            .unwrap();
        let mut stalled = Server::new(b"").await;
        let mut running = item(dir.path(), &storage, "running");
        running.profile_id = profile.id.clone();
        manager
            .spawn_download(running.clone(), stalled.url.clone(), vec![])
            .unwrap();
        stalled.wait_ready().await;
        let stale = manager.active_cancels.lock().unwrap()[&running.id].subscribe();
        let permits = manager
            .slots
            .acquire_many((MAX_CONCURRENT_DOWNLOADS - 1) as u32)
            .await
            .unwrap();
        let mut queued = item(dir.path(), &storage, "queued");
        queued.profile_id = profile.id.clone();
        manager
            .spawn_download(queued.clone(), stalled.url.clone(), vec![])
            .unwrap();
        tokio::task::yield_now().await;
        let mut complete = item(dir.path(), &storage, "complete");
        complete.profile_id = profile.id.clone();
        complete.status = DownloadStatus::Completed;
        std::fs::write(complete.local_path.as_ref().unwrap(), b"keep").unwrap();
        storage.upsert_download(&complete).unwrap();
        let status = |id: &str| {
            storage
                .list_downloads(&profile.id)
                .unwrap()
                .into_iter()
                .find(|row| row.id == id)
                .unwrap()
                .status
        };
        assert_eq!(status(&running.id), DownloadStatus::Downloading);
        assert_eq!(status(&queued.id), DownloadStatus::Queued);

        let db = rusqlite::Connection::open(dir.path().join("downloads.sqlite3")).unwrap();
        db.execute_batch("CREATE TRIGGER reject_cleanup BEFORE DELETE ON profiles BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
        assert!(manager.delete_profile(&profile.id).is_err());
        assert_eq!(status(&running.id), DownloadStatus::Paused);
        assert_eq!(status(&queued.id), DownloadStatus::Paused);
        assert_eq!(status(&complete.id), DownloadStatus::Completed);
        assert_eq!(
            std::fs::read(complete.local_path.as_ref().unwrap()).unwrap(),
            b"keep"
        );
        assert!(*stale.borrow() == DownloadControl::Deleted);
        // Retirement keeps the registration until the old worker has exited.
        assert!(
            manager
                .spawn_download(running.clone(), stalled.url.clone(), vec![])
                .is_err()
        );
        drop(permits);
        wait_idle(&manager).await;
        db.execute_batch("DROP TRIGGER reject_cleanup").unwrap();

        for row in [&running, &queued] {
            let fresh = Server::new(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nnew").await;
            manager
                .spawn_download(row.clone(), fresh.url.clone(), vec![])
                .unwrap();
            wait_idle(&manager).await;
            persist_download(&storage, &running, &stale).unwrap();
            assert_eq!(status(&row.id), DownloadStatus::Completed);
            assert_eq!(
                std::fs::read(row.local_path.as_ref().unwrap()).unwrap(),
                b"new"
            );
        }
        manager.delete_profile(&profile.id).unwrap();
        assert!(storage.list_downloads(&profile.id).unwrap().is_empty());
    }

    #[tokio::test]
    async fn failed_pause_write_leaves_the_worker_controllable() {
        let (dir, storage, manager) = setup();
        let mut stalled = Server::new(b"").await;
        let mut dl = item(dir.path(), &storage, "running");
        dl.profile_id = storage
            .create_profile("other".into(), None, None, None)
            .unwrap()
            .id;
        manager
            .spawn_download(dl.clone(), stalled.url.clone(), vec![])
            .unwrap();
        stalled.wait_ready().await;
        let control = manager.active_cancels.lock().unwrap()[&dl.id].subscribe();
        let db = rusqlite::Connection::open(dir.path().join("downloads.sqlite3")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER reject_pause BEFORE UPDATE OF status ON downloads
            WHEN NEW.status='paused' BEGIN SELECT RAISE(ABORT,'fixture'); END;",
        )
        .unwrap();
        assert!(manager.delete_profile(&dl.profile_id).is_err());
        assert!(*control.borrow() == DownloadControl::Running);
        db.execute_batch("DROP TRIGGER reject_pause").unwrap();
        manager.pause(&dl.id, &dl.profile_id);
        wait_idle(&manager).await;
        assert_eq!(
            storage.list_downloads(&dl.profile_id).unwrap()[0].status,
            DownloadStatus::Paused
        );
    }

    #[test]
    fn profile_cleanup_rolls_back_all_rows_together_and_retries() {
        let (dir, storage, manager) = setup();
        let profile = storage
            .create_profile("other".into(), None, None, None)
            .unwrap();
        let mut first = item(dir.path(), &storage, "first");
        first.profile_id = profile.id.clone();
        let mut second = item(dir.path(), &storage, "second");
        second.profile_id = profile.id.clone();
        for row in [&first, &second] {
            storage.upsert_download(row).unwrap();
            std::fs::write(row.local_path.as_ref().unwrap(), b"fixture").unwrap();
        }
        let db = rusqlite::Connection::open(dir.path().join("downloads.sqlite3")).unwrap();
        for sql in [
            "INSERT INTO home_cache(profile_id,server_id,json) VALUES(?1,'server','{}')",
            "INSERT INTO library_cache(profile_id,server_id,cache_key,json,bytes,saved_at,accessed_at) VALUES(?1,'server','key','{}',2,1,1)",
            "INSERT INTO sync_rules(id,server_id,item_id,title,profile_id) VALUES('rule','server','item','Title',?1)",
            "INSERT INTO offline_watch_queue(profile_id,server_id,item_id,position_ms,is_watched,updated_at) VALUES(?1,'server','item',100,0,1)",
            "INSERT INTO scoped_track_prefs(profile_id,item_key) VALUES(?1,'key')",
            "INSERT INTO recent_watch_rooms(profile_id,code,last_joined_epoch) VALUES(?1,'ABCDEF',1)",
        ] {
            db.execute(sql, [&profile.id]).unwrap();
        }
        db.execute_batch("CREATE TRIGGER reject_cleanup BEFORE DELETE ON profiles BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
        assert!(manager.delete_profile(&profile.id).is_err());
        let check = |present: bool| {
            assert_eq!(
                storage.list_downloads(&profile.id).unwrap().len(),
                if present { 2 } else { 0 }
            );
            for row in [&first, &second] {
                assert_eq!(
                    Path::new(row.local_path.as_ref().unwrap()).exists(),
                    present
                );
            }
            for table in [
                "home_cache",
                "library_cache",
                "sync_rules",
                "offline_watch_queue",
                "scoped_track_prefs",
                "recent_watch_rooms",
            ] {
                assert_eq!(
                    db.query_row(
                        &format!("SELECT count(*) FROM {table} WHERE profile_id=?1"),
                        [&profile.id],
                        |r| r.get::<_, i64>(0)
                    )
                    .unwrap(),
                    i64::from(present),
                    "{table}"
                );
            }
        };
        check(true);
        db.execute_batch("DROP TRIGGER reject_cleanup").unwrap();
        let scope = crate::services::library_cache::LibraryCacheScope {
            profile_id: profile.id.clone(),
            server_id: "server".into(),
            key: "key".into(),
        };
        let revision = storage.library_cache_revision(&scope);
        manager.delete_profile(&profile.id).unwrap();
        assert_eq!(
            storage
                .save_library_if_current(
                    &scope,
                    &crate::LibraryPage {
                        items: vec![],
                        total_count: Some(0)
                    },
                    42,
                    revision
                )
                .unwrap(),
            None
        );
        check(false);
    }

    fn remember_completion(manager: &DownloadManager, row: &DownloadItem) {
        let path = Path::new(row.local_path.as_ref().unwrap());
        std::fs::write(path, b"done").unwrap();
        let writer = std::fs::File::options().write(true).open(path).unwrap();
        let (_, stamp) = close_download(writer, path).unwrap();
        let mut completed = row.clone();
        completed.status = DownloadStatus::Completed;
        completed.downloaded_bytes = 4;
        completed.total_bytes = 4;
        completed.progress = 1.0;
        manager.pending_completions.lock().unwrap().insert(
            row.id.clone(),
            VerifiedCompletion {
                item: completed,
                stamp: stamp.unwrap(),
            },
        );
    }

    #[test]
    fn partial_profile_cleanup_releases_removed_stamps_and_recovers_survivors() {
        let (dir, storage, manager) = setup();
        let profile = storage
            .create_profile("other".into(), None, None, None)
            .unwrap();
        let pending = |id: &str, profile_id: &str| {
            let mut row = item(dir.path(), &storage, id);
            row.profile_id = profile_id.into();
            row.status = DownloadStatus::Failed;
            storage.upsert_download(&row).unwrap();
            remember_completion(&manager, &row);
            row
        };
        let removed = pending("a-removed", &profile.id);
        let survivor = pending("c-survivor", &profile.id);
        let other = pending("other", &storage.active_profile().unwrap().id);
        let mut blocker = item(dir.path(), &storage, "b-blocker");
        blocker.profile_id = profile.id.clone();
        storage.upsert_download(&blocker).unwrap();
        std::fs::create_dir(blocker.local_path.unwrap()).unwrap();

        assert!(manager.delete_profile(&profile.id).is_err());
        assert!(
            !manager
                .pending_completions
                .lock()
                .unwrap()
                .contains_key(&removed.id)
        );
        assert!(!Path::new(removed.local_path.as_ref().unwrap()).exists());
        for row in [survivor, other] {
            let recovered = manager.recover_completion(&row).unwrap().unwrap();
            assert_eq!(recovered.status, DownloadStatus::Completed);
            assert_eq!(recovered.downloaded_bytes, 4);
        }
    }

    #[test]
    fn partial_cleanup_commits_only_missing_files_and_retains_shared_rows() {
        let (dir, storage, manager) = setup();
        let profile = storage
            .create_profile("other".into(), None, None, None)
            .unwrap();
        let mut first = item(dir.path(), &storage, "a-first");
        first.status = DownloadStatus::Completed;
        first.profile_id = profile.id.clone();
        let mut failed = first.clone();
        failed.id = "b-failed".into();
        failed.local_path = Some(dir.path().join("b-failed").to_string_lossy().into());
        let mut shared = first.clone();
        shared.id = "shared".into();
        shared.local_path = Some(dir.path().join("shared").to_string_lossy().into());
        let mut other = shared.clone();
        other.id = "other".into();
        other.profile_id = storage.active_profile().unwrap().id;
        for row in [&first, &failed, &shared, &other] {
            storage.upsert_download(row).unwrap();
        }
        let first_path = first.local_path.as_ref().unwrap();
        let failed_path = failed.local_path.as_ref().unwrap();
        let shared_path = shared.local_path.as_ref().unwrap();
        std::fs::write(first_path, b"first").unwrap();
        std::fs::create_dir(failed_path).unwrap();
        std::fs::write(shared_path, b"shared").unwrap();
        assert!(manager.delete_profile(&profile.id).is_err());
        assert!(!Path::new(first_path).exists());
        assert!(!storage.owns_download(&first.id, &profile.id).unwrap());
        assert!(storage.owns_download(&failed.id, &profile.id).unwrap());
        assert!(storage.owns_download(&shared.id, &profile.id).unwrap());
        assert!(
            storage
                .list_profiles()
                .unwrap()
                .iter()
                .any(|p| p.id == profile.id)
        );
        std::fs::remove_dir(failed_path).unwrap();
        manager.delete_profile(&profile.id).unwrap();
        assert!(storage.list_downloads(&profile.id).unwrap().is_empty());
        assert_eq!(std::fs::read(shared_path).unwrap(), b"shared");
        assert!(storage.owns_download(&other.id, &other.profile_id).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn inconclusive_cleanup_check_is_retried_on_reopen() {
        let (dir, storage, manager) = setup();
        let blocker = dir.path().join("not-a-directory");
        std::fs::write(&blocker, b"fixture").unwrap();
        let row = item(&blocker, &storage, "missing");
        storage.upsert_download(&row).unwrap();
        let path = dir.path().join("downloads.sqlite3");
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute(
            "INSERT INTO pending_profile_cleanup VALUES (?1,?2)",
            rusqlite::params![row.id, row.local_path],
        )
        .unwrap();
        drop(manager);
        drop(storage);
        let reopened = Storage::open(&path).unwrap();
        assert_eq!(reopened.list_downloads(&row.profile_id).unwrap().len(), 1);
        let markers = || {
            db.query_row("SELECT count(*) FROM pending_profile_cleanup", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
        };
        assert_eq!(markers(), 1);
        drop(reopened);
        std::fs::remove_file(blocker).unwrap();
        let reopened = Storage::open(&path).unwrap();
        assert!(reopened.list_downloads(&row.profile_id).unwrap().is_empty());
        assert_eq!(markers(), 0);
    }

    #[test]
    fn restart_reconciles_interrupted_profile_cleanup_without_unlinking_survivors() {
        let (dir, storage, manager) = setup();
        let profile = storage
            .create_profile("other".into(), None, None, None)
            .unwrap();
        let db_path = dir.path().join("downloads.sqlite3");
        let db = rusqlite::Connection::open(&db_path).unwrap();
        for name in ["gone", "survived"] {
            let mut dl = item(dir.path(), &storage, name);
            dl.profile_id = profile.id.clone();
            dl.status = DownloadStatus::Completed;
            storage.upsert_download(&dl).unwrap();
            db.execute(
                "INSERT INTO pending_profile_cleanup VALUES (?1,?2)",
                rusqlite::params![dl.id, dl.local_path],
            )
            .unwrap();
            if name == "survived" {
                std::fs::write(dl.local_path.unwrap(), b"kept").unwrap();
            }
        }
        drop(db);
        drop(manager);
        drop(storage);
        let reopened = Storage::open(db_path).unwrap();
        let remaining = reopened.list_downloads(&profile.id).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].item_id, "survived");
        assert_eq!(
            std::fs::read(remaining[0].local_path.as_ref().unwrap()).unwrap(),
            b"kept"
        );
    }

    #[test]
    fn single_download_cleanup_survives_failed_commit_and_reconciliation() {
        let (dir, storage, manager) = setup();
        let mut dl = item(dir.path(), &storage, "one");
        dl.status = DownloadStatus::Completed;
        let path = dl.local_path.as_ref().unwrap();
        storage.upsert_download(&dl).unwrap();
        remember_completion(&manager, &dl);
        let database = dir.path().join("downloads.sqlite3");
        let db = rusqlite::Connection::open(&database).unwrap();
        // Fail at COMMIT, after the unlink. Also block immediate reconciliation
        // to exercise the journal that must survive until the next open.
        db.execute_batch(
            "CREATE TABLE deferred_failure(id TEXT REFERENCES downloads(id) DEFERRABLE INITIALLY DEFERRED);
             CREATE TRIGGER reject_commit AFTER DELETE ON downloads BEGIN
                 INSERT INTO deferred_failure VALUES(OLD.id);
             END;",
        ).unwrap();
        assert!(manager.cancel_and_delete(&dl.id, &dl.profile_id).is_err());
        assert!(!Path::new(path).exists());
        assert!(manager.pending_completions.lock().unwrap().is_empty());
        assert!(storage.owns_download(&dl.id, &dl.profile_id).unwrap());
        let markers = || {
            db.query_row("SELECT count(*) FROM pending_profile_cleanup", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
        };
        assert_eq!(markers(), 1);
        drop(manager);
        drop(storage);
        db.execute_batch("DROP TRIGGER reject_commit").unwrap();
        let reopened = Storage::open(database).unwrap();
        assert!(reopened.list_downloads(&dl.profile_id).unwrap().is_empty());
        assert_eq!(markers(), 0);
    }

    #[test]
    fn failed_single_deletion_keeps_only_current_completion_handles() {
        let (dir, storage, manager) = setup();
        let db = rusqlite::Connection::open(dir.path().join("downloads.sqlite3")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER reject_delete BEFORE DELETE ON downloads
            BEGIN SELECT RAISE(ABORT, 'fixture'); END;",
        )
        .unwrap();
        for changed in [false, true] {
            let mut row = item(
                dir.path(),
                &storage,
                if changed { "changed" } else { "current" },
            );
            row.status = DownloadStatus::Failed;
            storage.upsert_download(&row).unwrap();
            remember_completion(&manager, &row);
            if changed {
                std::fs::write(row.local_path.as_ref().unwrap(), b"different").unwrap();
            }
            assert!(manager.cancel_and_delete(&row.id, &row.profile_id).is_err());
            assert_eq!(
                manager
                    .pending_completions
                    .lock()
                    .unwrap()
                    .contains_key(&row.id),
                !changed
            );
            assert_eq!(
                manager.recover_completion(&row).unwrap().is_some(),
                !changed
            );
        }
    }

    #[test]
    fn single_download_unlink_failure_preserves_retryable_row() {
        let (dir, storage, manager) = setup();
        let dl = item(dir.path(), &storage, "one");
        let path = dl.local_path.as_ref().unwrap();
        std::fs::create_dir(path).unwrap();
        storage.upsert_download(&dl).unwrap();
        assert!(manager.cancel_and_delete(&dl.id, &dl.profile_id).is_err());
        assert!(storage.owns_download(&dl.id, &dl.profile_id).unwrap());
        std::fs::remove_dir(path).unwrap();
        std::fs::write(path, b"retry").unwrap();
        manager.cancel_and_delete(&dl.id, &dl.profile_id).unwrap();
        assert!(!storage.owns_download(&dl.id, &dl.profile_id).unwrap());
        assert!(!Path::new(path).exists());
    }

    #[test]
    fn removal_failure_keeps_retryable_profile_and_download() {
        let (dir, storage, manager) = setup();
        let mut dl = item(dir.path(), &storage, "retry");
        dl.profile_id = storage
            .create_profile("retry".into(), None, None, None)
            .unwrap()
            .id;
        let path = dl.local_path.clone().unwrap();
        std::fs::create_dir(&path).unwrap();
        storage.upsert_download(&dl).unwrap();
        assert!(manager.delete_profile(&dl.profile_id).is_err());
        assert!(storage.owns_download(&dl.id, &dl.profile_id).unwrap());
        assert!(
            storage
                .list_profiles()
                .unwrap()
                .iter()
                .any(|p| p.id == dl.profile_id)
        );
        std::fs::remove_dir(path).unwrap();
        manager.delete_profile(&dl.profile_id).unwrap();
        assert!(!storage.owns_download(&dl.id, &dl.profile_id).unwrap());
    }

    #[tokio::test]
    async fn restart_keeps_partial_and_range_rejection_clears_validator() {
        let (dir, storage, manager) = setup();
        let mut server =
            Server::new(b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\n\r\n").await;
        let mut dl = item(dir.path(), &storage, "resume");
        dl.id = scoped_download_id(&dl.profile_id, &dl.server_id, &dl.item_id, "cut");
        dl.status = DownloadStatus::Downloading;
        std::fs::write(dl.local_path.as_ref().unwrap(), b"part").unwrap();
        storage.upsert_download(&dl).unwrap();
        storage
            .set_download_resume_state(
                &dl.id,
                &dl.profile_id,
                Some(&DownloadResumeState {
                    source_fingerprint: source_fingerprint(&dl, &server.url, &[]),
                    final_url_digest: final_url_digest(&server.url),
                    prefix_sha256: test_digest(b"part"),
                    etag: "\"etag\"".into(),
                    total_bytes: 10,
                }),
            )
            .unwrap();
        drop(manager);
        drop(storage);
        let storage = Arc::new(Storage::open(dir.path().join("downloads.sqlite3")).unwrap());
        assert_eq!(
            storage.list_downloads(&dl.profile_id).unwrap()[0].status,
            DownloadStatus::Paused
        );
        assert!(
            storage
                .download_resume_state(&dl.id, &dl.profile_id)
                .unwrap()
                .is_some()
        );
        let manager = DownloadManager::new(storage.clone());
        manager
            .register_download(
                dl.clone(),
                server.url.clone(),
                vec![],
                Some(RetryMode::Resume),
            )
            .unwrap();
        server.wait_ready().await;
        wait_idle(&manager).await;
        assert!(
            storage
                .download_resume_state(&dl.id, &dl.profile_id)
                .unwrap()
                .is_none()
        );
        let failed = storage.list_downloads(&dl.profile_id).unwrap().remove(0);
        assert_eq!(failed.status, DownloadStatus::Failed);
        assert_eq!(
            (failed.downloaded_bytes, failed.total_bytes, failed.progress),
            (4, 10, 0.4)
        );
        assert!(
            matches!(manager.register_download(failed.clone(), server.url.clone(), vec![], Some(RetryMode::Resume)),
            Err(CinlumError::InvalidInput {message}) if message.contains("Restart"))
        );
        assert_eq!(
            std::fs::read(dl.local_path.as_ref().unwrap()).unwrap(),
            b"part"
        );
        let server = Server::new(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nnew").await;
        manager
            .register_download(failed, server.url.clone(), vec![], Some(RetryMode::Restart))
            .unwrap();
        wait_idle(&manager).await;
        assert_eq!(std::fs::read(dl.local_path.unwrap()).unwrap(), b"new");
    }

    #[tokio::test]
    async fn explicit_resume_never_replaces_a_prefix_on_a_full_or_invalid_response() {
        for response in [
            &b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nnew"[..],
            &b"HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 4-6/7\r\nETag: \"changed\"\r\n\r\nnew"[..],
        ] {
            let (dir, storage, manager) = setup();
            let server = Server::new(response).await;
            let dl = item(dir.path(), &storage, "partial");
            std::fs::write(dl.local_path.as_ref().unwrap(), b"part").unwrap();
            storage.upsert_download(&dl).unwrap();
            storage.set_download_resume_state(&dl.id, &dl.profile_id, Some(&DownloadResumeState {
                source_fingerprint: source_fingerprint(&dl, &server.url, &[]),
                final_url_digest: final_url_digest(&server.url),
                prefix_sha256: test_digest(b"part"),
                etag: "\"edition\"".into(),
                total_bytes: 7,
            })).unwrap();
            manager.register_download(dl.clone(), server.url.clone(), vec![], Some(RetryMode::Resume)).unwrap();
            wait_idle(&manager).await;
            let failed = storage.list_downloads(&dl.profile_id).unwrap().remove(0);
            assert_eq!(failed.status, DownloadStatus::Failed);
            assert_eq!(failed.downloaded_bytes, 4);
            assert!(failed.error_message.unwrap().contains("Restart"));
            assert!(manager.register_download(dl.clone(), server.url.clone(), vec![], Some(RetryMode::Resume)).is_err());
            assert_eq!(std::fs::read(dl.local_path.unwrap()).unwrap(), b"part");
        }
    }

    #[tokio::test]
    async fn full_response_to_range_request_resets_byte_count() {
        let (dir, storage, manager) = setup();
        let mut server = Server::new(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nnew").await;
        let dl = item(dir.path(), &storage, "restart");
        std::fs::write(dl.local_path.as_ref().unwrap(), b"previous-partial").unwrap();
        storage.upsert_download(&dl).unwrap();
        storage
            .set_download_resume_state(
                &dl.id,
                &dl.profile_id,
                Some(&DownloadResumeState {
                    source_fingerprint: source_fingerprint(&dl, &server.url, &[]),
                    final_url_digest: final_url_digest(&server.url),
                    prefix_sha256: test_digest(b"previous-partial"),
                    etag: "\"old-version\"".into(),
                    total_bytes: 100,
                }),
            )
            .unwrap();
        manager
            .spawn_download(dl.clone(), server.url.clone(), vec![])
            .unwrap();
        server.wait_ready().await;
        wait_idle(&manager).await;
        let stored = storage.list_downloads(&dl.profile_id).unwrap().remove(0);
        assert_eq!(stored.status, DownloadStatus::Completed);
        assert_eq!(stored.downloaded_bytes, 3);
        assert_eq!(stored.total_bytes, 3);
        assert_eq!(
            std::fs::read(dl.local_path.as_ref().unwrap()).unwrap(),
            b"new"
        );
    }

    #[tokio::test]
    async fn validated_partial_response_preserves_the_existing_prefix() {
        let (dir, storage, manager) = setup();
        let mut server = Server::new(b"HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 4-6/7\r\nETag: \"edition\"\r\n\r\nial").await;
        let dl = item(dir.path(), &storage, "partial");
        std::fs::write(dl.local_path.as_ref().unwrap(), b"part").unwrap();
        storage.upsert_download(&dl).unwrap();
        storage
            .set_download_resume_state(
                &dl.id,
                &dl.profile_id,
                Some(&DownloadResumeState {
                    source_fingerprint: source_fingerprint(&dl, &server.url, &[]),
                    final_url_digest: final_url_digest(&server.url),
                    prefix_sha256: test_digest(b"part"),
                    etag: "\"edition\"".into(),
                    total_bytes: 7,
                }),
            )
            .unwrap();
        manager
            .register_download(
                dl.clone(),
                server.url.clone(),
                vec![],
                Some(RetryMode::Resume),
            )
            .unwrap();
        server.wait_ready().await;
        wait_idle(&manager).await;
        let stored = storage.list_downloads(&dl.profile_id).unwrap().remove(0);
        assert_eq!(stored.status, DownloadStatus::Completed);
        assert_eq!(stored.downloaded_bytes, 7);
        assert_eq!(stored.total_bytes, 7);
        assert_eq!(
            std::fs::read(dl.local_path.as_ref().unwrap()).unwrap(),
            b"partial"
        );
    }

    #[tokio::test]
    async fn paused_prefix_is_verified_after_reopening_and_restart_can_replace_it() {
        for case in ["unchanged", "changed", "legacy"] {
            let (dir, storage, manager) = setup();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/media", listener.local_addr().unwrap());
            let mut dl = item(dir.path(), &storage, "paused");
            dl.id = scoped_download_id(&dl.profile_id, &dl.server_id, &dl.item_id, "edition");
            let path = dl.local_path.as_ref().unwrap();
            let db = dir.path().join("downloads.sqlite3");
            manager
                .spawn_download(dl.clone(), url.clone(), vec![])
                .unwrap();
            let (mut socket, _) = tokio::time::timeout(Duration::from_secs(2), listener.accept())
                .await
                .unwrap()
                .unwrap();
            crate::clients::plex::read_fixture_headers(&mut socket).await;
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nETag: \"edition\"\r\n\r\npart")
                .await
                .unwrap();
            tokio::time::timeout(Duration::from_secs(2), async {
                while !std::fs::metadata(path).is_ok_and(|m| m.len() == 4) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            manager.pause_checked(&dl.id, &dl.profile_id).unwrap();
            wait_idle(&manager).await;
            drop(socket);
            drop(manager);
            drop(storage);

            if case == "changed" {
                std::fs::write(path, b"else").unwrap();
            } else if case == "legacy" {
                rusqlite::Connection::open(&db)
                    .unwrap()
                    .execute_batch("ALTER TABLE download_resume DROP COLUMN prefix_sha256")
                    .unwrap();
            }
            let storage = Arc::new(Storage::open(&db).unwrap());
            let state = storage
                .download_resume_state(&dl.id, &dl.profile_id)
                .unwrap()
                .unwrap();
            assert_eq!(
                state.prefix_sha256,
                if case == "legacy" {
                    String::new()
                } else {
                    test_digest(b"part")
                }
            );
            let manager = DownloadManager::new(storage.clone());
            let register =
                |mode| manager.register_download(dl.clone(), url.clone(), vec![], Some(mode));
            let resume = register(RetryMode::Resume);
            if case == "legacy" {
                assert!(
                    matches!(resume, Err(CinlumError::InvalidInput{ message }) if message.contains("Restart"))
                );
                assert_eq!(std::fs::read(path).unwrap(), b"part");
            } else {
                resume.unwrap();
                if case == "changed" {
                    wait_idle(&manager).await;
                    let row = storage.list_downloads(&dl.profile_id).unwrap().remove(0);
                    assert_eq!(row.status, DownloadStatus::Failed);
                    assert!(row.error_message.unwrap().contains("Restart"));
                    assert_eq!(std::fs::read(path).unwrap(), b"else");
                }
            }
            if case != "unchanged" {
                register(RetryMode::Restart).unwrap();
            }
            let (mut socket, _) = tokio::time::timeout(Duration::from_secs(2), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let headers = crate::clients::plex::read_fixture_headers(&mut socket)
                .await
                .to_ascii_lowercase();
            if case == "unchanged" {
                assert!(headers.contains("range: bytes=4-"));
                socket.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 4-6/7\r\nETag: \"edition\"\r\n\r\nial").await.unwrap();
            } else {
                assert!(!headers.contains("range:"));
                socket
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\n\r\npartial")
                    .await
                    .unwrap();
            }
            wait_idle(&manager).await;
            assert_eq!(
                storage.list_downloads(&dl.profile_id).unwrap()[0].status,
                DownloadStatus::Completed
            );
            assert_eq!(std::fs::read(path).unwrap(), b"partial");
        }
    }

    #[tokio::test]
    async fn range_response_cannot_append_to_a_same_length_replacement() {
        let (dir, storage, manager) = setup();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/media", listener.local_addr().unwrap());
        let dl = item(dir.path(), &storage, "replaced");
        let path = PathBuf::from(dl.local_path.as_ref().unwrap());
        std::fs::write(&path, b"part").unwrap();
        storage.upsert_download(&dl).unwrap();
        storage
            .set_download_resume_state(
                &dl.id,
                &dl.profile_id,
                Some(&DownloadResumeState {
                    source_fingerprint: source_fingerprint(&dl, &url, &[]),
                    final_url_digest: final_url_digest(&url),
                    prefix_sha256: test_digest(b"part"),
                    etag: "\"edition\"".into(),
                    total_bytes: 7,
                }),
            )
            .unwrap();
        manager
            .register_download(dl.clone(), url, vec![], Some(RetryMode::Resume))
            .unwrap();
        let (mut socket, _) = tokio::time::timeout(Duration::from_secs(2), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let headers = crate::clients::plex::read_fixture_headers(&mut socket)
            .await
            .to_ascii_lowercase();
        assert!(headers.contains("range: bytes=4-"));
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, b"else").unwrap();
        socket.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 4-6/7\r\nETag: \"edition\"\r\n\r\nial").await.unwrap();
        wait_idle(&manager).await;
        assert_eq!(std::fs::read(path).unwrap(), b"else");
        let stored = storage.list_downloads(&dl.profile_id).unwrap().remove(0);
        assert_eq!(stored.status, DownloadStatus::Failed);
        assert!(
            stored
                .error_message
                .unwrap()
                .contains("saved download changed")
        );
        assert!(
            storage
                .download_resume_state(&dl.id, &dl.profile_id)
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn failed_bodies_leave_only_flushed_prefix_bytes_when_worker_exits() {
        for (tail, oversized) in [("3\r\ncde\r\n0\r\n\r\n", true), ("", false)] {
            let (dir, storage, manager) = setup();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/media", listener.local_addr().unwrap());
            let dl = item(dir.path(), &storage, "failed-body");
            manager.spawn_download(dl.clone(), url, vec![]).unwrap();
            let (mut socket, _) = tokio::time::timeout(Duration::from_secs(2), listener.accept())
                .await
                .unwrap()
                .unwrap();
            crate::clients::plex::read_fixture_headers(&mut socket).await;
            socket.write_all(format!(
                "HTTP/1.1 206 Partial Content\r\nTransfer-Encoding: chunked\r\nContent-Range: bytes 0-3/4\r\nETag: \"edition\"\r\n\r\n2\r\nab\r\n{tail}"
            ).as_bytes()).await.unwrap();
            drop(socket);
            wait_idle(&manager).await;
            let stored = storage.list_downloads(&dl.profile_id).unwrap().remove(0);
            assert_eq!(stored.status, DownloadStatus::Failed);
            assert_eq!(
                stored.error_message.unwrap().contains("exceeded"),
                oversized
            );
            assert_eq!(stored.downloaded_bytes, 2);
            assert_eq!(std::fs::read(dl.local_path.unwrap()).unwrap(), b"ab");
            assert_eq!(
                storage
                    .download_resume_state(&dl.id, &dl.profile_id)
                    .unwrap()
                    .is_none(),
                oversized
            );
        }
    }

    #[tokio::test]
    async fn short_ranges_continue_until_complete_and_reject_truncated_or_changed_bodies() {
        for (end, body, status) in [
            (9, "789", DownloadStatus::Completed),
            (9, "78", DownloadStatus::Failed),
            (8, "789", DownloadStatus::Failed),
        ] {
            let (dir, storage, manager) = setup();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/media", listener.local_addr().unwrap());
            let dl = item(dir.path(), &storage, "short");
            std::fs::write(dl.local_path.as_ref().unwrap(), b"0123").unwrap();
            storage.upsert_download(&dl).unwrap();
            storage
                .set_download_resume_state(
                    &dl.id,
                    &dl.profile_id,
                    Some(&DownloadResumeState {
                        source_fingerprint: source_fingerprint(&dl, &url, &[]),
                        final_url_digest: final_url_digest(&url),
                        prefix_sha256: test_digest(b"0123"),
                        etag: "\"edition\"".into(),
                        total_bytes: 10,
                    }),
                )
                .unwrap();
            let fixture = tokio::spawn(async move {
                for (start, end, bytes) in [(4, 6, "456"), (7, end, body)] {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let headers = crate::clients::plex::read_fixture_headers(&mut socket)
                        .await
                        .to_ascii_lowercase();
                    assert!(headers.contains(&format!("range: bytes={start}-")));
                    assert!(headers.contains("if-range: \"edition\""));
                    socket.write_all(format!("HTTP/1.1 206 Partial Content\r\nConnection: close\r\nContent-Range: bytes {start}-{end}/10\r\nETag: \"edition\"\r\n\r\n{bytes}").as_bytes()).await.unwrap();
                }
            });
            manager.spawn_download(dl.clone(), url, vec![]).unwrap();
            wait_idle(&manager).await;
            tokio::time::timeout(Duration::from_secs(2), fixture)
                .await
                .unwrap()
                .unwrap();
            let stored = storage.list_downloads(&dl.profile_id).unwrap().remove(0);
            assert_eq!(stored.status, status);
            if body == "78" {
                assert_eq!(
                    storage
                        .download_resume_state(&dl.id, &dl.profile_id)
                        .unwrap()
                        .unwrap()
                        .prefix_sha256,
                    test_digest(b"012345678")
                );
            }
            if status == DownloadStatus::Completed {
                assert_eq!(stored.downloaded_bytes, 10);
                assert_eq!(
                    std::fs::read(dl.local_path.unwrap()).unwrap(),
                    b"0123456789"
                );
            }
        }
    }

    #[tokio::test]
    async fn redirected_resume_restarts_only_when_the_final_resource_changes() {
        for destination in ["/a", "/b"] {
            let (dir, storage, manager) = setup();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let url = format!("{base}/media");
            let dl = item(dir.path(), &storage, "redirect");
            std::fs::write(dl.local_path.as_ref().unwrap(), b"part").unwrap();
            storage.upsert_download(&dl).unwrap();
            storage
                .set_download_resume_state(
                    &dl.id,
                    &dl.profile_id,
                    Some(&DownloadResumeState {
                        source_fingerprint: source_fingerprint(&dl, &url, &[]),
                        final_url_digest: final_url_digest(&format!("{base}/a")),
                        prefix_sha256: test_digest(b"part"),
                        etag: "\"edition\"".into(),
                        total_bytes: 7,
                    }),
                )
                .unwrap();
            let fixture = tokio::spawn(async move {
                let requests = if destination == "/a" { 2 } else { 4 };
                for index in 0..requests {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let mut request = [0; 4096];
                    let mut used = 0;
                    while !request[..used].ends_with(b"\r\n\r\n") {
                        let read = socket.read(&mut request[used..]).await.unwrap();
                        assert!(read > 0);
                        used += read;
                    }
                    let request = String::from_utf8_lossy(&request[..used]).to_ascii_lowercase();
                    assert_eq!(request.contains("range: bytes=4-"), index < 2);
                    assert_eq!(request.contains("if-range: \"edition\""), index < 2);
                    let response = if index % 2 == 0 {
                        assert!(request.starts_with("get /media "));
                        format!(
                            "HTTP/1.1 302 Found\r\nLocation: {destination}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                        )
                    } else {
                        assert!(request.starts_with(&format!("get {destination} ")));
                        if index == 1 {
                            "HTTP/1.1 206 Partial Content\r\nConnection: close\r\nContent-Length: 3\r\nContent-Range: bytes 4-6/7\r\nETag: \"edition\"\r\n\r\nial".into()
                        } else {
                            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 7\r\nETag: \"edition\"\r\n\r\nchanged".into()
                        }
                    };
                    socket.write_all(response.as_bytes()).await.unwrap();
                }
            });
            manager.spawn_download(dl.clone(), url, vec![]).unwrap();
            wait_idle(&manager).await;
            tokio::time::timeout(Duration::from_secs(2), fixture)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                storage.list_downloads(&dl.profile_id).unwrap()[0].status,
                DownloadStatus::Completed
            );
            assert_eq!(
                std::fs::read(dl.local_path.unwrap()).unwrap(),
                if destination == "/a" {
                    b"partial"
                } else {
                    b"changed"
                }
            );
            let state = storage
                .download_resume_state(&dl.id, &dl.profile_id)
                .unwrap()
                .unwrap();
            assert_eq!(
                state.final_url_digest,
                final_url_digest(&format!("{base}{destination}"))
            );
        }
    }

    #[tokio::test]
    async fn pause_before_destination_open_preserves_the_prefix() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("paused.mkv");
        let (control, rx) = watch::channel(DownloadControl::Running);
        control.send(DownloadControl::Paused).unwrap();
        assert!(
            open_download_destination(&path, 0, false, None, rx.clone(), None)
                .await
                .unwrap()
                .is_none()
        );
        assert!(!path.exists());
        std::fs::write(&path, b"part").unwrap();
        for (offset, resume) in [(0, false), (4, true)] {
            assert!(
                open_download_destination(&path, offset, resume, None, rx.clone(), None)
                    .await
                    .unwrap()
                    .is_none()
            );
            assert_eq!(std::fs::read(&path).unwrap(), b"part");
        }
        control.send(DownloadControl::Running).unwrap();
        let file = open_download_destination(&path, 0, false, None, rx, None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(file.metadata().await.unwrap().len(), 0);
    }

    #[tokio::test]
    async fn resumed_destination_requires_an_existing_prefix_of_the_expected_length() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("resume.mkv");
        assert!(
            open_download_destination(
                &path,
                4,
                true,
                None,
                watch::channel(DownloadControl::Running).1,
                None
            )
            .await
            .is_err()
        );
        assert!(!path.exists());
        for contents in [b"pa".as_slice(), b"prefix".as_slice()] {
            std::fs::write(&path, contents).unwrap();
            assert!(
                open_download_destination(
                    &path,
                    4,
                    true,
                    Some(same_file::Handle::from_path(&path).unwrap()),
                    watch::channel(DownloadControl::Running).1,
                    None
                )
                .await
                .is_err()
            );
            assert_eq!(std::fs::read(&path).unwrap(), contents);
        }
        std::fs::write(&path, b"part").unwrap();
        let file = open_download_destination(
            &path,
            4,
            true,
            Some(
                open_download_prefix(
                    path.clone(),
                    4,
                    test_digest(b"part"),
                    watch::channel(DownloadControl::Running).1,
                )
                .await
                .unwrap()
                .unwrap()
                .0,
            ),
            watch::channel(DownloadControl::Running).1,
            None,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(file.metadata().await.unwrap().len(), 4);
        drop(file);
        assert_eq!(std::fs::read(&path).unwrap(), b"part");
    }

    #[test]
    fn completion_requires_matching_recorded_and_on_disk_lengths() {
        let plan = ResponsePlan {
            offset: 64,
            total_bytes: Some(128),
            response_bytes: Some(64),
            etag: None,
        };
        assert!(response_is_complete(&plan, 128, 128));
        for (downloaded_bytes, file_length) in [(128, 64), (128, 129), (127, 127), (63, 63)] {
            assert!(!response_is_complete(&plan, downloaded_bytes, file_length));
        }
    }

    #[tokio::test]
    async fn queue_is_bounded_and_unstarted_workers_release_on_drop() {
        let (dir, storage, manager) = setup();
        for id in 0..MAX_QUEUED_DOWNLOADS {
            manager
                .spawn_download(
                    item(dir.path(), &storage, &id.to_string()),
                    "http://127.0.0.1:9".into(),
                    vec![],
                )
                .unwrap();
        }
        assert!(
            manager
                .spawn_download(
                    item(dir.path(), &storage, "overflow"),
                    "http://127.0.0.1:9".into(),
                    vec![]
                )
                .is_err()
        );
        let weak_storage = Arc::downgrade(&storage);
        drop(manager);
        drop(storage);

        // The current-thread runtime has not polled the workers yet. Each holds
        // one storage reference until its SQLite pause write finishes. Bound
        // stalls independently of the total disk flush time for a full queue.
        let mut remaining = weak_storage.strong_count();
        assert_eq!(remaining, MAX_QUEUED_DOWNLOADS);
        while remaining > 0 {
            tokio::time::timeout(Duration::from_secs(2), async {
                while weak_storage.strong_count() >= remaining {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("download shutdown stalled with {remaining} workers"));
            remaining = weak_storage.strong_count();
        }
        assert!(weak_storage.upgrade().is_none());

        // Storage::open repairs interrupted rows. Read SQLite directly to prove
        // the workers themselves paused every accepted item before exiting.
        let db = rusqlite::Connection::open(dir.path().join("downloads.sqlite3")).unwrap();
        let (total, paused): (i64, i64) = db
            .query_row(
                "SELECT COUNT(*), COUNT(CASE WHEN status = 'paused' THEN 1 END) FROM downloads",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(total, MAX_QUEUED_DOWNLOADS as i64);
        assert_eq!(paused, total);
    }

    #[test]
    fn download_identity_and_filename_include_every_scope() {
        let identities = [
            scoped_download_id("profile-a", "server-a", "42", "edition-a"),
            scoped_download_id("profile-b", "server-a", "42", "edition-a"),
            scoped_download_id("profile-a", "server-b", "42", "edition-a"),
            scoped_download_id("profile-a", "server-a", "43", "edition-a"),
            scoped_download_id("profile-a", "server-a", "42", "edition-b"),
        ];
        let names = identities
            .iter()
            .map(|id| download_filename("Film", id))
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(names.len(), identities.len());
        assert_ne!(
            scoped_download_id("a:b", "c", "d", "e"),
            scoped_download_id("a", "b:c", "d", "e")
        );
        let filename = download_filename(&"🎥Film/".repeat(100), &identities[0]);
        assert!(filename.len() < 255);
        assert_eq!(std::path::Path::new(&filename).components().count(), 1);
    }

    fn range_headers(range: &str, etag: Option<&str>) -> header::HeaderMap {
        let mut headers = header::HeaderMap::new();
        headers.insert(header::CONTENT_RANGE, range.parse().unwrap());
        if let Some(etag) = etag {
            headers.insert(header::ETAG, etag.parse().unwrap());
        }
        headers
    }

    #[test]
    fn partial_response_requires_matching_offset_representation_and_length() {
        let previous = DownloadResumeState {
            source_fingerprint: "source".into(),
            final_url_digest: "destination".into(),
            prefix_sha256: test_digest(b"part"),
            etag: "\"edition\"".into(),
            total_bytes: 10,
        };
        let valid = range_headers("bytes 4-9/10", Some("\"edition\""));
        let plan = response_plan(
            StatusCode::PARTIAL_CONTENT,
            &valid,
            Some(6),
            4,
            Some(&previous),
        )
        .unwrap();
        assert_eq!(plan.offset, 4);
        assert_eq!(plan.total_bytes, Some(10));
        for range in [
            "bytes 0-5/10",
            "bytes 4-3/10",
            "bytes 4-10/10",
            "bytes 4-9/*",
            "bytes +4-9/10",
            "bytes 4-9/10 extra",
        ] {
            assert!(
                response_plan(
                    StatusCode::PARTIAL_CONTENT,
                    &range_headers(range, Some("\"edition\"")),
                    Some(6),
                    4,
                    Some(&previous)
                )
                .is_err()
            );
        }
        for etag in [None, Some("\"different\""), Some("W/\"edition\"")] {
            assert!(
                response_plan(
                    StatusCode::PARTIAL_CONTENT,
                    &range_headers("bytes 4-9/10", etag),
                    Some(6),
                    4,
                    Some(&previous)
                )
                .is_err()
            );
        }
        assert!(
            response_plan(
                StatusCode::PARTIAL_CONTENT,
                &valid,
                Some(5),
                4,
                Some(&previous)
            )
            .is_err()
        );
        assert!(
            response_plan(
                StatusCode::PARTIAL_CONTENT,
                &header::HeaderMap::new(),
                Some(6),
                4,
                Some(&previous)
            )
            .is_err()
        );
        let reset = response_plan(
            StatusCode::OK,
            &header::HeaderMap::new(),
            Some(3),
            4,
            Some(&previous),
        )
        .unwrap();
        assert_eq!(reset.offset, 0);
        assert_eq!(reset.total_bytes, Some(3));
        let mut encoded = valid.clone();
        encoded.insert(
            header::CONTENT_ENCODING,
            header::HeaderValue::from_static("gzip"),
        );
        assert!(
            response_plan(
                StatusCode::PARTIAL_CONTENT,
                &encoded,
                Some(6),
                4,
                Some(&previous)
            )
            .is_err()
        );
        assert!(response_plan(StatusCode::OK, &encoded, Some(6), 0, None).is_err());
        assert!(strong_etag(&range_headers("bytes 0-5/6", Some("\"invalid\"quote\""))).is_none());
    }

    #[test]
    fn source_fingerprint_changes_with_source_headers_or_destination() {
        let (dir, storage, _manager) = setup();
        let mut dl = item(dir.path(), &storage, "fingerprint");
        let original = source_fingerprint(&dl, "http://media.internal/item", &[]);
        assert_ne!(
            original,
            source_fingerprint(&dl, "http://media.internal/other", &[])
        );
        assert_ne!(
            original,
            source_fingerprint(
                &dl,
                "http://media.internal/item",
                &[("X-Emby-Token".into(), "fixture".into())]
            )
        );
        dl.local_path = Some(
            dir.path()
                .join("different.mkv")
                .to_string_lossy()
                .into_owned(),
        );
        assert_ne!(
            original,
            source_fingerprint(&dl, "http://media.internal/item", &[])
        );
    }

    #[test]
    fn download_rows_and_deletion_preserve_profile_and_file_ownership() {
        let (dir, storage, _manager) = setup();
        let mut first = item(dir.path(), &storage, "42");
        first.profile_id = "profile-a".into();
        first.id = scoped_download_id(&first.profile_id, "server", "42", "edition");
        first.local_path = Some(
            dir.path()
                .join(download_filename("Film", &first.id))
                .to_string_lossy()
                .into_owned(),
        );
        let mut second = first.clone();
        second.profile_id = "profile-b".into();
        second.id = scoped_download_id(&second.profile_id, "server", "42", "edition");
        second.local_path = Some(
            dir.path()
                .join(download_filename("Film", &second.id))
                .to_string_lossy()
                .into_owned(),
        );
        std::fs::write(first.local_path.as_ref().unwrap(), b"first").unwrap();
        std::fs::write(second.local_path.as_ref().unwrap(), b"second").unwrap();
        storage.upsert_download(&first).unwrap();
        storage.upsert_download(&second).unwrap();
        let mut wrong_owner = second.clone();
        wrong_owner.id = first.id.clone();
        assert!(storage.upsert_download(&wrong_owner).is_err());
        assert_eq!(
            storage.list_downloads("profile-a").unwrap()[0].local_path,
            first.local_path
        );
        assert_eq!(
            storage.list_downloads("profile-b").unwrap()[0].local_path,
            second.local_path
        );
        storage.remove_download(&first.id, "profile-b").unwrap();
        assert!(std::path::Path::new(first.local_path.as_ref().unwrap()).exists());
        storage.remove_download(&first.id, "profile-a").unwrap();
        assert!(!std::path::Path::new(first.local_path.as_ref().unwrap()).exists());
        assert_eq!(
            std::fs::read(second.local_path.as_ref().unwrap()).unwrap(),
            b"second"
        );
    }

    #[test]
    fn legacy_download_identity_migrates_without_losing_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("legacy.sqlite3");
        let storage = Storage::open(&database).unwrap();
        let mut dl = item(dir.path(), &storage, "server:42");
        dl.item_id = "42".into();
        dl.status = DownloadStatus::Completed;
        std::fs::write(dl.local_path.as_ref().unwrap(), b"media").unwrap();
        storage.upsert_download(&dl).unwrap();
        drop(storage);
        let storage = Storage::open(&database).unwrap();
        let migrated = storage.list_downloads(&dl.profile_id).unwrap().remove(0);
        assert_eq!(
            migrated.id,
            scoped_download_id(&dl.profile_id, &dl.server_id, &dl.item_id, "")
        );
        assert_eq!(migrated.local_path, dl.local_path);
        assert!(
            storage
                .find_completed_download(&dl.profile_id, &dl.server_id, &dl.item_id, None)
                .unwrap()
                .is_some()
        );
        assert!(
            storage
                .find_completed_download(
                    &dl.profile_id,
                    &dl.server_id,
                    &dl.item_id,
                    Some("specific-edition")
                )
                .unwrap()
                .is_none()
        );
        storage
            .remove_download(&migrated.id, &dl.profile_id)
            .unwrap();
        assert!(!std::path::Path::new(dl.local_path.as_ref().unwrap()).exists());
    }

    #[test]
    fn deleting_legacy_shared_path_preserves_other_download_reference() {
        let (dir, storage, _manager) = setup();
        let first = item(dir.path(), &storage, "first");
        let mut second = first.clone();
        second.id = "second".into();
        std::fs::write(first.local_path.as_ref().unwrap(), b"shared").unwrap();
        storage.upsert_download(&first).unwrap();
        storage.upsert_download(&second).unwrap();
        storage
            .remove_download(&first.id, &first.profile_id)
            .unwrap();
        assert!(std::path::Path::new(first.local_path.as_ref().unwrap()).exists());
        storage
            .remove_download(&second.id, &second.profile_id)
            .unwrap();
        assert!(!std::path::Path::new(first.local_path.as_ref().unwrap()).exists());
    }

    #[test]
    fn resume_metadata_is_profile_scoped_and_deleted_with_its_download() {
        let (dir, storage, _manager) = setup();
        let dl = item(dir.path(), &storage, "resume");
        storage.upsert_download(&dl).unwrap();
        storage
            .set_download_resume_state(
                &dl.id,
                &dl.profile_id,
                Some(&DownloadResumeState {
                    source_fingerprint: "source".into(),
                    final_url_digest: "destination".into(),
                    prefix_sha256: test_digest(b"part"),
                    etag: "\"edition\"".into(),
                    total_bytes: 10,
                }),
            )
            .unwrap();
        assert!(
            storage
                .download_resume_state(&dl.id, "another-profile")
                .unwrap()
                .is_none()
        );
        storage
            .set_download_resume_state(&dl.id, "another-profile", None)
            .unwrap();
        assert!(
            storage
                .download_resume_state(&dl.id, &dl.profile_id)
                .unwrap()
                .is_some()
        );
        storage.remove_download(&dl.id, &dl.profile_id).unwrap();
        assert!(
            storage
                .download_resume_state(&dl.id, &dl.profile_id)
                .unwrap()
                .is_none()
        );
    }
}
