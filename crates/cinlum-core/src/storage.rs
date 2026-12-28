use crate::clients::plex::item_actions::MetadataScope;
use crate::error::{CinlumError, Result};
use crate::models::{
    AppSettings, DownloadItem, DownloadStatus, LinkedPlexAccount, ProgressOwner, RecentWatchRoom,
    ScopedTrackPref, ServerConnection, ServerHomeSnapshot, ServerType, SyncRule, UserProfile,
};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

type StoredProfileRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);
/// Queue ID, server ID, item ID, playback position and watched state.
pub type OfflineWatchEntry = (i64, String, String, i64, bool);

// The previous reader recognizes only bare digests. Keep the two kinds
// of Plex registration distinct even when all other identifiers match.
const LINKED_PLEX_ACCOUNT: &str = "linked-plex:";
const MANUAL_PLEX_ACCOUNT: &str = "manual-plex:";

fn account_digest(kind: ServerType, machine: &str, identity: (&str, &str)) -> String {
    let bytes =
        serde_json::to_vec(&(kind, machine, identity)).expect("serializable watch identity");
    crate::encoding::hex_lower(&Sha256::digest(bytes))
}

pub(crate) fn watch_account(server: &ServerConnection) -> String {
    // A verified provider user survives token refresh. A connection without a
    // user ID is scoped to the current credential generation.
    let identity = match server.user_id.as_deref().filter(|id| !id.trim().is_empty()) {
        Some(id) => ("user", id),
        None => ("connection", server.access_token.as_str()),
    };
    let digest = account_digest(server.server_type, &server.machine_id, identity);
    if server.server_type == ServerType::Plex && server.plex_linked {
        format!("{LINKED_PLEX_ACCOUNT}{digest}")
    } else if server.server_type == ServerType::Plex && identity.0 == "user" {
        format!("{MANUAL_PLEX_ACCOUNT}{digest}")
    } else {
        digest
    }
}

// Classify bare digests once, using the registration present at upgrade.
// Never claim anonymous rows, broken links or later sign-ins.
fn migrate_plex_accounts(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    if tx.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))? != 0 {
        return Ok(());
    }
    let mut registrations = tx.prepare(
        "SELECT s.profile_id, s.id, s.machine_id, s.user_id, s.linked_owner IS NOT NULL
         FROM servers s LEFT JOIN plex_links l ON l.profile_id=s.profile_id
          AND l.owner_id=s.linked_owner AND l.member_id=s.user_id
         WHERE s.server_type='plex' AND trim(s.user_id)<>''
           AND (s.linked_owner IS NULL OR (l.member_id IS NOT NULL AND trim(s.machine_id)<>''))",
    )?;
    let mut rows = registrations.query([])?;
    while let Some(row) = rows.next()? {
        let profile: String = row.get(0)?;
        let server: String = row.get(1)?;
        let machine: String = row.get(2)?;
        let member: String = row.get(3)?;
        let old = account_digest(ServerType::Plex, &machine, ("user", &member));
        let prefix = if row.get::<_, bool>(4)? {
            LINKED_PLEX_ACCOUNT
        } else {
            MANUAL_PLEX_ACCOUNT
        };
        let new = format!("{prefix}{old}");
        for (table, column) in [
            ("offline_watch_queue", "account"),
            ("manual_watch_changes", "account"),
            ("downloads", "progress_account"),
        ] {
            tx.execute(
                &format!(
                    "UPDATE {table} SET {column}=?4
                WHERE profile_id=?1 AND server_id=?2 AND {column}=?3"
                ),
                params![profile, server, old, new],
            )?;
        }
    }
    tx.pragma_update(None, "user_version", 1)?;
    Ok(())
}

// The previous binary ignores user_version and stages both kinds of
// history with INSERT before delivery. Refuse a parallel bare-key history
// for the same item while a scoped change or checkpoint is outstanding.
// Matching the digest also avoids blocking a different provider or member
// that reused the server ID.
fn guard_plex_history(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    for table in ["offline_watch_queue", "manual_watch_changes"] {
        tx.execute_batch(&format!(
            "CREATE TRIGGER IF NOT EXISTS guard_legacy_{table}
             BEFORE INSERT ON {table}
             WHEN length(NEW.account)=64 AND EXISTS (
                 SELECT 1 FROM offline_watch_queue
                 WHERE profile_id=NEW.profile_id AND server_id=NEW.server_id AND item_id=NEW.item_id
                   AND account IN ('{LINKED_PLEX_ACCOUNT}' || NEW.account, '{MANUAL_PLEX_ACCOUNT}' || NEW.account)
                 UNION ALL
                 SELECT 1 FROM manual_watch_changes
                 WHERE profile_id=NEW.profile_id AND server_id=NEW.server_id AND item_id=NEW.item_id
                   AND account IN ('{LINKED_PLEX_ACCOUNT}' || NEW.account, '{MANUAL_PLEX_ACCOUNT}' || NEW.account)
             )
             BEGIN
                 SELECT RAISE(ABORT, 'Pending Plex history requires a newer Cinlum version.');
             END;"
        ))?;
    }
    Ok(())
}

pub(crate) struct WatchRequest {
    pub request_id: String,
    pub watched: bool,
    pub checkpoint: Option<i64>,
    pub accepted: bool,
}

/// The server accepted a watched change. A recorded receipt prevents
/// resending it even if the previous checkpoint still needs cleanup.
#[derive(Debug)]
pub(crate) enum WatchReceipt {
    Complete,
    CleanupPending(CinlumError),
}

impl WatchReceipt {
    pub(crate) fn cleanup_result(self) -> Result<()> {
        match self {
            Self::Complete => Ok(()),
            Self::CleanupPending(error) => Err(error),
        }
    }
}

pub struct PlexLinkUpdate<'a> {
    pub local: &'a str,
    pub owner: &'a UserProfile,
    pub account_token: &'a str,
    pub member: &'a UserProfile,
    pub member_token: &'a str,
    pub servers: &'a [ServerConnection],
    pub expected_revision: Option<&'a str>,
}

pub(crate) struct DownloadResumeState {
    pub source_fingerprint: String,
    pub final_url_digest: String,
    pub prefix_sha256: String,
    pub etag: String,
    pub total_bytes: u64,
}

pub(crate) fn scoped_download_id(
    profile_id: &str,
    server_id: &str,
    item_id: &str,
    version_id: &str,
) -> String {
    let mut hash = Sha256::new();
    for component in [profile_id, server_id, item_id, version_id] {
        hash.update((component.len() as u64).to_le_bytes());
        hash.update(component.as_bytes());
    }
    format!(
        "download-v2:{}",
        crate::encoding::hex_lower(&hash.finalize())
    )
}

pub(crate) fn account_download_id(edition_id: &str, owner: &ProgressOwner) -> String {
    download_id_for_account(edition_id, &owner.account)
}

fn download_id_for_account(edition_id: &str, account: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(edition_id.as_bytes());
    hash.update(account.as_bytes());
    format!(
        "download-v3:{}",
        crate::encoding::hex_lower(&hash.finalize())
    )
}

// A disconnected server could not be classified at upgrade. Only an
// explicit retry can adopt its old bare digest, never another scoped key.
pub(crate) fn legacy_plex_download_owner(saved: &ProgressOwner, current: &ProgressOwner) -> bool {
    saved.profile_id == current.profile_id
        && saved.server_id == current.server_id
        && current
            .account
            .strip_prefix(LINKED_PLEX_ACCOUNT)
            .or_else(|| current.account.strip_prefix(MANUAL_PLEX_ACCOUNT))
            == Some(saved.account.as_str())
}

// Completed media may be played across registration modes, but its
// progress owner, partial transfers and write authority never cross over.
fn same_plex_viewer(saved: &ProgressOwner, current: &ProgressOwner) -> bool {
    fn digest(account: &str) -> Option<&str> {
        account
            .strip_prefix(LINKED_PLEX_ACCOUNT)
            .or_else(|| account.strip_prefix(MANUAL_PLEX_ACCOUNT))
    }
    saved.profile_id == current.profile_id
        && saved.server_id == current.server_id
        && digest(&saved.account).is_some_and(|id| Some(id) == digest(&current.account))
}

pub(crate) fn matches_download_edition(row: &DownloadItem, edition_id: &str) -> bool {
    if row.id == edition_id {
        return true;
    }
    let Some(owner) = &row.progress_owner else {
        return false;
    };
    // Existing files and resume records keep their original IDs. New files
    // use the full owner so linked and manual editions cannot collide.
    row.id == account_download_id(edition_id, owner)
        || owner
            .account
            .strip_prefix(LINKED_PLEX_ACCOUNT)
            .or_else(|| owner.account.strip_prefix(MANUAL_PLEX_ACCOUNT))
            .is_some_and(|old| row.id == download_id_for_account(edition_id, old))
}

/// Apple platforms supply their own accessible Application Support or Caches root.
pub fn apple_data_directory(root: &Path) -> PathBuf {
    root.join("Cinlum")
}

#[uniffi::export]
pub fn resolve_apple_data_directory(root: String) -> String {
    apple_data_directory(Path::new(&root))
        .to_string_lossy()
        .into_owned()
}

pub fn database_path(directory: &Path) -> PathBuf {
    directory.join("cinlum.sqlite3")
}

// A worker holds only its own file lock across awaits. The short registry
// lock serializes registration, repair and deletion (including the gap
// between journaling and unlink). Ordinary database users need neither lock.
pub(crate) struct DownloadClaim {
    lock: Option<(File, PathBuf)>,
}

impl Drop for DownloadClaim {
    fn drop(&mut self) {
        if let Some((file, path)) = self.lock.take() {
            // Never wait on the registry from Drop. If another operation has
            // it, the next ownership probe will clear the unlocked file.
            if let Ok(gate) = File::options()
                .read(true)
                .write(true)
                .open(path.with_file_name("registry.lock"))
                && gate.try_lock().is_ok()
            {
                drop(file);
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

pub(crate) struct DownloadRegistry<'a> {
    directory: Option<&'a Path>,
    _gate: Option<File>,
    // SQLite in-memory databases have no lock directory.
    local: MutexGuard<'a, HashMap<String, Weak<DownloadClaim>>>,
}

impl DownloadRegistry<'_> {
    fn path(&self, id: &str) -> Option<PathBuf> {
        self.directory
            .map(|dir| dir.join(crate::encoding::hex_lower(&Sha256::digest(id.as_bytes()))))
    }

    pub(crate) fn is_live(&self, id: &str) -> Result<bool> {
        let Some(path) = self.path(id) else {
            return Ok(self.local.get(id).and_then(Weak::upgrade).is_some());
        };
        let file = match File::options().read(true).write(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        match file.try_lock() {
            Err(std::fs::TryLockError::WouldBlock) => Ok(true),
            Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
            Ok(()) => {
                // All claimants open under the registry lock, so nobody can
                // acquire the old inode between closing and unlinking it.
                drop(file);
                let _ = std::fs::remove_file(path);
                Ok(false)
            }
        }
    }

    pub(crate) fn require_idle(&self, id: &str) -> Result<()> {
        if self.is_live(id)? {
            return Err(CinlumError::InvalidInput {
                message: "Another worker is downloading this item. Pause it there first.".into(),
            });
        }
        Ok(())
    }

    pub(crate) fn claim(&mut self, id: &str) -> Result<Arc<DownloadClaim>> {
        self.require_idle(id)?;
        let lock = self
            .path(id)
            .map(|path| {
                let file = File::options()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .open(&path)?;
                file.try_lock().map_err(std::io::Error::from)?;
                Ok::<_, std::io::Error>((file, path))
            })
            .transpose()?;
        let claim = Arc::new(DownloadClaim { lock });
        if self.directory.is_none() {
            self.local.retain(|_, claim| claim.strong_count() > 0);
            self.local.insert(id.to_owned(), Arc::downgrade(&claim));
        }
        Ok(claim)
    }
}

pub struct Storage {
    plex_lock_dir: Option<PathBuf>,
    download_lock_dir: Option<PathBuf>,
    download_claims: Mutex<HashMap<String, Weak<DownloadClaim>>>,
    conn: Mutex<Connection>,
    /// Separate WAL connections keep large library_cache blob reads and writes
    /// off the primary metadata mutex so UI-thread queries never stall.
    library_reader: Option<Mutex<Connection>>,
    library_writer: Option<Mutex<Connection>>,
}

impl Storage {
    pub fn open<P: AsRef<Path>>(db_path: P) -> Result<Self> {
        if let Some(parent) = db_path.as_ref().parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut db = Connection::open(db_path.as_ref())?;
        let database = if db.path().is_some_and(|path| !path.is_empty()) {
            Some(std::fs::canonicalize(db_path)?)
        } else {
            None
        };
        // Two first openers can both hold read locks while promoting the
        // journal. SQLite can return BUSY without running its busy handler
        // in that case. Finalize the statement and retry outside its locks.
        use std::time::{Duration, Instant};
        let timeout = Duration::from_secs(5);
        let started = Instant::now();
        db.busy_timeout(Duration::from_millis(100))?;
        loop {
            match db.execute_batch("PRAGMA journal_mode = WAL;") {
                Err(error)
                    if error.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
                        && started.elapsed() < timeout =>
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                result => break result?,
            }
        }
        db.busy_timeout(timeout)?;
        db.execute_batch("PRAGMA foreign_keys = ON;")?;
        // Acquire the writer lock before inspecting the schema. Another opener
        // must see the committed migration before deciding which steps to run.
        let conn = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS profiles (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                avatar_url TEXT,
                plex_home_uuid TEXT,
                pin_hash TEXT,
                is_active INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS servers (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                server_type TEXT NOT NULL,
                base_url TEXT NOT NULL,
                alternate_urls_json TEXT NOT NULL DEFAULT '[]',
                access_token TEXT NOT NULL,
                user_id TEXT,
                machine_id TEXT NOT NULL,
                is_owned INTEGER NOT NULL DEFAULT 1,
                profile_id TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS settings (
                profile_id TEXT PRIMARY KEY,
                json TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS downloads (
                id TEXT PRIMARY KEY,
                server_id TEXT NOT NULL,
                item_id TEXT NOT NULL,
                title TEXT NOT NULL,
                subtitle TEXT,
                media_type_json TEXT NOT NULL,
                thumb_url TEXT,
                status TEXT NOT NULL,
                progress REAL NOT NULL DEFAULT 0.0,
                downloaded_bytes INTEGER NOT NULL DEFAULT 0,
                total_bytes INTEGER NOT NULL DEFAULT 0,
                local_path TEXT,
                error_message TEXT,
                profile_id TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS sync_rules (
                id TEXT PRIMARY KEY,
                server_id TEXT NOT NULL,
                item_id TEXT NOT NULL,
                title TEXT NOT NULL,
                keep_unwatched_count INTEGER NOT NULL DEFAULT 3,
                include_specials INTEGER NOT NULL DEFAULT 0,
                profile_id TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1
            );

            CREATE TABLE IF NOT EXISTS offline_watch_queue (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                profile_id TEXT NOT NULL,
                server_id TEXT NOT NULL,
                item_id TEXT NOT NULL,
                position_ms INTEGER NOT NULL,
                is_watched INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS manual_watch_changes (
                profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
                server_id TEXT NOT NULL, account TEXT NOT NULL, item_id TEXT NOT NULL,
                watched INTEGER NOT NULL, checkpoint_id INTEGER,
                accepted INTEGER NOT NULL DEFAULT 0,
                attempted INTEGER NOT NULL DEFAULT 1,
                PRIMARY KEY(profile_id,server_id,account,item_id)
            );

            CREATE TABLE IF NOT EXISTS plex_match_checks (
                attempt INTEGER PRIMARY KEY AUTOINCREMENT,
                item_key TEXT NOT NULL,
                guid_hash TEXT,
                confirmed INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS plex_match_rejections (
                attempt INTEGER PRIMARY KEY
            );
            CREATE INDEX IF NOT EXISTS plex_match_latest ON plex_match_checks(item_key, attempt);

            CREATE TABLE IF NOT EXISTS scoped_track_prefs (
                profile_id TEXT NOT NULL,
                item_key TEXT NOT NULL,
                audio_stream_id TEXT,
                subtitle_stream_id TEXT,
                audio_delay_ms INTEGER NOT NULL DEFAULT 0,
                subtitle_delay_ms INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (profile_id, item_key)
            );

            CREATE TABLE IF NOT EXISTS recent_watch_rooms (
                profile_id TEXT NOT NULL,
                code TEXT NOT NULL,
                last_title TEXT,
                last_joined_epoch INTEGER NOT NULL,
                relay_url TEXT NOT NULL DEFAULT '',
                PRIMARY KEY (profile_id, code, relay_url)
            );
            ",
        )?;

        if !conn.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('recent_watch_rooms') WHERE name='relay_url')",[], |r|r.get::<_,bool>(0))? {
            conn.execute_batch("ALTER TABLE recent_watch_rooms ADD COLUMN relay_url TEXT;")?;
        }

        // Legacy rooms with no saved relay keep a distinct, removable entry.
        if !conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('recent_watch_rooms') WHERE name='relay_url' AND pk > 0)",
            [], |r| r.get::<_, bool>(0),
        )? {
            conn.execute_batch("ALTER TABLE recent_watch_rooms RENAME TO recent_watch_rooms_legacy;
                CREATE TABLE recent_watch_rooms (
                    profile_id TEXT NOT NULL, code TEXT NOT NULL, last_title TEXT,
                    last_joined_epoch INTEGER NOT NULL, relay_url TEXT NOT NULL DEFAULT '',
                    PRIMARY KEY (profile_id, code, relay_url)
                );
                INSERT INTO recent_watch_rooms
                    SELECT profile_id, code, last_title, last_joined_epoch, COALESCE(relay_url, '')
                    FROM recent_watch_rooms_legacy;
                DROP TABLE recent_watch_rooms_legacy;")?;
        }

        // Old rows cannot safely be attributed to whichever account happens
        // to be connected at upgrade time. Retain them without replaying them.
        if !conn.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('offline_watch_queue') WHERE name='account')",[], |r|r.get::<_,bool>(0))? {
            conn.execute("ALTER TABLE offline_watch_queue ADD COLUMN account TEXT",[])?;
        }
        if !conn.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('offline_watch_queue') WHERE name='duration_ms')",[], |r|r.get::<_,bool>(0))? {
            conn.execute("ALTER TABLE offline_watch_queue ADD COLUMN duration_ms INTEGER",[])?;
        }
        conn.execute("CREATE UNIQUE INDEX IF NOT EXISTS watch_latest ON offline_watch_queue(profile_id,server_id,item_id,account)",[])?;

        // A pre-migration journal row may already have reached the provider.
        if !conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('manual_watch_changes') WHERE name='attempted')",
            [], |row| row.get::<_, bool>(0),
        )? {
            conn.execute("ALTER TABLE manual_watch_changes ADD COLUMN attempted INTEGER NOT NULL DEFAULT 1", [])?;
        }
        if !conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('manual_watch_changes') WHERE name='request_id')",
            [], |row| row.get::<_, bool>(0),
        )? {
            conn.execute("ALTER TABLE manual_watch_changes ADD COLUMN request_id TEXT NOT NULL DEFAULT ''", [])?;
        }
        // A server and its Home cache belong to an authenticated profile.
        let server_pk_columns: i64 = conn.query_row(
            "SELECT count(*) FROM pragma_table_info('servers') WHERE pk > 0",
            [],
            |r| r.get(0),
        )?;
        if server_pk_columns == 1 {
            conn.execute_batch("ALTER TABLE servers RENAME TO servers_legacy;
                CREATE TABLE servers (id TEXT NOT NULL, name TEXT NOT NULL, server_type TEXT NOT NULL,
                    base_url TEXT NOT NULL, alternate_urls_json TEXT NOT NULL DEFAULT '[]', access_token TEXT NOT NULL,
                    user_id TEXT, machine_id TEXT NOT NULL, is_owned INTEGER NOT NULL DEFAULT 1,
                    profile_id TEXT NOT NULL, PRIMARY KEY (id, profile_id));
                INSERT INTO servers SELECT * FROM servers_legacy;
                DROP TABLE servers_legacy;
                DROP TABLE IF EXISTS home_cache;")?;
        }
        conn.execute_batch("CREATE TABLE IF NOT EXISTS home_cache (
            profile_id TEXT NOT NULL, server_id TEXT NOT NULL, json TEXT NOT NULL,
            ticket INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(profile_id, server_id));
            CREATE TABLE IF NOT EXISTS home_refresh_sequence (
                id INTEGER PRIMARY KEY CHECK(id=1), ticket INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS plex_account (id INTEGER PRIMARY KEY CHECK(id=1), auth_token TEXT NOT NULL, owner_uuid TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS profile_sessions (profile_id TEXT PRIMARY KEY, auth_token TEXT NOT NULL);")?;
        if !conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('home_cache') WHERE name='ticket')",
            [],
            |row| row.get::<_, bool>(0),
        )? {
            conn.execute(
                "ALTER TABLE home_cache ADD COLUMN ticket INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS plex_links (
            profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
            owner_id TEXT NOT NULL, account_name TEXT NOT NULL, account_token TEXT NOT NULL,
            member_id TEXT NOT NULL, member_name TEXT NOT NULL, member_token TEXT NOT NULL,
            revision TEXT NOT NULL DEFAULT '',
            PRIMARY KEY(profile_id, owner_id));",
        )?;
        let has_link_revision: bool = conn.query_row(
            "SELECT count(*) > 0 FROM pragma_table_info('plex_links') WHERE name='revision'",
            [],
            |r| r.get(0),
        )?;
        if !has_link_revision {
            conn.execute(
                "ALTER TABLE plex_links ADD COLUMN revision TEXT NOT NULL DEFAULT ''",
                [],
            )?;
        }
        let linked: bool = conn.query_row(
            "SELECT count(*) > 0 FROM pragma_table_info('servers') WHERE name='linked_owner'",
            [],
            |r| r.get(0),
        )?;
        if !linked {
            conn.execute("ALTER TABLE servers ADD COLUMN linked_owner TEXT", [])?;
        }
        let has_protected: bool = conn.query_row(
            "SELECT count(*) > 0 FROM pragma_table_info('profiles') WHERE name='plex_protected'",
            [],
            |r| r.get(0),
        )?;
        if !has_protected {
            conn.execute(
                "ALTER TABLE profiles ADD COLUMN plex_protected INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }

        let has_available: bool = conn.query_row(
            "SELECT count(*) > 0 FROM pragma_table_info('profiles') WHERE name='plex_available'",
            [],
            |r| r.get(0),
        )?;
        if !has_available {
            conn.execute(
                "ALTER TABLE profiles ADD COLUMN plex_available INTEGER NOT NULL DEFAULT 1",
                [],
            )?;
        }
        // One private slot per in-flight preparation. A crashed reader can
        // never supply an offset to a later request. Prune abandoned slots.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS resume_reads (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
            server_id TEXT NOT NULL, account TEXT NOT NULL, item_id TEXT NOT NULL,
            position_ms INTEGER, started_at INTEGER NOT NULL);
            DELETE FROM resume_reads WHERE started_at < strftime('%s','now') - 86400;",
        )?;
        // Reserving a key before dispatching a blocking save supersedes its
        // previous ticket, even for equal timestamps or oversized snapshots.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS library_revisions (
            profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
            server_id TEXT NOT NULL, revision INTEGER NOT NULL,
            PRIMARY KEY(profile_id, server_id));
            CREATE TABLE IF NOT EXISTS library_refreshes (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
            server_id TEXT NOT NULL, cache_key TEXT NOT NULL,
            UNIQUE(profile_id, server_id, cache_key));",
        )?;
        conn.execute_batch("CREATE TABLE IF NOT EXISTS library_cache (
            profile_id TEXT NOT NULL, server_id TEXT NOT NULL, cache_key TEXT NOT NULL,
            json TEXT NOT NULL, bytes INTEGER NOT NULL, saved_at INTEGER NOT NULL, accessed_at INTEGER NOT NULL,
            PRIMARY KEY(profile_id, server_id, cache_key));")?;
        conn.execute_batch("CREATE TABLE IF NOT EXISTS download_resume (
            download_id TEXT PRIMARY KEY REFERENCES downloads(id) ON DELETE CASCADE ON UPDATE CASCADE,
            source_fingerprint TEXT NOT NULL, etag TEXT NOT NULL,
            total_bytes INTEGER NOT NULL CHECK(total_bytes > 0));")?;
        // A filesystem unlink cannot participate in a SQLite rollback. Journal
        // only the identity and path, never a copy of the media.
        conn.execute_batch("CREATE TABLE IF NOT EXISTS pending_profile_cleanup (
            download_id TEXT PRIMARY KEY REFERENCES downloads(id) ON DELETE CASCADE ON UPDATE CASCADE,
            local_path TEXT NOT NULL);")?;
        // Pre-existing downloads remain playable. Never infer their owner
        // from the account that happens to be connected during migration.
        if !conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('downloads') WHERE name='progress_account')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            conn.execute_batch(
                "ALTER TABLE downloads ADD COLUMN version_id TEXT;
                 ALTER TABLE downloads ADD COLUMN duration_ms INTEGER NOT NULL DEFAULT 0;
                 ALTER TABLE downloads ADD COLUMN progress_account TEXT;",
            )?;
        }
        if !conn.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('download_resume') WHERE name='final_url_digest')",[], |r|r.get::<_,bool>(0))? {
            // Legacy validators have no destination identity. Restart these once.
            conn.execute("ALTER TABLE download_resume ADD COLUMN final_url_digest TEXT NOT NULL DEFAULT ''",[])?;
        }
        if !conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('download_resume') WHERE name='prefix_sha256')",
            [],
            |row| row.get::<_, bool>(0),
        )? {
            // A legacy partial has no verified bytes. Keep it until an explicit restart.
            conn.execute("ALTER TABLE download_resume ADD COLUMN prefix_sha256 TEXT NOT NULL DEFAULT ''", [])?;
        }
        if conn.query_row(
            "SELECT count(*) FROM pragma_table_info('sync_rules') WHERE pk>0",
            [],
            |row| row.get::<_, i64>(0),
        )? == 1
        {
            conn.execute_batch(
                "ALTER TABLE sync_rules RENAME TO old_rules;
                CREATE TABLE sync_rules (
                    id TEXT NOT NULL, server_id TEXT NOT NULL, item_id TEXT NOT NULL,
                    title TEXT NOT NULL, keep_unwatched_count INTEGER NOT NULL DEFAULT 3,
                    include_specials INTEGER NOT NULL DEFAULT 0, profile_id TEXT NOT NULL,
                    enabled INTEGER NOT NULL DEFAULT 1, PRIMARY KEY(id,profile_id));
                INSERT INTO sync_rules SELECT * FROM old_rules;
                DROP TABLE old_rules;",
            )?;
        }
        Self::ensure_default_profile(&conn)?;
        // Linked Plex server IDs already scope owner, Home member and machine.
        // Persist that stable scope for connections written before this migration.
        conn.execute("UPDATE servers SET user_id=(SELECT member_id FROM plex_links WHERE profile_id=servers.profile_id AND owner_id=servers.linked_owner) WHERE server_type='plex' AND linked_owner IS NOT NULL AND user_id IS NULL",[])?;
        migrate_plex_accounts(&conn)?;
        // A pre-upgrade worker can still own the transfer. Preserve its
        // progress writes without letting its cached bare digest undo migration.
        conn.execute_batch(&format!(
            "CREATE TRIGGER IF NOT EXISTS preserve_plex_download_owner
             AFTER UPDATE OF progress_account ON downloads
             WHEN length(NEW.progress_account)=64
               AND OLD.progress_account IN ('{LINKED_PLEX_ACCOUNT}' || NEW.progress_account,
                                            '{MANUAL_PLEX_ACCOUNT}' || NEW.progress_account)
             BEGIN
               UPDATE downloads SET progress_account=OLD.progress_account WHERE id=NEW.id;
             END;"
        ))?;
        guard_plex_history(&conn)?;
        conn.commit()?;
        let open_library_conn = |path: &Path| -> Result<Mutex<Connection>> {
            let extra = Connection::open(path)?;
            extra.busy_timeout(timeout)?;
            // Cap SQLite's page cache on blob connections so large library rows
            // do not keep tens of MB of raw pages resident in memory.
            extra.execute_batch("PRAGMA foreign_keys = ON; PRAGMA cache_size = -8000;")?;
            Ok(Mutex::new(extra))
        };
        let library_reader = database.as_deref().map(open_library_conn).transpose()?;
        let library_writer = database.as_deref().map(open_library_conn).transpose()?;
        let storage = Self {
            plex_lock_dir: database
                .as_ref()
                .map(|path| path.with_added_extension("plex-locks")),
            download_lock_dir: database.map(|path| path.with_added_extension("download-locks")),
            download_claims: Mutex::default(),
            conn: Mutex::new(db),
            library_reader,
            library_writer,
        };
        {
            let registry = storage.download_registry()?;
            storage.repair_downloads(&registry)?;
        }
        Ok(storage)
    }

    fn ensure_default_profile(tx: &rusqlite::Transaction<'_>) -> Result<()> {
        let migrated: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('profiles') WHERE name='is_default')",
            [],
            |row| row.get(0),
        )?;
        if !migrated {
            // Keep the active profile's storage key so downloads, other accounts,
            // library caches and settings remain scoped to the same person.
            // Never promote a locked or previously used Plex Home member.
            tx.execute_batch("
                ALTER TABLE profiles ADD COLUMN is_default INTEGER NOT NULL DEFAULT 0;
                UPDATE profiles SET is_default=1 WHERE id='default' AND plex_home_uuid IS NULL;
                INSERT OR IGNORE INTO plex_links
                    (profile_id, owner_id, account_name, account_token, member_id, member_name, member_token)
                SELECT p.id, a.owner_uuid, coalesce(owner.name, 'Plex'), a.auth_token,
                       p.plex_home_uuid, p.name, session.auth_token
                FROM profiles p JOIN profile_sessions session ON session.profile_id=p.id
                JOIN plex_account a ON a.id=1
                LEFT JOIN profiles owner ON owner.plex_home_uuid=a.owner_uuid
                WHERE p.is_active=1 AND p.plex_home_uuid IS NOT NULL AND p.plex_available=1
                  AND EXISTS (SELECT 1 FROM servers s WHERE s.profile_id=p.id
                              AND s.server_type='plex' AND s.linked_owner IS NULL);
                UPDATE servers SET linked_owner=(SELECT owner_uuid FROM plex_account WHERE id=1),
                    is_owned=is_owned AND (SELECT plex_home_uuid FROM profiles WHERE id=servers.profile_id)
                                          =(SELECT owner_uuid FROM plex_account WHERE id=1)
                WHERE server_type='plex' AND linked_owner IS NULL AND EXISTS (
                    SELECT 1 FROM plex_links l JOIN profiles p ON l.profile_id=p.id
                    WHERE p.id=servers.profile_id AND p.is_active=1 AND p.plex_home_uuid=l.member_id
                      AND l.owner_id=(SELECT owner_uuid FROM plex_account WHERE id=1));
                UPDATE profiles SET name='Default', is_default=1, plex_home_uuid=NULL,
                    avatar_url=NULL, plex_protected=0
                WHERE is_active=1 AND plex_home_uuid IS NOT NULL AND plex_available=1
                  AND NOT EXISTS (SELECT 1 FROM profiles WHERE is_default=1)
                  AND EXISTS (SELECT 1 FROM profile_sessions WHERE profile_id=profiles.id)
                  AND NOT EXISTS (SELECT 1 FROM servers WHERE profile_id=profiles.id
                                  AND server_type='plex' AND linked_owner IS NULL);
                UPDATE profiles SET is_active=0 WHERE plex_home_uuid IS NOT NULL;
            ")?;
        }
        tx.execute_batch("
            INSERT INTO profiles(id,name,is_default)
                SELECT 'default','Default',1 WHERE NOT EXISTS (SELECT 1 FROM profiles WHERE is_default=1);
            UPDATE profiles SET is_active=1 WHERE is_default=1
                AND NOT EXISTS (SELECT 1 FROM profiles WHERE is_active=1 AND plex_home_uuid IS NULL);
        ")?;
        Ok(())
    }

    // ---- Profiles ----

    pub fn list_profiles(&self) -> Result<Vec<UserProfile>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, avatar_url, plex_home_uuid, pin_hash, is_active, plex_protected FROM profiles WHERE plex_home_uuid IS NULL ORDER BY is_default DESC, rowid ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let pin_hash: Option<String> = r.get(4)?;
                Ok(UserProfile {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    avatar_url: r.get(2)?,
                    plex_home_uuid: r.get(3)?,
                    is_pin_protected: pin_hash.is_some() || r.get::<_, bool>(6)?,
                    is_active: r.get::<_, i64>(5)? != 0,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn active_profile(&self) -> Result<UserProfile> {
        let profiles = self.list_profiles()?;
        profiles
            .into_iter()
            .find(|p| p.is_active)
            .ok_or_else(|| CinlumError::NotFound {
                message: "No active profile".into(),
            })
    }

    pub fn create_profile(
        &self,
        name: String,
        avatar_url: Option<String>,
        plex_home_uuid: Option<String>,
        pin: Option<String>,
    ) -> Result<UserProfile> {
        let name = name.trim().to_owned();
        if name.is_empty() || plex_home_uuid.is_some() {
            return Err(CinlumError::InvalidInput {
                message: "Enter a local Cinlum profile name.".into(),
            });
        }
        let id = uuid::Uuid::new_v4().to_string();
        let pin_hash = pin.map(|p| hash_pin(&p));
        let conn = self.conn.lock().unwrap();
        // A second engine can share this database. Check the name under the same
        // SQLite write lock as the insert, including case-insensitive matches.
        let inserted = conn.execute(
            "INSERT INTO profiles (id, name, avatar_url, plex_home_uuid, pin_hash, is_active)
             SELECT ?1, ?2, ?3, NULL, ?4, 0 WHERE NOT EXISTS (
                 SELECT 1 FROM profiles WHERE plex_home_uuid IS NULL AND name=?2 COLLATE NOCASE
             )",
            params![id, name, avatar_url, pin_hash],
        )?;
        if inserted == 0 {
            return Err(CinlumError::InvalidInput {
                message: "A Cinlum profile with that name already exists.".into(),
            });
        }
        Ok(UserProfile {
            id,
            name,
            avatar_url,
            plex_home_uuid,
            is_pin_protected: pin_hash.is_some(),
            is_active: false,
        })
    }

    pub fn switch_profile(&self, identifier: &str, pin: Option<&str>) -> Result<UserProfile> {
        let mut db = self.conn.lock().unwrap();
        // A deletion on another connection must not retire the selected
        // profile between validation and deactivating the previous profile.
        let conn = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let row: Option<StoredProfileRow> = conn
            .query_row(
                "SELECT id, name, avatar_url, plex_home_uuid, pin_hash FROM profiles
                 WHERE plex_home_uuid IS NULL AND (id = ?1 OR name = ?1 COLLATE NOCASE) ORDER BY id = ?1 DESC LIMIT 1",
                params![identifier],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;

        let (id, name, avatar_url, plex_home_uuid, pin_hash) =
            row.ok_or_else(|| CinlumError::NotFound {
                message: format!("Profile '{}' not found", identifier),
            })?;

        if let Some(expected_hash) = &pin_hash {
            match pin {
                Some(supplied) if &hash_pin(supplied) == expected_hash => {}
                _ => {
                    return Err(CinlumError::Auth {
                        message: "Invalid or missing profile PIN".into(),
                    });
                }
            }
        }

        conn.execute("UPDATE profiles SET is_active = (id = ?1)", params![id])?;
        conn.commit()?;

        Ok(UserProfile {
            id,
            name,
            avatar_url,
            plex_home_uuid,
            is_pin_protected: pin_hash.is_some(),
            is_active: true,
        })
    }

    pub(crate) fn require_deletable_profile(&self, profile_id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        if conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM profiles WHERE id=?1 AND is_default=1)",
            [profile_id],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(CinlumError::InvalidInput {
                message: "Cannot delete default profile".into(),
            });
        }
        Ok(())
    }

    fn reconcile_profile_cleanup(
        db: &mut Connection,
        registry: &DownloadRegistry<'_>,
        retired_profile: Option<&str>,
        retired_download: Option<&str>,
    ) -> Result<()> {
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let pending = {
            let mut query = tx.prepare(
                "SELECT p.download_id, p.local_path FROM pending_profile_cleanup p
                 JOIN downloads d ON d.id=p.download_id
                 WHERE (?1 IS NULL OR d.profile_id=?1) AND (?2 IS NULL OR d.id=?2)",
            )?;
            query
                .query_map(params![retired_profile, retired_download], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (id, path) in pending {
            // After rollback, the caller has retired every worker in the
            // deletion set. At startup other processes may still own rows.
            if retired_profile.is_none() && registry.is_live(&id)? {
                continue;
            }
            match std::fs::symlink_metadata(&path) {
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    tx.execute(
                        "DELETE FROM downloads WHERE id=?1 AND local_path=?2",
                        params![id, path],
                    )?;
                }
                // Retry an inconclusive check next time the database opens.
                Err(_) => continue,
            }
            tx.execute(
                "DELETE FROM pending_profile_cleanup WHERE download_id=?1",
                [id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn delete_profile(&self, profile_id: &str) -> Result<()> {
        let registry = self.download_registry()?;
        for row in self.list_downloads(profile_id)? {
            registry.require_idle(&row.id)?;
        }
        self.delete_retired_profile(
            profile_id,
            &registry,
            self.plex_link_lock(profile_id, true)?,
        )
    }

    pub(crate) fn delete_retired_profile(
        &self,
        profile_id: &str,
        registry: &DownloadRegistry<'_>,
        _link: Option<File>,
    ) -> Result<()> {
        self.require_deletable_profile(profile_id)?;
        let mut db = self.conn.lock().unwrap();
        let paths = Self::journal_download_cleanup(&mut db, profile_id, None)?;
        let result = Self::remove_profile_data(&mut db, profile_id, paths);
        if result.is_err() {
            Self::reconcile_profile_cleanup(&mut db, registry, Some(profile_id), None)?;
        }
        result
    }

    // A single download and a whole profile use the same durable intent.
    // Only journal paths whose last reference is in the deletion set.
    fn journal_download_cleanup(
        db: &mut Connection,
        profile_id: &str,
        download_id: Option<&str>,
    ) -> Result<Vec<String>> {
        let journal = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let paths = {
            let mut query = journal.prepare(
                "SELECT DISTINCT local_path FROM downloads AS d
                 WHERE profile_id=?1 AND (?2 IS NULL OR id=?2)
                 AND local_path IS NOT NULL AND NOT EXISTS (
                     SELECT 1 FROM downloads AS other WHERE other.local_path=d.local_path
                     AND (other.profile_id<>?1 OR (?2 IS NOT NULL AND other.id<>?2))
                 ) ORDER BY local_path",
            )?;
            query
                .query_map(params![profile_id, download_id], |row| {
                    row.get::<_, String>(0)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for path in &paths {
            // A queued or paused download may not have opened its file yet.
            let missing = std::fs::symlink_metadata(path)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
            journal.execute(
                "INSERT OR REPLACE INTO pending_profile_cleanup(download_id, local_path)
                SELECT id, local_path FROM downloads
                WHERE profile_id=?1 AND local_path=?2 AND (NOT ?3 OR status='completed')",
                params![profile_id, path, missing],
            )?;
        }
        journal.commit()?;
        Ok(paths)
    }

    fn remove_profile_data(
        db: &mut Connection,
        profile_id: &str,
        paths: Vec<String>,
    ) -> Result<()> {
        let conn = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for table in [
            "downloads",
            "servers",
            "library_cache",
            "settings",
            "offline_watch_queue",
            "sync_rules",
            "recent_watch_rooms",
            "scoped_track_prefs",
            "profile_sessions",
            "home_cache",
        ] {
            conn.execute(
                &format!("DELETE FROM {table} WHERE profile_id=?1"),
                [profile_id],
            )?;
        }
        conn.execute("DELETE FROM profiles WHERE id = ?1", params![profile_id])?;
        let active_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM profiles WHERE is_active = 1",
            [],
            |r| r.get(0),
        )?;
        if active_count == 0 {
            conn.execute("UPDATE profiles SET is_active = 1 WHERE is_default=1", [])?;
        }
        // SQL failures before this point leave all files intact. Commit
        // cascades the journal away; rollback restores it for reconciliation.
        for path in paths {
            Self::remove_unreferenced_file(&conn, &path)?;
        }
        conn.commit()?;
        Ok(())
    }

    pub fn cached_home(
        &self,
        server_id: &str,
    ) -> Result<Option<crate::models::ServerHomeSnapshot>> {
        self.cached_home_for_profile(server_id, &self.active_profile()?.id)
    }

    pub(crate) fn cached_home_for_profile(
        &self,
        server_id: &str,
        profile_id: &str,
    ) -> Result<Option<crate::models::ServerHomeSnapshot>> {
        Self::read_home(&self.conn.lock().unwrap(), server_id, profile_id)
    }

    fn read_home(
        conn: &Connection,
        server_id: &str,
        profile_id: &str,
    ) -> Result<Option<ServerHomeSnapshot>> {
        let json: Option<String> = conn
            .query_row(
                "SELECT json FROM home_cache WHERE server_id = ?1 AND profile_id = ?2",
                params![server_id, profile_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(json.and_then(|j| serde_json::from_str(&j).ok()))
    }

    pub fn save_home(&self, home: &crate::models::ServerHomeSnapshot) -> Result<()> {
        let ticket = self.begin_home_refresh()?;
        Self::publish_home(&self.conn.lock().unwrap(), home, ticket)
    }

    // Reserve before any provider await. One bounded counter orders all
    // connections without holding a SQLite transaction during network I/O.
    pub(crate) fn begin_home_refresh(&self) -> Result<i64> {
        Ok(self.conn.lock().unwrap().query_row(
            "INSERT INTO home_refresh_sequence(id,ticket) VALUES(1,1)
             ON CONFLICT(id) DO UPDATE SET ticket=ticket+1 RETURNING ticket",
            [],
            |row| row.get(0),
        )?)
    }

    // Network requests finish before this transaction begins. A newer ticket
    // orders live results, but missing rows must come from the latest commit.
    pub(crate) fn merge_home(
        &self,
        server: &ServerConnection,
        ticket: i64,
        merge: impl FnOnce(ServerHomeSnapshot) -> ServerHomeSnapshot,
    ) -> Result<ServerHomeSnapshot> {
        let mut db = self.conn.lock().unwrap();
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let cached = Self::read_home(&tx, &server.id, &server.profile_id)?;
        let home = merge(Self::home_for_connection(server, cached));
        Self::publish_home(&tx, &home, ticket)?;
        tx.commit()?;
        Ok(home)
    }

    pub(crate) fn home_for_connection(
        server: &ServerConnection,
        cached: Option<ServerHomeSnapshot>,
    ) -> ServerHomeSnapshot {
        let mut home = cached
            .filter(|h| {
                h.server.profile_id == server.profile_id
                    && h.server.access_token == server.access_token
            })
            .unwrap_or_else(|| ServerHomeSnapshot {
                server: server.clone(),
                libraries: vec![],
                hubs: vec![],
                error: None,
            });
        home.server = server.clone();
        home
    }

    fn publish_home(conn: &Connection, home: &ServerHomeSnapshot, ticket: i64) -> Result<()> {
        conn.execute(
            "INSERT INTO home_cache (profile_id, server_id, json, ticket)
            SELECT profile_id,id,?3,?5 FROM servers WHERE profile_id=?1 AND id=?2 AND access_token=?4
            ON CONFLICT(profile_id, server_id) DO UPDATE SET json=excluded.json,ticket=excluded.ticket
            WHERE home_cache.ticket < excluded.ticket",
            params![
                home.server.profile_id,
                home.server.id,
                serde_json::to_string(home)?,
                home.server.access_token,
                ticket
            ],
        )?;
        Ok(())
    }

    fn library_reader(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.library_reader
            .as_ref()
            .unwrap_or(&self.conn)
            .lock()
            .unwrap()
    }

    fn library_writer(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.library_writer
            .as_ref()
            .unwrap_or(&self.conn)
            .lock()
            .unwrap()
    }

    /// Lightweight metadata lookup that avoids reading multi-megabyte JSON blobs.
    pub fn cached_library_saved_at(
        &self,
        scope: &crate::services::library_cache::LibraryCacheScope,
    ) -> Result<Option<i64>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT saved_at FROM library_cache
                WHERE profile_id=?1 AND server_id=?2 AND cache_key=?3",
                params![scope.profile_id, scope.server_id, scope.key],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn cached_library(
        &self,
        scope: &crate::services::library_cache::LibraryCacheScope,
    ) -> Result<Option<crate::services::library_cache::CachedLibraryPage>> {
        let row: Option<(String, i64, i64)> = {
            let conn = self.library_reader();
            conn.query_row(
                "SELECT json, saved_at, accessed_at FROM library_cache
                WHERE profile_id=?1 AND server_id=?2 AND cache_key=?3",
                params![scope.profile_id, scope.server_id, scope.key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
        };
        if let Some((_, _, accessed_at)) = &row {
            let now = crate::services::library_cache::now_seconds();
            // Skip redundant WAL writes on rapid revisits, and never stall a
            // read if a background save currently owns the writer connection.
            if now.saturating_sub(*accessed_at) >= 60 {
                let target = self.library_writer.as_ref().unwrap_or(&self.conn);
                if let Ok(conn) = target.try_lock() {
                    // A read-only disk still has useful offline data.
                    let _ = conn.execute(
                        "UPDATE library_cache SET accessed_at=?4 WHERE profile_id=?1 AND server_id=?2 AND cache_key=?3",
                        params![scope.profile_id, scope.server_id, scope.key, now],
                    );
                }
            }
        }
        Ok(row.and_then(|(json, saved_at, _)| {
            serde_json::from_str::<crate::LibraryPage>(&json)
                .ok()
                .filter(|page| page.total_count == Some(page.items.len() as i32))
                .map(|page| crate::services::library_cache::CachedLibraryPage {
                    page,
                    saved_at,
                    bytes: json.len(),
                })
        }))
    }

    pub fn library_cache_revision(
        &self,
        scope: &crate::services::library_cache::LibraryCacheScope,
    ) -> u64 {
        self.conn.lock().unwrap().query_row(
            "SELECT COALESCE((SELECT revision FROM library_revisions WHERE profile_id=?1 AND server_id=?2),0)",
            params![scope.profile_id,scope.server_id],|row| row.get::<_,i64>(0)
        ).unwrap_or(-1) as u64
    }

    // The generation covers the fetch. Retiring tickets covers the subsequent
    // blocking saves. Both must commit with the mutation, across connections.
    fn invalidate_library_refreshes(tx: &Connection, profile: &str, server: &str) -> Result<()> {
        tx.execute(
            "INSERT INTO library_revisions(profile_id,server_id,revision)
            SELECT ?1,?2,1 WHERE EXISTS(SELECT 1 FROM profiles WHERE id=?1)
            ON CONFLICT(profile_id,server_id) DO UPDATE SET revision=revision+1",
            params![profile, server],
        )?;
        tx.execute(
            "DELETE FROM library_refreshes WHERE profile_id=?1 AND server_id=?2",
            params![profile, server],
        )?;
        Ok(())
    }

    pub(crate) fn reserve_library_refresh(
        &self,
        scope: &crate::services::library_cache::LibraryCacheScope,
        revision: u64,
    ) -> Result<Option<i64>> {
        let conn = self.conn.lock().unwrap();
        let written = conn.execute(
            "INSERT OR REPLACE INTO library_refreshes(profile_id,server_id,cache_key)
            SELECT ?1,?2,?3 WHERE EXISTS(SELECT 1 FROM profiles WHERE id=?1)
            AND COALESCE((SELECT revision FROM library_revisions WHERE profile_id=?1 AND server_id=?2),0)=?4",
            params![scope.profile_id, scope.server_id, scope.key,revision as i64],
        )?;
        Ok((written != 0).then(|| conn.last_insert_rowid()))
    }

    pub fn save_library_if_current(
        &self,
        scope: &crate::services::library_cache::LibraryCacheScope,
        page: &crate::LibraryPage,
        saved_at: i64,
        revision: u64,
    ) -> Result<Option<usize>> {
        let Some(ticket) = self.reserve_library_refresh(scope, revision)? else {
            return Ok(None);
        };
        self.save_library_with_limit(
            scope,
            page,
            saved_at,
            revision,
            ticket,
            crate::services::library_cache::MAX_DISK_BYTES,
        )
    }

    pub(crate) fn save_library_with_limit(
        &self,
        scope: &crate::services::library_cache::LibraryCacheScope,
        page: &crate::LibraryPage,
        saved_at: i64,
        revision: u64,
        ticket: i64,
        limit: usize,
    ) -> Result<Option<usize>> {
        // Serialization and parsing run outside the DB lock, on the caller's worker.
        if page.total_count != Some(page.items.len() as i32) {
            return Err(CinlumError::InvalidInput {
                message: "Only complete libraries can be cached.".into(),
            });
        }
        let json = serde_json::to_string(page)?;
        let bytes = json.len();
        let mut conn = self.library_writer();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Consume once in the same transaction as the upsert. If a replacement
        // completed first its ticket is already gone, even after cache eviction.
        if tx.execute("DELETE FROM library_refreshes WHERE id=?1 AND profile_id=?2 AND server_id=?3 AND cache_key=?4
            AND COALESCE((SELECT revision FROM library_revisions WHERE profile_id=?2 AND server_id=?3),0)=?5",
            params![ticket,scope.profile_id,scope.server_id,scope.key,revision as i64])? == 0 {
            return Ok(None);
        }
        if bytes > limit {
            // Keep the previous rows for offline use, but force another refresh
            // next time. The same transaction also covers this invalidation.
            tx.execute(
                "UPDATE library_cache SET saved_at=0
                 WHERE profile_id=?1 AND server_id=?2 AND cache_key=?3",
                params![scope.profile_id, scope.server_id, scope.key],
            )?;
            tx.commit()?;
            return Ok(Some(bytes));
        }
        let written=tx.execute("INSERT INTO library_cache(profile_id,server_id,cache_key,json,bytes,saved_at,accessed_at)
            SELECT ?1,?2,?3,?4,?5,?6,?6 WHERE EXISTS(SELECT 1 FROM profiles WHERE id=?1)
            ON CONFLICT(profile_id,server_id,cache_key)
            DO UPDATE SET json=excluded.json,bytes=excluded.bytes,saved_at=excluded.saved_at,accessed_at=excluded.accessed_at",
            params![scope.profile_id,scope.server_id,scope.key,json,bytes as i64,saved_at])?;
        if written == 0 {
            return Ok(None);
        }
        loop {
            let (count, weight): (i64, i64) = tx.query_row(
                "SELECT count(*),coalesce(sum(bytes),0) FROM library_cache",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            if count <= 12 && weight <= limit as i64 {
                break;
            }
            // A clock correction can make this write older than every cached row.
            tx.execute(
                "DELETE FROM library_cache WHERE rowid=(
                    SELECT rowid FROM library_cache
                    WHERE NOT (profile_id=?1 AND server_id=?2 AND cache_key=?3)
                    ORDER BY accessed_at,rowid LIMIT 1)",
                params![scope.profile_id, scope.server_id, scope.key],
            )?;
        }
        tx.commit()?;
        Ok(Some(bytes))
    }

    pub fn save_library(
        &self,
        scope: &crate::services::library_cache::LibraryCacheScope,
        page: &crate::LibraryPage,
        saved_at: i64,
    ) -> Result<usize> {
        self.save_library_if_current(scope, page, saved_at, self.library_cache_revision(scope))?
            .ok_or_else(|| CinlumError::NotFound {
                message: "The library cache was invalidated.".into(),
            })
    }

    pub fn expire_library_cache(&self, server_id: &str, profile_id: &str) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::expire_library_pages(&tx, profile_id, server_id)?;
        tx.commit()?;
        Ok(())
    }

    // Keep an earlier uncertainty while another request is in flight.
    // Rejection removes only that attempt, even across engine instances.
    pub(crate) fn begin_plex_match(
        &self,
        scope: &MetadataScope,
        item: &str,
        guid_hash: Option<&str>,
    ) -> Result<i64> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO plex_match_checks(item_key, guid_hash) VALUES(?1, ?2)",
            params![scope.item_key(item), guid_hash],
        )?;
        let attempt = tx.last_insert_rowid();
        // Plex can apply the request even if this process never receives
        // its response. Commit the guard and expire pre-write reads together.
        Self::expire_plex_pages(&tx, scope)?;
        tx.commit()?;
        Ok(attempt)
    }

    pub(crate) fn reject_plex_match(&self, attempt: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        if conn
            .execute("DELETE FROM plex_match_checks WHERE attempt=?1", [attempt])
            .is_err()
        {
            // Keep the rejection durable even when cleanup cannot delete the row.
            conn.execute(
                "INSERT OR IGNORE INTO plex_match_rejections VALUES(?1)",
                [attempt],
            )?;
        }
        Ok(())
    }

    pub(crate) fn finish_plex_match(&self, attempt: i64, confirmed: bool) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // A successful retry says nothing about when Plex will apply an
        // earlier unanswered request. Only relax the check if the entire
        // history is confirmed. Otherwise the latest intent stays binding,
        // including an Unmatch with no eligible Watchlist target.
        if confirmed {
            tx.execute(
                "UPDATE plex_match_checks SET confirmed=1, guid_hash=NULL
                 WHERE attempt=?1 AND NOT EXISTS (
                     SELECT 1 FROM plex_match_checks AS prior
                     WHERE prior.item_key=plex_match_checks.item_key
                       AND prior.attempt < ?1 AND prior.confirmed=0 AND prior.attempt NOT IN (SELECT attempt FROM plex_match_rejections)
                 )",
                [attempt],
            )?;
        }
        // The surviving row now carries any earlier uncertainty. A late
        // completion cannot modify a newer intent or restore an old one.
        tx.execute(
            "DELETE FROM plex_match_checks WHERE attempt < ?1 AND item_key=(
                SELECT item_key FROM plex_match_checks WHERE attempt=?1)",
            [attempt],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn plex_match_check(
        &self,
        key: &str,
    ) -> Result<Option<crate::clients::plex::item_actions::CatalogCheck>> {
        Ok(self.plex_match_revision(key)?.map(|(_, check)| check))
    }

    pub(crate) fn plex_match_revision(
        &self,
        key: &str,
    ) -> Result<Option<(i64, crate::clients::plex::item_actions::CatalogCheck)>> {
        use crate::clients::plex::item_actions::CatalogCheck;
        let conn = self.conn.lock().unwrap();
        // Retry only local cleanup. Never repeat the rejected provider request.
        if conn.query_row("SELECT EXISTS(SELECT 1 FROM plex_match_rejections)", [], |r| r.get::<_,bool>(0))?
            && conn.execute("DELETE FROM plex_match_checks WHERE attempt IN (SELECT attempt FROM plex_match_rejections)", []).is_ok() {
            let _ = conn.execute("DELETE FROM plex_match_rejections WHERE attempt NOT IN (SELECT attempt FROM plex_match_checks)", []);
        }
        let check = conn.query_row(
            "SELECT attempt, confirmed, guid_hash FROM plex_match_checks
             WHERE item_key=?1 AND attempt NOT IN (SELECT attempt FROM plex_match_rejections) ORDER BY attempt DESC LIMIT 1",
            [key],
            |row| {
                let check = if row.get::<_, bool>(1)? {
                    CatalogCheck::FreshLookup
                } else if let Some(hash) = row.get(2)? {
                    CatalogCheck::AwaitingMatch(hash)
                } else {
                    CatalogCheck::AwaitingUnmatch
                };
                Ok((row.get(0)?, check))
            },
        );
        Ok(check.optional()?)
    }

    // Matches belong to the machine. Only invalidate freshness and outstanding
    // refreshes here. Each connection must fetch its own authorized contents.
    pub(crate) fn expire_plex_metadata(&self, server: &ServerConnection) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::expire_plex_pages(&tx, &MetadataScope::for_server(server))?;
        tx.commit()?;
        Ok(())
    }

    fn expire_plex_pages(tx: &Connection, scope: &MetadataScope) -> Result<()> {
        let machine = match scope {
            MetadataScope::Machine(machine) => machine,
            MetadataScope::Connection(owner) => {
                return Self::expire_library_pages(tx, &owner.profile_id, &owner.server_id);
            }
        };
        let connections = tx
            .prepare(
                "SELECT profile_id, id FROM servers WHERE server_type='plex' AND machine_id=?1",
            )?
            .query_map([machine], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (profile, id) in connections {
            Self::expire_library_pages(tx, &profile, &id)?;
        }
        Ok(())
    }

    fn expire_library_pages(tx: &Connection, profile_id: &str, server_id: &str) -> Result<()> {
        Self::invalidate_library_refreshes(tx, profile_id, server_id)?;
        tx.execute(
            "UPDATE library_cache SET saved_at=0
            WHERE server_id=?1 AND profile_id=?2",
            params![server_id, profile_id],
        )?;
        Ok(())
    }

    pub fn linked_plex_accounts(&self, local: &str) -> Result<Vec<LinkedPlexAccount>> {
        let conn = self.conn.lock().unwrap();
        let mut query = conn.prepare("SELECT owner_id,account_name,member_id,member_name FROM plex_links WHERE profile_id=?1 ORDER BY account_name,owner_id")?;
        let mut servers = conn.prepare(
            "SELECT id FROM servers WHERE profile_id=?1 AND linked_owner=?2 ORDER BY id",
        )?;
        let accounts = query
            .query_map([local], |row| {
                let id: String = row.get(0)?;
                let server_ids = servers
                    .query_map(params![local, id], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                Ok(LinkedPlexAccount {
                    id,
                    account_name: row.get(1)?,
                    member_id: row.get(2)?,
                    member_name: row.get(3)?,
                    server_ids,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(accounts)
    }

    pub fn link_account_token(&self, local: &str, owner: &str) -> Result<String> {
        self.link_account_session(local, owner)
            .map(|(token, _)| token)
    }

    pub fn link_account_session(&self, local: &str, owner: &str) -> Result<(String, String)> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row(
            "SELECT account_token,revision FROM plex_links WHERE profile_id=?1 AND owner_id=?2",
            params![local, owner],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }

    // A linked HTTP file probe pins the local credentials for its short
    // request. Writers fail fast instead of holding SQLite or a UI thread
    // across network I/O. Lock files remain stable across engine instances.
    pub(crate) fn plex_link_lock(&self, profile: &str, exclusive: bool) -> Result<Option<File>> {
        let Some(dir) = &self.plex_lock_dir else {
            // In-memory storage has no shared engine or playback client.
            return Ok(None);
        };
        std::fs::create_dir_all(dir)?;
        let name = crate::encoding::hex_lower(&Sha256::digest(profile.as_bytes()));
        let file = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join(name))?;
        let lock = if exclusive {
            file.try_lock()
        } else {
            file.try_lock_shared()
        };
        match lock {
            Ok(()) => Ok(Some(file)),
            Err(std::fs::TryLockError::WouldBlock) => Err(CinlumError::Network {
                message:
                    "Plex is checking playback or changing accounts. Please retry in a moment."
                        .into(),
            }),
            Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
        }
    }

    /// Distinguish an explicitly manual connection from a stale or broken link
    /// in one read. Server IDs are caller supplied and carry no transport policy.
    pub(crate) fn plex_route_member(&self, server: &ServerConnection) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        let link = conn
            .query_row(
                "SELECT s.linked_owner, l.member_token FROM servers s
             LEFT JOIN plex_links l ON l.profile_id=s.profile_id AND l.owner_id=s.linked_owner
                AND l.member_id=s.user_id
             WHERE s.profile_id=?1 AND s.id=?2 AND s.server_type='plex'
               AND s.machine_id=?3 AND s.access_token=?4 AND s.user_id IS ?5",
                params![
                    server.profile_id,
                    server.id,
                    server.machine_id,
                    server.access_token,
                    server.user_id
                ],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                    ))
                },
            )
            .optional()?;
        match link {
            Some((None, None)) if !server.plex_linked => Ok(None),
            Some((Some(_), Some(member))) if server.plex_linked && !member.is_empty() => {
                Ok(Some(member))
            }
            _ => Err(CinlumError::Network {
                message: "Plex connection changed. Refresh the server and try again.".into(),
            }),
        }
    }

    pub fn server_link(
        &self,
        server: &ServerConnection,
    ) -> Result<Option<(String, String, String)>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row("SELECT l.account_token,l.owner_id,l.member_token FROM plex_links l JOIN servers s
            ON s.linked_owner=l.owner_id AND s.profile_id=l.profile_id WHERE s.id=?1 AND s.profile_id=?2",
            params![server.id,server.profile_id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?)
    }

    pub fn commit_plex_link(&self, update: PlexLinkUpdate<'_>) -> Result<()> {
        let PlexLinkUpdate {
            local,
            owner,
            account_token,
            member,
            member_token,
            servers,
            expected_revision,
        } = update;
        let _link = self.plex_link_lock(local, true)?;
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let active: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM profiles WHERE id=?1 AND is_active=1)",
            [local],
            |r| r.get(0),
        )?;
        if !active {
            return Err(CinlumError::Auth {
                message: "The active profile changed. Please reconnect.".into(),
            });
        }
        if let Some(revision) = expected_revision {
            let current: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM plex_links WHERE profile_id=?1 AND owner_id=?2 AND revision=?3)",
                params![local, owner.id, revision],
                |r| r.get(0),
            )?;
            if !current {
                return Err(CinlumError::Auth {
                    message: "This Plex connection changed. Reopen its account settings.".into(),
                });
            }
        }
        let mut affected = tx
            .prepare("SELECT id FROM servers WHERE profile_id=?1 AND linked_owner=?2")?
            .query_map(params![local, owner.id], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<std::collections::HashSet<_>>>()?;
        affected.extend(servers.iter().map(|server| server.id.clone()));
        for table in ["home_cache", "library_cache"] {
            tx.execute(
                &format!(
                    "DELETE FROM {table} WHERE profile_id=?1 AND server_id IN
                (SELECT id FROM servers WHERE profile_id=?1 AND linked_owner=?2)"
                ),
                params![local, owner.id],
            )?;
        }
        tx.execute(
            "DELETE FROM servers WHERE profile_id=?1 AND linked_owner=?2",
            params![local, owner.id],
        )?;
        tx.execute("INSERT OR REPLACE INTO plex_links(profile_id,owner_id,account_name,account_token,member_id,member_name,member_token,revision)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",params![local,owner.id,owner.name,account_token,member.id,member.name,member_token,uuid::Uuid::new_v4().to_string()])?;
        for server in servers {
            tx.execute("INSERT INTO servers(id,name,server_type,base_url,alternate_urls_json,access_token,user_id,machine_id,is_owned,profile_id,linked_owner)
                VALUES(?1,?2,'plex',?3,?4,?5,?6,?7,?8,?9,?10)",
                params![server.id,server.name,server.base_url,serde_json::to_string(&server.alternate_urls)?,server.access_token,member.id,server.machine_id,server.is_owned,local,owner.id])?;
        }
        for server_id in affected {
            Self::invalidate_library_refreshes(&tx, local, &server_id)?;
        }
        tx.commit()?;
        Ok(())
    }

    // An in-flight connectivity probe must never reinsert a disconnected server.
    pub fn update_server_route(
        &self,
        server: &ServerConnection,
        old_base: &str,
        old_alternates: &[String],
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("UPDATE servers SET base_url=?1,alternate_urls_json=?2
            WHERE profile_id=?3 AND id=?4 AND access_token=?5 AND base_url=?6 AND alternate_urls_json=?7",
            params![server.base_url,serde_json::to_string(&server.alternate_urls)?,server.profile_id,server.id,server.access_token,
                old_base,serde_json::to_string(old_alternates)?])?;
        Ok(())
    }

    // ---- Servers ----

    pub fn upsert_server(&self, server: &ServerConnection) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let st = match server.server_type {
            ServerType::Plex => "plex",
            ServerType::Jellyfin => "jellyfin",
            ServerType::Emby => "emby",
        };
        let alt_json = serde_json::to_string(&server.alternate_urls)?;
        let changed = conn.execute(
            "INSERT INTO servers (id, name, server_type, base_url, alternate_urls_json, access_token, user_id, machine_id, is_owned, profile_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(id, profile_id) DO UPDATE SET
                name = excluded.name,
                server_type = excluded.server_type,
                base_url = excluded.base_url,
                alternate_urls_json = excluded.alternate_urls_json,
                access_token = excluded.access_token,
                user_id = excluded.user_id,
                machine_id = excluded.machine_id,
                is_owned = excluded.is_owned,
                profile_id = excluded.profile_id
             WHERE servers.linked_owner IS NULL",
            params![
                server.id,
                server.name,
                st,
                server.base_url,
                alt_json,
                server.access_token,
                server.user_id,
                server.machine_id,
                if server.is_owned { 1 } else { 0 },
                server.profile_id
            ],
        )?;
        if changed == 0 {
            return Err(CinlumError::InvalidInput {
                message: "This server is linked to a Plex account. Disconnect it before adding it manually.".into(),
            });
        }
        Ok(())
    }

    pub fn list_servers(&self, profile_id: &str) -> Result<Vec<ServerConnection>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, server_type, base_url, alternate_urls_json, access_token, user_id, machine_id, is_owned, profile_id, linked_owner IS NOT NULL
             FROM servers WHERE profile_id = ?1 ORDER BY name ASC",
        )?;
        let rows = stmt
            .query_map(params![profile_id], |r| {
                let st_str: String = r.get(2)?;
                let server_type = match st_str.as_str() {
                    "jellyfin" => ServerType::Jellyfin,
                    "emby" => ServerType::Emby,
                    _ => ServerType::Plex,
                };
                let alt_json: String = r.get(4)?;
                let alternate_urls: Vec<String> =
                    serde_json::from_str(&alt_json).unwrap_or_default();
                Ok(ServerConnection {
                    plex_linked: r.get(10)?,
                    id: r.get(0)?,
                    name: r.get(1)?,
                    server_type,
                    base_url: r.get(3)?,
                    alternate_urls,
                    access_token: r.get(5)?,
                    user_id: r.get(6)?,
                    machine_id: r.get(7)?,
                    is_owned: r.get::<_, i64>(8)? != 0,
                    is_online: false,
                    profile_id: r.get(9)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn get_server(&self, server_id: &str) -> Result<ServerConnection> {
        let profile = self.active_profile()?;
        self.get_server_for_profile(server_id, &profile.id)
    }

    pub fn get_server_for_profile(
        &self,
        server_id: &str,
        profile_id: &str,
    ) -> Result<ServerConnection> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, name, server_type, base_url, alternate_urls_json, access_token, user_id, machine_id, is_owned, profile_id, linked_owner IS NOT NULL
             FROM servers WHERE id = ?1 AND profile_id = ?2",
            params![server_id,profile_id],
            |r| {
                let st_str: String = r.get(2)?;
                let server_type = match st_str.as_str() {
                    "jellyfin" => ServerType::Jellyfin,
                    "emby" => ServerType::Emby,
                    _ => ServerType::Plex,
                };
                let alt_json: String = r.get(4)?;
                let alternate_urls: Vec<String> =
                    serde_json::from_str(&alt_json).unwrap_or_default();
                Ok(ServerConnection {
                    plex_linked: r.get(10)?,
                    id: r.get(0)?,
                    name: r.get(1)?,
                    server_type,
                    base_url: r.get(3)?,
                    alternate_urls,
                    access_token: r.get(5)?,
                    user_id: r.get(6)?,
                    machine_id: r.get(7)?,
                    is_owned: r.get::<_, i64>(8)? != 0,
                    is_online: false,
                    profile_id: r.get(9)?,
                })
            },
        )
        .optional()?
        .ok_or_else(|| CinlumError::NotFound {
            message: format!("Server '{}' not found", server_id),
        })
    }

    pub fn remove_server(&self, server_id: &str) -> Result<()> {
        let mut db = self.conn.lock().unwrap();
        let conn = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let profile_id: String =
            conn.query_row("SELECT id FROM profiles WHERE is_active=1", [], |row| {
                row.get(0)
            })?;
        let linked: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM servers WHERE profile_id=?1 AND id=?2 AND linked_owner IS NOT NULL)",
            params![profile_id,server_id], |row| row.get(0))?;
        let _link = linked
            .then(|| self.plex_link_lock(&profile_id, true))
            .transpose()?;
        Self::invalidate_library_refreshes(&conn, &profile_id, server_id)?;
        conn.execute(
            "DELETE FROM library_cache WHERE server_id=?1 AND profile_id=?2",
            params![server_id, profile_id],
        )?;
        conn.execute("DELETE FROM home_cache WHERE server_id = ?1 AND profile_id = (SELECT id FROM profiles WHERE is_active=1)", params![server_id])?;
        // A pending member edit would rediscover the disconnected server.
        // Invalidate only its account, before removing the ownership mapping.
        conn.execute(
            "UPDATE plex_links SET revision=?3 WHERE profile_id=?1 AND owner_id=(
                SELECT linked_owner FROM servers WHERE profile_id=?1 AND id=?2
            )",
            params![profile_id, server_id, uuid::Uuid::new_v4().to_string()],
        )?;
        conn.execute("DELETE FROM servers WHERE id = ?1 AND profile_id = (SELECT id FROM profiles WHERE is_active=1)", params![server_id])?;
        conn.execute("DELETE FROM plex_links WHERE profile_id=(SELECT id FROM profiles WHERE is_active=1)
            AND NOT EXISTS (SELECT 1 FROM servers WHERE profile_id=plex_links.profile_id AND linked_owner=plex_links.owner_id)", [])?;
        conn.commit()?;
        Ok(())
    }

    // ---- Settings ----

    // URLs may contain private query parameters. Keep endpoints, keys and
    // endpoint-specific transport permissions together on the original device.
    fn local_setting(name: &str) -> bool {
        matches!(
            name,
            "download_directory"
                | "companion_remote_enabled"
                | "companion_remote_port"
                | "disabled_plex_timeline_proxies"
        ) || name.ends_with("_token")
            || name.ends_with("_api_key")
            || name.ends_with("_url")
    }

    pub fn get_settings(&self, profile_id: &str) -> Result<AppSettings> {
        let conn = self.conn.lock().unwrap();
        let json: Option<String> = conn
            .query_row(
                "SELECT json FROM settings WHERE profile_id = ?1",
                params![profile_id],
                |r| r.get(0),
            )
            .optional()?;
        match json {
            Some(j) => Ok(serde_json::from_str(&j).unwrap_or_default()),
            None => Ok(AppSettings::default()),
        }
    }

    pub fn save_settings(&self, profile_id: &str, settings: &AppSettings) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let mut settings = settings.clone();
        settings.playback_defaults = settings.playback_defaults.normalized();
        if !settings.subtitle_bg_opacity.is_finite() {
            return Err(CinlumError::InvalidInput {
                message: "Subtitle background opacity must be finite.".into(),
            });
        }
        let json = serde_json::to_string_pretty(&settings)?;
        conn.execute(
            "INSERT INTO settings (profile_id, json) VALUES (?1, ?2)
             ON CONFLICT(profile_id) DO UPDATE SET json = excluded.json",
            params![profile_id, json],
        )?;
        Ok(())
    }

    pub fn export_settings_json(&self, profile_id: &str) -> Result<String> {
        let settings = self.get_settings(profile_id)?;
        let mut value = serde_json::to_value(settings)?;
        if let Some(fields) = value.as_object_mut() {
            fields.retain(|name, _| !Self::local_setting(name));
        }
        Ok(serde_json::to_string_pretty(&value)?)
    }

    pub fn import_settings_json(&self, profile_id: &str, json: &str) -> Result<AppSettings> {
        let mut value: serde_json::Value = serde_json::from_str(json)?;
        let fields = value
            .as_object_mut()
            .ok_or_else(|| CinlumError::InvalidInput {
                message: "Settings must be a JSON object.".into(),
            })?;
        let current = serde_json::to_value(self.get_settings(profile_id)?)?;
        if let Some(previous) = current.as_object() {
            fields.retain(|name, _| !Self::local_setting(name));
            for (name, setting) in previous {
                if Self::local_setting(name) {
                    fields.insert(name.clone(), setting.clone());
                }
            }
        }
        let parsed: AppSettings = serde_json::from_value(value)?;
        self.save_settings(profile_id, &parsed)?;
        self.get_settings(profile_id)
    }

    // ---- Downloads ----

    pub(crate) fn download_registry(&self) -> Result<DownloadRegistry<'_>> {
        let local = self.download_claims.lock().unwrap();
        let directory = self.download_lock_dir.as_deref();
        let gate = if let Some(dir) = directory {
            std::fs::create_dir_all(dir)?;
            let file = File::options()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(dir.join("registry.lock"))?;
            file.lock()?;
            Some(file)
        } else {
            None
        };
        Ok(DownloadRegistry {
            directory,
            _gate: gate,
            local,
        })
    }

    fn repair_downloads(&self, registry: &DownloadRegistry<'_>) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        Self::reconcile_profile_cleanup(&mut conn, registry, None, None)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let interrupted = tx
            .prepare("SELECT id FROM downloads WHERE status IN ('queued','downloading')")?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in interrupted {
            if !registry.is_live(&id)? {
                tx.execute("UPDATE downloads SET status='paused' WHERE id=?1", [id])?;
            }
        }
        let legacy = {
            let mut query = tx.prepare(
                "SELECT id, profile_id, server_id, item_id FROM downloads
                 WHERE id NOT LIKE 'download-v2:%' AND id NOT LIKE 'download-v3:%'",
            )?;
            query
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        for (old_id, profile, server, item) in legacy {
            if registry.is_live(&old_id)? {
                continue;
            }
            // Legacy rows did not record the edition. Keep their files available
            // for default offline playback, without claiming an explicit edition.
            let id = scoped_download_id(&profile, &server, &item, "");
            tx.execute(
                "UPDATE downloads SET id=?1 WHERE id=?2",
                params![id, old_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn queue_download(&self, item: &DownloadItem) -> Result<()> {
        // Source resolution can outlive a profile in another engine. Publish
        // only for an existing profile and retire any old cleanup intent.
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM profiles WHERE id=?1)",
            [&item.profile_id],
            |row| row.get::<_, bool>(0),
        )? {
            return Err(CinlumError::NotFound {
                message: "Download profile no longer exists.".into(),
            });
        }
        Self::write_download(&tx, item)?;
        tx.execute(
            "DELETE FROM pending_profile_cleanup WHERE download_id=?1",
            [&item.id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn upsert_download(&self, item: &DownloadItem) -> Result<()> {
        Self::write_download(&self.conn.lock().unwrap(), item)
    }

    fn write_download(conn: &Connection, item: &DownloadItem) -> Result<()> {
        let media_type_json = serde_json::to_string(&item.media_type)?;
        let status = match item.status {
            DownloadStatus::Queued => "queued",
            DownloadStatus::Downloading => "downloading",
            DownloadStatus::Paused => "paused",
            DownloadStatus::Completed => "completed",
            DownloadStatus::Failed => "failed",
        };
        let changed = conn.execute(
            "INSERT INTO downloads (id, server_id, item_id, title, subtitle, media_type_json, thumb_url, status, progress, downloaded_bytes, total_bytes, local_path, error_message, profile_id, version_id, duration_ms, progress_account)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
             ON CONFLICT(id) DO UPDATE SET
                status = excluded.status,
                progress = excluded.progress,
                downloaded_bytes = excluded.downloaded_bytes,
                total_bytes = excluded.total_bytes,
                local_path = excluded.local_path,
                error_message = excluded.error_message,
                version_id = excluded.version_id,
                duration_ms = excluded.duration_ms,
                progress_account = excluded.progress_account
             WHERE downloads.profile_id = excluded.profile_id
               AND downloads.server_id = excluded.server_id
               AND downloads.item_id = excluded.item_id",
            params![
                item.id,
                item.server_id,
                item.item_id,
                item.title,
                item.subtitle,
                media_type_json,
                item.thumb_url,
                status,
                item.progress,
                item.downloaded_bytes,
                item.total_bytes,
                item.local_path,
                item.error_message,
                item.profile_id,
                item.version_id,
                item.duration_ms,
                item.progress_owner.as_ref().map(|owner| &owner.account)
            ],
        )?;
        if changed != 1 {
            return Err(CinlumError::InvalidInput {
                message: "Download identity does not match its stored owner and media item.".into(),
            });
        }
        Ok(())
    }

    pub fn list_downloads(&self, profile_id: &str) -> Result<Vec<DownloadItem>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, server_id, item_id, title, subtitle, media_type_json, thumb_url, status, progress, downloaded_bytes, total_bytes, local_path, error_message, profile_id, version_id, duration_ms, progress_account
             FROM downloads WHERE profile_id = ?1 ORDER BY rowid DESC",
        )?;
        let rows = stmt
            .query_map(params![profile_id], |r| {
                let mt_json: String = r.get(5)?;
                let status_str: String = r.get(7)?;
                let status = match status_str.as_str() {
                    "downloading" => DownloadStatus::Downloading,
                    "paused" => DownloadStatus::Paused,
                    "completed" => DownloadStatus::Completed,
                    "failed" => DownloadStatus::Failed,
                    _ => DownloadStatus::Queued,
                };
                Ok(DownloadItem {
                    id: r.get(0)?,
                    server_id: r.get(1)?,
                    item_id: r.get(2)?,
                    title: r.get(3)?,
                    subtitle: r.get(4)?,
                    media_type: serde_json::from_str(&mt_json)
                        .unwrap_or(crate::models::MediaType::Movie),
                    thumb_url: r.get(6)?,
                    status,
                    progress: r.get(8)?,
                    downloaded_bytes: r.get(9)?,
                    total_bytes: r.get(10)?,
                    local_path: r.get(11)?,
                    error_message: r.get(12)?,
                    profile_id: r.get(13)?,
                    version_id: r.get(14)?,
                    duration_ms: r.get(15)?,
                    progress_owner: match r.get(16)? {
                        Some(account) => Some(ProgressOwner {
                            profile_id: r.get(13)?,
                            server_id: r.get(1)?,
                            account,
                        }),
                        None => None,
                    },
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn find_completed_download(
        &self,
        profile_id: &str,
        server_id: &str,
        item_id: &str,
        version_id: Option<&str>,
    ) -> Result<Option<DownloadItem>> {
        self.completed_copy(profile_id, server_id, item_id, version_id, true)
    }

    pub(crate) fn completed_copy(
        &self,
        profile_id: &str,
        server_id: &str,
        item_id: &str,
        version_id: Option<&str>,
        allow_ownerless: bool,
    ) -> Result<Option<DownloadItem>> {
        let selected =
            version_id.map(|version| scoped_download_id(profile_id, server_id, item_id, version));
        let current = match self.get_server_for_profile(server_id, profile_id) {
            Ok(server) => Some(ProgressOwner::from(&server)),
            Err(CinlumError::NotFound { .. }) => None,
            Err(error) => return Err(error),
        };
        let eligible = |row: &DownloadItem| match (&row.progress_owner, &current) {
            (None, _) => allow_ownerless,
            (Some(_), None) => true,
            (Some(saved), Some(now)) => {
                saved == now
                    || legacy_plex_download_owner(saved, now)
                    || (allow_ownerless && same_plex_viewer(saved, now))
            }
        };
        let mut copy = self
            .list_downloads(profile_id)?
            .into_iter()
            .filter(|row| {
                row.server_id == server_id
                    && row.item_id == item_id
                    && row.status == DownloadStatus::Completed
                    && eligible(row)
                    && selected
                        .as_ref()
                        .is_none_or(|id| matches_download_edition(row, id))
                    && row
                        .local_path
                        .as_ref()
                        .is_some_and(|p| Path::new(p).is_file())
            })
            .min_by_key(|row| (row.progress_owner.is_none(), row.progress_owner != current));
        // Eligibility is evaluated before stripping the history owner. Neither
        // a legacy file nor a peer registration can assign playback history.
        if let Some(row) = &mut copy
            && current.is_some()
            && row.progress_owner != current
        {
            row.progress_owner = None;
        }
        Ok(copy)
    }

    pub(crate) fn shared_download_path(&self, id: &str, path: &str) -> Result<bool> {
        Ok(self.conn.lock().unwrap().query_row(
            "SELECT EXISTS(SELECT 1 FROM downloads WHERE id<>?1 AND local_path=?2)",
            params![id, path],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn owns_download(&self, download_id: &str, profile_id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM downloads WHERE id=?1 AND profile_id=?2)",
            params![download_id, profile_id],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn download_resume_state(
        &self,
        download_id: &str,
        profile_id: &str,
    ) -> Result<Option<DownloadResumeState>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT r.source_fingerprint,r.etag,r.total_bytes,r.final_url_digest,r.prefix_sha256 FROM download_resume r
             JOIN downloads d ON d.id=r.download_id WHERE d.id=?1 AND d.profile_id=?2",
                params![download_id, profile_id],
                |row| {
                    Ok(DownloadResumeState {
                        source_fingerprint: row.get(0)?,
                        final_url_digest: row.get(3)?,
                        prefix_sha256: row.get(4)?,
                        etag: row.get(1)?,
                        total_bytes: row.get::<_, i64>(2)? as u64,
                    })
                },
            )
            .optional()?)
    }

    pub(crate) fn set_download_resume_state(
        &self,
        download_id: &str,
        profile_id: &str,
        state: Option<&DownloadResumeState>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        if let Some(state) = state {
            let total = i64::try_from(state.total_bytes)
                .ok()
                .filter(|total| *total > 0)
                .ok_or_else(|| CinlumError::InvalidInput {
                    message: "Invalid download length.".into(),
                })?;
            conn.execute(
                "INSERT INTO download_resume(download_id,source_fingerprint,etag,total_bytes,final_url_digest,prefix_sha256)
                 SELECT ?1,?3,?4,?5,?6,?7 WHERE EXISTS(SELECT 1 FROM downloads WHERE id=?1 AND profile_id=?2)
                 ON CONFLICT(download_id) DO UPDATE SET source_fingerprint=excluded.source_fingerprint,
                 etag=excluded.etag,total_bytes=excluded.total_bytes,final_url_digest=excluded.final_url_digest,
                 prefix_sha256=excluded.prefix_sha256",
                params![download_id,profile_id,state.source_fingerprint,state.etag,total,state.final_url_digest,state.prefix_sha256],
            )?;
        } else {
            conn.execute(
                "DELETE FROM download_resume WHERE download_id=?1 AND EXISTS
                 (SELECT 1 FROM downloads WHERE id=?1 AND profile_id=?2)",
                params![download_id, profile_id],
            )?;
        }
        Ok(())
    }

    pub(crate) fn pause_download_for_deletion(
        &self,
        download_id: &str,
        profile_id: &str,
    ) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "UPDATE downloads SET status='paused'
             WHERE id=?1 AND profile_id=?2 AND status IN ('queued','downloading')",
            params![download_id, profile_id],
        )?;
        Ok(())
    }

    pub fn remove_download(&self, download_id: &str, profile_id: &str) -> Result<()> {
        let registry = self.download_registry()?;
        if !self.owns_download(download_id, profile_id)? {
            return Ok(());
        }
        registry.require_idle(download_id)?;
        self.remove_retired_download(download_id, profile_id, &registry)
    }

    pub(crate) fn remove_retired_download(
        &self,
        download_id: &str,
        profile_id: &str,
        registry: &DownloadRegistry<'_>,
    ) -> Result<()> {
        let mut db = self.conn.lock().unwrap();
        let paths = Self::journal_download_cleanup(&mut db, profile_id, Some(download_id))?;
        let result = (|| {
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            tx.execute(
                "DELETE FROM downloads WHERE id = ?1 AND profile_id = ?2",
                params![download_id, profile_id],
            )?;
            for path in paths {
                Self::remove_unreferenced_file(&tx, &path)?;
            }
            tx.commit()?;
            Ok(())
        })();
        if result.is_err() {
            Self::reconcile_profile_cleanup(
                &mut db,
                registry,
                Some(profile_id),
                Some(download_id),
            )?;
        }
        result
    }

    fn remove_unreferenced_file(tx: &rusqlite::Transaction<'_>, path: &str) -> Result<()> {
        let shared = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM downloads WHERE local_path=?1)",
            [path],
            |row| row.get::<_, bool>(0),
        )?;
        if !shared
            && let Err(error) = std::fs::remove_file(path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            return Err(error.into());
        }
        Ok(())
    }

    // ---- Sync Rules ----

    pub fn upsert_sync_rule(&self, rule: &SyncRule) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO sync_rules (id, server_id, item_id, title, keep_unwatched_count, include_specials, profile_id, enabled)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(id,profile_id) DO UPDATE SET
                server_id=excluded.server_id,item_id=excluded.item_id,title=excluded.title,
                keep_unwatched_count = excluded.keep_unwatched_count,
                include_specials = excluded.include_specials,
                enabled = excluded.enabled",
            params![
                rule.id,
                rule.server_id,
                rule.item_id,
                rule.title,
                rule.keep_unwatched_count,
                if rule.include_specials { 1 } else { 0 },
                rule.profile_id,
                if rule.enabled { 1 } else { 0 }
            ],
        )?;
        Ok(())
    }

    pub fn list_sync_rules(&self, profile_id: &str) -> Result<Vec<SyncRule>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, server_id, item_id, title, keep_unwatched_count, include_specials, profile_id, enabled
             FROM sync_rules WHERE profile_id = ?1",
        )?;
        let rows = stmt
            .query_map(params![profile_id], |r| {
                Ok(SyncRule {
                    id: r.get(0)?,
                    server_id: r.get(1)?,
                    item_id: r.get(2)?,
                    title: r.get(3)?,
                    keep_unwatched_count: r.get(4)?,
                    include_specials: r.get::<_, i64>(5)? != 0,
                    profile_id: r.get(6)?,
                    enabled: r.get::<_, i64>(7)? != 0,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn remove_sync_rule(&self, rule_id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM sync_rules WHERE id = ?1 AND profile_id=(SELECT id FROM profiles WHERE is_active=1)", params![rule_id])?;
        Ok(())
    }

    // ---- Offline Watch State Sync Queue ----

    pub fn enqueue_offline_watch_state(
        &self,
        profile_id: &str,
        server_id: &str,
        item_id: &str,
        position_ms: i64,
        is_watched: bool,
    ) -> Result<()> {
        let server = self.get_server_for_profile(server_id, profile_id)?;
        self.stage_watch_update(&server, item_id, position_ms, is_watched)
            .map(|_| ())
    }

    pub(crate) fn stage_watch_update(
        &self,
        server: &ServerConnection,
        item_id: &str,
        position_ms: i64,
        is_watched: bool,
    ) -> Result<i64> {
        self.stage_watch_timeline(&server.into(), item_id, position_ms, is_watched, None)
    }

    pub(crate) fn stage_watch_timeline(
        &self,
        owner: &ProgressOwner,
        item_id: &str,
        position_ms: i64,
        is_watched: bool,
        duration_ms: Option<i64>,
    ) -> Result<i64> {
        self.stage_watch_timeline_with(owner, item_id, position_ms, is_watched, duration_ms, Ok)
    }

    pub(crate) fn stage_watch_timeline_with<T>(
        &self,
        owner: &ProgressOwner,
        item_id: &str,
        position_ms: i64,
        is_watched: bool,
        duration_ms: Option<i64>,
        before_commit: impl FnOnce(i64) -> Result<T>,
    ) -> Result<T> {
        let mut connection = self.conn.lock().unwrap();
        let conn =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Queue before sending. A newer position replaces only the matching
        // account and item and gets a new ID, even if a send is cancelled.
        let written=conn.execute("INSERT OR REPLACE INTO offline_watch_queue(profile_id,server_id,item_id,position_ms,is_watched,updated_at,account,duration_ms)
            SELECT ?1,?2,?3,?4,?5,?6,?7,?8 WHERE EXISTS (SELECT 1 FROM profiles WHERE id=?1)",
            params![owner.profile_id,owner.server_id,item_id,position_ms,is_watched,crate::services::library_cache::now_seconds(),owner.account,duration_ms])
            ?;
        if written == 0 {
            return Err(CinlumError::NotFound {
                message: "The playback profile was deleted.".into(),
            });
        }
        // Publish the live delivery claim before any other connection can
        // read this row. No provider request runs inside the transaction.
        let staged = before_commit(conn.last_insert_rowid())?;
        if let Some(duration) = duration_ms
            && duration > 0
            && position_ms >= 0
        {
            Self::update_resume_reads(
                &conn,
                owner,
                item_id,
                if position_ms >= duration {
                    0
                } else {
                    position_ms
                },
            )?;
        }
        conn.commit()?;
        Ok(staged)
    }

    pub(crate) fn begin_resume_read(&self, owner: &ProgressOwner, item: &str) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        // Registration and sampling the pending offset must be atomic with
        // respect to writers on other connections, including other processes.
        conn.execute("INSERT INTO resume_reads(profile_id, server_id, account, item_id, started_at, position_ms)
            VALUES (?1,?2,?3,?4,strftime('%s','now'),(
                SELECT CASE WHEN position_ms >= duration_ms THEN 0 ELSE position_ms END
                FROM offline_watch_queue WHERE profile_id=?1 AND server_id=?2 AND account=?3 AND item_id=?4
                AND duration_ms > 0 AND position_ms >= 0))",
            params![owner.profile_id,owner.server_id,owner.account,item])?;
        Ok(conn.last_insert_rowid())
    }

    pub(crate) fn end_resume_read(&self, id: i64) -> Result<Option<i64>> {
        let conn = self.conn.lock().unwrap();
        // Cleanup can fail after a provider acknowledgement removed the
        // pending row. Read this preparation's slot before falling back.
        let result = conn
            .query_row(
                "DELETE FROM resume_reads WHERE id=?1 RETURNING position_ms",
                [id],
                |row| row.get::<_, Option<i64>>(0),
            )
            .optional()
            .or_else(|_| {
                conn.query_row(
                    "SELECT position_ms FROM resume_reads WHERE id=?1",
                    [id],
                    |row| row.get(0),
                )
                .optional()
            })?;
        result.ok_or_else(|| CinlumError::NotFound {
            message: "The resume observation expired.".into(),
        })
    }

    fn update_resume_reads(
        conn: &Connection,
        owner: &ProgressOwner,
        item: &str,
        position: i64,
    ) -> Result<()> {
        let key = params![
            owner.profile_id,
            owner.server_id,
            owner.account,
            item,
            position
        ];
        if conn
            .execute(
                "UPDATE resume_reads SET position_ms=?5
             WHERE profile_id=?1 AND server_id=?2 AND account=?3 AND item_id=?4",
                key,
            )
            .is_err()
        {
            // A recoverable observer failure must not discard the durable
            // checkpoint. Replace matching slots in the same transaction so
            // even readers on other connections see the new offset after ACK.
            if conn.execute(
                "INSERT OR REPLACE INTO resume_reads
                    (id,profile_id,server_id,account,item_id,position_ms,started_at)
                 SELECT id,profile_id,server_id,account,item_id,?5,started_at
                 FROM resume_reads WHERE profile_id=?1 AND server_id=?2 AND account=?3 AND item_id=?4",
                key,
            ).is_err() {
                // Invalidate stale slots if the observer cannot be rewritten.
                conn.execute(
                    "DELETE FROM resume_reads WHERE profile_id=?1 AND server_id=?2 AND account=?3 AND item_id=?4",
                    params![owner.profile_id, owner.server_id, owner.account, item],
                )?;
            }
        }
        Ok(())
    }

    pub(crate) fn pending_in_other_plex_mode(
        &self,
        owner: &ProgressOwner,
        item: &str,
        before: Option<i64>,
    ) -> Result<bool> {
        Self::peer_history_pending(&self.conn.lock().unwrap(), owner, item, before)
    }

    fn peer_history_pending(
        conn: &Connection,
        owner: &ProgressOwner,
        item: &str,
        before: Option<i64>,
    ) -> Result<bool> {
        // The delivery lock also covers the other registration mode. Both
        // modes can update the same Plex item, but neither may send, discard
        // or claim a pending edit from the other registration.
        let peer = owner
            .account
            .strip_prefix(LINKED_PLEX_ACCOUNT)
            .map(|digest| format!("{MANUAL_PLEX_ACCOUNT}{digest}"))
            .or_else(|| {
                owner
                    .account
                    .strip_prefix(MANUAL_PLEX_ACCOUNT)
                    .map(|digest| format!("{LINKED_PLEX_ACCOUNT}{digest}"))
            });
        if let Some(account) = peer {
            // Compare both queues in one snapshot. AUTOINCREMENT orders
            // checkpoints across registrations. Only the newer one waits.
            return Ok(conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM offline_watch_queue
                 WHERE profile_id=?1 AND server_id=?2 AND account=?3 AND item_id=?4
                 AND (?5 IS NULL OR id < ?5)
                 AND NOT EXISTS (SELECT 1 FROM manual_watch_changes AS receipt
                    WHERE receipt.profile_id=?1 AND receipt.server_id=?2 AND receipt.account=?3
                    AND receipt.item_id=?4 AND receipt.accepted=1
                    AND receipt.checkpoint_id=offline_watch_queue.id)
                 UNION ALL SELECT 1 FROM manual_watch_changes
                 WHERE profile_id=?1 AND server_id=?2 AND account=?3 AND item_id=?4 AND accepted=0)",
                params![owner.profile_id, owner.server_id, account, item, before],
                |row| row.get::<_, bool>(0),
            )?);
        }
        Ok(false)
    }

    // The delivery lock serializes manual requests across processes. Checkpoints
    // are still free to replace one another while the provider request is in flight.
    #[cfg(test)]
    pub(crate) fn journal_watched_change(
        &self,
        owner: &ProgressOwner,
        item: &str,
        watched: bool,
        pending: Option<i64>,
    ) -> Result<bool> {
        self.journal_watch_request(owner, item, watched, pending, "")
    }

    pub(crate) fn journal_watch_request(
        &self,
        owner: &ProgressOwner,
        item: &str,
        watched: bool,
        pending: Option<i64>,
        request_id: &str,
    ) -> Result<bool> {
        // Staging a playback stop does not take the delivery lock. Serialize
        // its commit against both the peer lookup and this journal write.
        let mut connection = self.conn.lock().unwrap();
        let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if Self::peer_history_pending(&tx, owner, item, None)? {
            return Err(CinlumError::InvalidInput {
                message: "This title has unsynced history on the previous Plex connection. Restore that connection and let it sync before editing this title.".into(),
            });
        }
        // Only a request known never to have left this client can be
        // replaced. Move its checkpoint boundary to the latest button press.
        let written = tx.execute(
            "INSERT INTO manual_watch_changes(profile_id,server_id,account,item_id,watched,checkpoint_id,attempted,request_id)
             VALUES(?1,?2,?3,?4,?5,?6,0,?7)
             ON CONFLICT(profile_id,server_id,account,item_id) DO UPDATE SET
                 watched=excluded.watched,checkpoint_id=excluded.checkpoint_id,request_id=excluded.request_id
             WHERE attempted=0 AND accepted=0",
            params![owner.profile_id,owner.server_id,owner.account,item,watched,pending,request_id],
        )?;
        tx.commit()?;
        Ok(written == 1)
    }

    pub(crate) fn mark_watch_attempt(&self, owner: &ProgressOwner, item: &str) -> Result<()> {
        let changed = self.conn.lock().unwrap().execute(
            "UPDATE manual_watch_changes SET attempted=1
             WHERE profile_id=?1 AND server_id=?2 AND account=?3 AND item_id=?4 AND accepted=0",
            params![owner.profile_id, owner.server_id, owner.account, item],
        )?;
        if changed != 1 {
            return Err(CinlumError::Storage {
                message: "The pending watched change is no longer available.".into(),
            });
        }
        Ok(())
    }

    pub(crate) fn manual_watch_items(&self, profile: &str) -> Result<Vec<(ProgressOwner, String)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT server_id,account,item_id FROM manual_watch_changes WHERE profile_id=?1",
        )?;
        Ok(stmt
            .query_map([profile], |row| {
                Ok((
                    ProgressOwner {
                        profile_id: profile.to_owned(),
                        server_id: row.get(0)?,
                        account: row.get(1)?,
                    },
                    row.get(2)?,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn watch_request(
        &self,
        owner: &ProgressOwner,
        item: &str,
    ) -> Result<Option<WatchRequest>> {
        Ok(self
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT request_id,watched,checkpoint_id,accepted FROM manual_watch_changes
             WHERE profile_id=?1 AND server_id=?2 AND account=?3 AND item_id=?4",
                params![owner.profile_id, owner.server_id, owner.account, item],
                |row| {
                    Ok(WatchRequest {
                        request_id: row.get(0)?,
                        watched: row.get(1)?,
                        checkpoint: row.get(2)?,
                        accepted: row.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    pub(crate) fn manual_watch_change(
        &self,
        owner: &ProgressOwner,
        item: &str,
    ) -> Result<Option<(bool, Option<i64>, bool)>> {
        Ok(self
            .watch_request(owner, item)?
            .map(|row| (row.watched, row.checkpoint, row.accepted)))
    }

    pub(crate) fn reject_manual_request(&self, owner: &ProgressOwner, item: &str) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "DELETE FROM manual_watch_changes
             WHERE profile_id=?1 AND server_id=?2 AND account=?3 AND item_id=?4",
            params![owner.profile_id, owner.server_id, owner.account, item],
        )?;
        Ok(())
    }

    pub(crate) fn acknowledge_watched_change(
        &self,
        owner: &ProgressOwner,
        item: &str,
        pending: Option<i64>,
    ) -> Result<WatchReceipt> {
        let mut conn = self.conn.lock().unwrap();
        let mut finish = |defer: bool| -> Result<()> {
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let key = params![owner.profile_id, owner.server_id, owner.account, item];
            let current = tx
                .query_row(
                    "SELECT id FROM offline_watch_queue
                 WHERE profile_id=?1 AND server_id=?2 AND account=?3 AND item_id=?4",
                    key,
                    |row| row.get::<_, i64>(0),
                )
                .optional()?;
            if current.is_none() || current == pending {
                if let Some(id) = current {
                    // A failed DELETE must not make a new preparation use a stale
                    // offset. Leave a zero position until cleanup can run again.
                    let sql = if defer {
                        "UPDATE offline_watch_queue SET position_ms=0 WHERE id=?1"
                    } else {
                        "DELETE FROM offline_watch_queue WHERE id=?1"
                    };
                    tx.execute(sql, [id])?;
                }
                Self::update_resume_reads(&tx, owner, item, 0)?;
            }
            let sql = if defer {
                "UPDATE manual_watch_changes SET accepted=1
                 WHERE profile_id=?1 AND server_id=?2 AND account=?3 AND item_id=?4"
            } else {
                "DELETE FROM manual_watch_changes
                 WHERE profile_id=?1 AND server_id=?2 AND account=?3 AND item_id=?4"
            };
            tx.execute(sql, key)?;
            tx.commit()?;
            Ok(())
        };
        // If even the receipt fails, the original durable record remains
        // available for idempotent retry after restart.
        match finish(false) {
            Ok(()) => Ok(WatchReceipt::Complete),
            Err(error) => {
                finish(true)?;
                Ok(WatchReceipt::CleanupPending(error))
            }
        }
    }

    pub(crate) fn watch_entry_matches(&self, id: i64, server: &ServerConnection) -> Result<bool> {
        Ok(self.watch_timeline(id, server)?.is_some())
    }

    /// Recheck the unique queue ID immediately before replay. A replacement
    /// for the same account and item always has a different ID.
    pub(crate) fn watch_timeline(
        &self,
        id: i64,
        server: &ServerConnection,
    ) -> Result<Option<(Option<i64>, i64)>> {
        Ok(self.conn.lock().unwrap().query_row("SELECT duration_ms,updated_at FROM offline_watch_queue WHERE id=?1 AND account=?2 AND profile_id=?3 AND server_id=?4",params![id,watch_account(server),server.profile_id,server.id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?)
    }

    /// Only playback checkpoints carry a duration. Explicit watched actions
    /// and legacy rows without a verified owner cannot provide resume offsets.
    pub(crate) fn pending_resume_position(
        &self,
        owner: &ProgressOwner,
        item_id: &str,
    ) -> Result<Option<i64>> {
        Ok(self
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT CASE WHEN position_ms >= duration_ms THEN 0 ELSE position_ms END
             FROM offline_watch_queue
             WHERE profile_id=?1 AND server_id=?2 AND item_id=?3 AND account=?4
               AND duration_ms > 0 AND position_ms >= 0",
                params![owner.profile_id, owner.server_id, item_id, owner.account],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub(crate) fn item_watch_update_id(
        &self,
        server: &ServerConnection,
        item_id: &str,
    ) -> Result<Option<i64>> {
        Ok(self.conn.lock().unwrap().query_row(
            "SELECT id FROM offline_watch_queue WHERE profile_id=?1 AND server_id=?2 AND item_id=?3 AND account=?4",
            params![server.profile_id,server.id,item_id,watch_account(server)], |row|row.get(0)
        ).optional()?)
    }

    pub fn take_offline_watch_queue(&self, profile_id: &str) -> Result<Vec<OfflineWatchEntry>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, server_id, item_id, position_ms, is_watched FROM offline_watch_queue WHERE profile_id = ?1 ORDER BY id ASC",
        )?;
        let rows = stmt
            .query_map(params![profile_id], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get::<_, i64>(4)? != 0,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn delete_offline_watch_entry(&self, id: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM offline_watch_queue WHERE id = ?1", params![id])?;
        Ok(())
    }

    // ---- Scoped Track Preferences ----

    pub fn save_scoped_track_pref(&self, profile_id: &str, pref: &ScopedTrackPref) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO scoped_track_prefs (profile_id, item_key, audio_stream_id, subtitle_stream_id, audio_delay_ms, subtitle_delay_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(profile_id, item_key) DO UPDATE SET
                audio_stream_id = excluded.audio_stream_id,
                subtitle_stream_id = excluded.subtitle_stream_id,
                audio_delay_ms = excluded.audio_delay_ms,
                subtitle_delay_ms = excluded.subtitle_delay_ms",
            params![
                profile_id,
                pref.item_key,
                pref.audio_stream_id,
                pref.subtitle_stream_id,
                pref.audio_delay_ms,
                pref.subtitle_delay_ms
            ],
        )?;
        Ok(())
    }

    pub fn get_scoped_track_pref(
        &self,
        profile_id: &str,
        item_key: &str,
    ) -> Result<Option<ScopedTrackPref>> {
        let conn = self.conn.lock().unwrap();
        let row = conn
            .query_row(
                "SELECT item_key, audio_stream_id, subtitle_stream_id, audio_delay_ms, subtitle_delay_ms
                 FROM scoped_track_prefs WHERE profile_id = ?1 AND item_key = ?2",
                params![profile_id, item_key],
                |r| {
                    Ok(ScopedTrackPref {
                        item_key: r.get(0)?,
                        audio_stream_id: r.get(1)?,
                        subtitle_stream_id: r.get(2)?,
                        audio_delay_ms: r.get(3)?,
                        subtitle_delay_ms: r.get(4)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    // ---- Recent Watch Together Rooms ----

    pub fn upsert_recent_watch_room(
        &self,
        profile_id: &str,
        code: &str,
        last_title: Option<&str>,
        relay_url: &str,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let now = crate::services::library_cache::now_seconds();
        conn.execute(
            "INSERT INTO recent_watch_rooms (profile_id, code, last_title, last_joined_epoch,relay_url)
             SELECT ?1, ?2, ?3, ?4, ?5 WHERE EXISTS(SELECT 1 FROM profiles WHERE id=?1)
             ON CONFLICT(profile_id, code, relay_url) DO UPDATE SET
                last_title = COALESCE(excluded.last_title, recent_watch_rooms.last_title),
                last_joined_epoch = excluded.last_joined_epoch",
            params![profile_id, code, last_title, now,relay_url],
        )?;
        Ok(())
    }

    pub fn list_recent_watch_rooms(&self, profile_id: &str) -> Result<Vec<RecentWatchRoom>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT code, last_title, last_joined_epoch, NULLIF(relay_url, '')
             FROM recent_watch_rooms WHERE profile_id = ?1
             ORDER BY last_joined_epoch DESC LIMIT 12",
        )?;
        let rows = stmt
            .query_map(params![profile_id], |r| {
                let code: String = r.get(0)?;
                Ok(RecentWatchRoom {
                    formatted_code: crate::services::watch_together::format_owp_code(&code),
                    code,
                    last_title: r.get(1)?,
                    last_joined_epoch: r.get(2)?,
                    relay_url: r.get(3)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn remove_recent_watch_room(
        &self,
        profile_id: &str,
        code: &str,
        relay_url: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM recent_watch_rooms WHERE profile_id = ?1 AND code = ?2 AND relay_url = ?3",
            params![profile_id, code, relay_url.unwrap_or_default()],
        )?;
        Ok(())
    }
}

fn hash_pin(pin: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(b"cinlum-pin-v1:");
    hasher.update(pin.as_bytes());
    format!(
        "cinlum-v1:{}",
        crate::encoding::hex_lower(&hasher.finalize())
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LibraryPage, services::library_cache::LibraryCacheScope};

    #[test]
    fn failed_library_expiry_rolls_back_the_match_guard() {
        let storage = Storage::open(":memory:").unwrap();
        let scope = MetadataScope::Connection(ProgressOwner {
            profile_id: "default".into(),
            server_id: "local".into(),
            account: "member".into(),
        });
        storage
            .conn
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER reject_expiry BEFORE INSERT ON library_revisions
             BEGIN SELECT RAISE(ABORT, 'fixture cache failure'); END;",
            )
            .unwrap();
        assert!(storage.begin_plex_match(&scope, "42", None).is_err());
        assert_eq!(
            storage.plex_match_check(&scope.item_key("42")).unwrap(),
            None
        );
    }

    #[test]
    fn rejected_match_cleanup_retries_without_hiding_the_prior_check() {
        let storage = Storage::open(":memory:").unwrap();
        let scope = MetadataScope::Machine("shared".into());
        let key = scope.item_key("film");
        let prior = storage
            .begin_plex_match(&scope, "film", Some("old"))
            .unwrap();
        let rejected = storage.begin_plex_match(&scope, "film", None).unwrap();
        storage.conn.lock().unwrap().execute_batch("CREATE TRIGGER blocked BEFORE DELETE ON plex_match_checks BEGIN SELECT RAISE(ABORT,'busy'); END;").unwrap();
        storage.reject_plex_match(rejected).unwrap();
        assert_eq!(storage.plex_match_revision(&key).unwrap().unwrap().0, prior);
        storage
            .conn
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER blocked")
            .unwrap();
        assert_eq!(storage.plex_match_revision(&key).unwrap().unwrap().0, prior);
        assert_eq!(
            storage
                .conn
                .lock()
                .unwrap()
                .query_row("SELECT COUNT(*) FROM plex_match_checks", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }

    #[test]
    fn uncertain_plex_match_retires_only_older_attempts_for_the_same_item() {
        use crate::clients::plex::item_actions::CatalogCheck;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("matches.db");
        let first = Storage::open(&path).unwrap();
        let second = Storage::open(&path).unwrap();
        let scope = MetadataScope::Machine("fixture".into());
        let key = scope.item_key("item");
        first.begin_plex_match(&scope, "other", None).unwrap();
        let old = first.begin_plex_match(&scope, "item", None).unwrap();
        let current = second
            .begin_plex_match(&scope, "item", Some("selected"))
            .unwrap();
        let newest = first.begin_plex_match(&scope, "item", None).unwrap();
        second.finish_plex_match(current, false).unwrap();
        first.finish_plex_match(old, true).unwrap();
        assert!(matches!(
            first.plex_match_check(&key).unwrap(),
            Some(CatalogCheck::AwaitingUnmatch)
        ));
        first.reject_plex_match(newest).unwrap();
        assert!(
            matches!(second.plex_match_check(&key).unwrap(), Some(CatalogCheck::AwaitingMatch(hash)) if hash == "selected")
        );
        assert!(
            first
                .plex_match_check(&scope.item_key("other"))
                .unwrap()
                .is_some()
        );
        let remaining: i64 = first
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM plex_match_checks", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(remaining, 2);
    }

    #[test]
    fn pre_migration_manual_changes_are_never_treated_as_unsent() {
        let dir = tempfile::tempdir().unwrap();
        let db = database_path(dir.path());
        let owner = ProgressOwner {
            profile_id: "default".into(),
            server_id: "s".into(),
            account: "a".into(),
        };
        {
            let storage = Storage::open(&db).unwrap();
            storage.conn.lock().unwrap().execute_batch(
                "ALTER TABLE manual_watch_changes DROP COLUMN attempted;
                 INSERT INTO manual_watch_changes(profile_id, server_id, account, item_id, watched, checkpoint_id)
                 VALUES ('default', 's', 'a', '42', 1, 123);"
            ).unwrap();
        }
        let storage = Storage::open(&db).unwrap();
        assert!(
            !storage
                .journal_watched_change(&owner, "42", false, None)
                .unwrap()
        );
        assert_eq!(
            storage.manual_watch_change(&owner, "42").unwrap(),
            Some((true, Some(123), false))
        );
    }

    fn open_concurrently(path: &Path) {
        let ready = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    ready.wait();
                    let store = Storage::open(path).unwrap();
                    assert_eq!(store.active_profile().unwrap().id, "default");
                    assert_eq!(store.list_profiles().unwrap().len(), 1);
                    assert!(store.list_downloads("default").unwrap().is_empty());
                });
            }
        });
    }

    #[test]
    fn concurrent_profile_creation_rechecks_the_name_after_another_writer_commits() {
        use std::sync::{OnceLock, mpsc};
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let path = database_path(dir.path());
        let store = Storage::open(&path).unwrap();
        let mut writer = Connection::open(&path).unwrap();
        let tx = writer.transaction().unwrap();
        tx.execute("INSERT INTO profiles(id,name) VALUES ('first','Guest')", [])
            .unwrap();

        // SQLite's busy callback takes a function pointer. Hold the contender
        // at its first write until the other connection has committed.
        static BLOCKED: OnceLock<mpsc::Sender<mpsc::Sender<()>>> = OnceLock::new();
        let (signal, waiting) = mpsc::channel();
        BLOCKED.set(signal).unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .busy_handler(Some(|attempt| {
                if attempt != 0 {
                    return false;
                }
                let (resume, ready) = mpsc::channel();
                BLOCKED.get().unwrap().send(resume).is_ok()
                    && ready.recv_timeout(Duration::from_secs(5)).is_ok()
            }))
            .unwrap();
        std::thread::scope(|scope| {
            let contender =
                scope.spawn(|| store.create_profile(" guest ".into(), None, None, None));
            let resume = waiting.recv_timeout(Duration::from_secs(5)).unwrap();
            tx.commit().unwrap();
            resume.send(()).unwrap();
            assert!(matches!(
                contender.join().unwrap(),
                Err(CinlumError::InvalidInput { message }) if message.contains("already exists")
            ));
        });
        drop(store);
        let reopened = Storage::open(&path).unwrap();
        let profiles = reopened.list_profiles().unwrap();
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles[1].id, "first");
        assert_eq!(reopened.switch_profile("guest", None).unwrap().id, "first");
    }

    #[test]
    fn profile_selection_serializes_with_deletion_before_pin_validation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profiles.db");
        let store = Storage::open(&path).unwrap();
        let other = store
            .create_profile("Other".into(), None, None, Some("1234".into()))
            .unwrap();
        let mut writer = Connection::open(&path).unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .busy_timeout(std::time::Duration::ZERO)
            .unwrap();
        let remove = writer.transaction().unwrap();
        remove
            .execute("DELETE FROM profiles WHERE id=?1", [&other.id])
            .unwrap();
        // A deferred transaction would still see the old PIN here.
        assert!(matches!(
            store.switch_profile(&other.id, None),
            Err(CinlumError::Storage { .. })
        ));
        remove.commit().unwrap();
        assert!(matches!(
            store.switch_profile(&other.id, Some("1234")),
            Err(CinlumError::NotFound { .. })
        ));
        assert_eq!(store.active_profile().unwrap().id, "default");

        let next = store
            .create_profile("Other".into(), None, None, Some("1234".into()))
            .unwrap();
        assert!(matches!(
            store.switch_profile(&next.id, None),
            Err(CinlumError::Auth { .. })
        ));
        assert_eq!(store.active_profile().unwrap().id, "default");
        store.switch_profile(&next.id, Some("1234")).unwrap();
        assert_eq!(store.active_profile().unwrap().id, next.id);
        Storage::open(&path)
            .unwrap()
            .delete_profile(&next.id)
            .unwrap();
        assert_eq!(store.active_profile().unwrap().id, "default");
    }

    #[test]
    fn concurrent_first_launch_enables_wal_and_creates_one_profile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fresh.db");
        open_concurrently(&path);
        let db = Connection::open(&path).unwrap();
        let mode: String = db
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
    }

    #[test]
    fn concurrent_openers_migrate_legacy_rows_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE recent_watch_rooms (
                 profile_id TEXT NOT NULL, code TEXT NOT NULL, last_title TEXT,
                 last_joined_epoch INTEGER NOT NULL, PRIMARY KEY (profile_id, code));
             INSERT INTO recent_watch_rooms VALUES ('default','ABC','Film',1);",
        )
        .unwrap();
        open_concurrently(&path);
        let rooms: i64 = db
            .query_row(
                "SELECT count(*) FROM recent_watch_rooms WHERE code='ABC' AND relay_url=''",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rooms, 1);
    }

    #[test]
    fn concurrent_openers_preserve_scoped_home_rows_without_tickets() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("home.db");
        // Start after the older unscoped-server migration, which must
        // discard its unaffiliated Home data.
        drop(Storage::open(&path).unwrap());
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "ALTER TABLE home_cache DROP COLUMN ticket;
             INSERT INTO home_cache VALUES ('default','server','{}');",
        )
        .unwrap();
        open_concurrently(&path);
        let legacy: (String, i64) = db.query_row(
            "SELECT json,ticket FROM home_cache WHERE profile_id='default' AND server_id='server'",
            [], |row| Ok((row.get(0)?, row.get(1)?)),
        ).unwrap();
        assert_eq!(legacy, ("{}".into(), 0));
    }

    #[test]
    fn plex_timeline_trust_stays_on_the_receiving_device() {
        let storage = Storage::open(":memory:").unwrap();
        let profile = storage.active_profile().unwrap().id;
        let mut local = storage.get_settings(&profile).unwrap();
        assert!(local.disabled_plex_timeline_proxies.is_empty());
        local.disabled_plex_timeline_proxies.push("local".into());
        storage.save_settings(&profile, &local).unwrap();
        let exported = storage.export_settings_json(&profile).unwrap();
        assert!(!exported.contains("disabled_plex_timeline_proxies"));
        let mut foreign: serde_json::Value = serde_json::from_str(&exported).unwrap();
        foreign["disabled_plex_timeline_proxies"] = serde_json::json!(["foreign"]);
        let imported = storage
            .import_settings_json(&profile, &foreign.to_string())
            .unwrap();
        assert_eq!(imported.disabled_plex_timeline_proxies, ["local"]);
    }

    #[test]
    fn companion_remote_configuration_stays_on_the_receiving_device() {
        let storage = Storage::open(":memory:").unwrap();
        let profile = storage.active_profile().unwrap().id;
        for enabled in [false, true] {
            let mut local = storage.get_settings(&profile).unwrap();
            local.companion_remote_enabled = enabled;
            local.companion_remote_port = 47001;
            storage.save_settings(&profile, &local).unwrap();
            let exported = storage.export_settings_json(&profile).unwrap();
            let mut legacy: serde_json::Value = serde_json::from_str(&exported).unwrap();
            assert!(legacy.get("companion_remote_enabled").is_none());
            assert!(legacy.get("companion_remote_port").is_none());
            legacy["companion_remote_enabled"] = (!enabled).into();
            legacy["companion_remote_port"] = 47002.into();
            for json in [exported, legacy.to_string()] {
                let imported = storage.import_settings_json(&profile, &json).unwrap();
                for settings in [imported, storage.get_settings(&profile).unwrap()] {
                    assert_eq!(settings.companion_remote_enabled, enabled);
                    assert_eq!(settings.companion_remote_port, 47001);
                }
            }
        }
    }

    #[test]
    fn download_directory_stays_on_the_receiving_device() {
        let storage = Storage::open(":memory:").unwrap();
        let profile = storage.active_profile().unwrap().id;
        let mut settings = storage.get_settings(&profile).unwrap();
        settings.download_directory = "/local/media".into();
        storage.save_settings(&profile, &settings).unwrap();
        let exported = storage.export_settings_json(&profile).unwrap();
        let mut value: serde_json::Value = serde_json::from_str(&exported).unwrap();
        assert!(value.get("download_directory").is_none());
        assert_eq!(
            storage
                .import_settings_json(&profile, &exported)
                .unwrap()
                .download_directory,
            "/local/media"
        );
        value["download_directory"] = "/foreign".into();
        value["force_tv_mode"] = true.into();
        let imported = storage
            .import_settings_json(&profile, &value.to_string())
            .unwrap();
        assert_eq!(imported.download_directory, "/local/media");
        assert!(imported.force_tv_mode);
    }

    #[test]
    fn same_second_library_refreshes_are_fenced_per_key_before_serialization() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("cache.db");
        let a = Storage::open(&db).unwrap();
        let b = Storage::open(&db).unwrap();
        let scope = LibraryCacheScope {
            profile_id: a.active_profile().unwrap().id,
            server_id: "server".into(),
            key: "movies".into(),
        };
        let other = LibraryCacheScope {
            key: "shows".into(),
            ..scope.clone()
        };
        let page = LibraryPage {
            items: vec![],
            total_count: Some(0),
        };
        let reserve =
            |s: &Storage, k: &LibraryCacheScope| s.reserve_library_refresh(k, 0).unwrap().unwrap();
        let save = |s: &Storage, k: &LibraryCacheScope, ticket, limit| {
            s.save_library_with_limit(k, &page, 100, 0, ticket, limit)
                .unwrap()
        };
        let separate = reserve(&a, &other);
        for (old_limit, new_limit) in [(1000, 1000), (0, 1000), (1000, 0)] {
            let old = reserve(&a, &scope);
            let fresh = reserve(&b, &scope);
            assert!(save(&b, &scope, fresh, new_limit).is_some());
            assert!(save(&a, &scope, old, old_limit).is_none());
            assert_eq!(
                a.cached_library(&scope).unwrap().unwrap().saved_at,
                if new_limit == 0 { 0 } else { 100 }
            );
        }
        assert!(save(&a, &other, separate, 1000).is_some());
        // A clock correction must not make all subsequent saves look stale
        // and cause the desktop to retry indefinitely. Tickets establish order.
        a.save_library(&other, &page, 99).unwrap();
        assert_eq!(b.cached_library(&other).unwrap().unwrap().saved_at, 99);
        let before_fetch = a.library_cache_revision(&other);
        let before_expiry = reserve(&a, &other);
        b.expire_library_cache(&other.server_id, &other.profile_id)
            .unwrap();
        assert!(save(&a, &other, before_expiry, 1000).is_none());
        assert_eq!(
            a.reserve_library_refresh(&other, before_fetch).unwrap(),
            None
        );
        let fresh = a.library_cache_revision(&other);
        assert_ne!(before_fetch, fresh);
        assert_eq!(fresh, b.library_cache_revision(&other));
        assert!(a.reserve_library_refresh(&other, fresh).unwrap().is_some());
        assert_eq!(a.cached_library(&other).unwrap().unwrap().saved_at, 0);
    }

    #[test]
    fn library_cache_survives_read_only_access_and_expires_only_current_oversized_refreshes() {
        let storage = Storage::open(":memory:").unwrap();
        let scope = LibraryCacheScope {
            profile_id: storage.active_profile().unwrap().id,
            server_id: "server".into(),
            key: "key".into(),
        };
        let page = LibraryPage {
            items: vec![],
            total_count: Some(0),
        };
        let old = storage.library_cache_revision(&scope);
        storage
            .expire_library_cache(&scope.server_id, &scope.profile_id)
            .unwrap();
        let current = storage.library_cache_revision(&scope);
        let bytes = storage.save_library(&scope, &page, 100).unwrap();
        let read = || storage.cached_library(&scope).unwrap().unwrap().saved_at;
        let oversized = |revision, time| {
            let ticket = storage.reserve_library_refresh(&scope, revision).unwrap()?;
            storage
                .save_library_with_limit(&scope, &page, time, revision, ticket, bytes - 1)
                .unwrap()
        };
        assert_eq!(oversized(old, 101), None);
        assert_eq!(read(), 100);
        // The ticket establishes refresh order even after a clock correction.
        assert_eq!(oversized(current, 99), Some(bytes));
        assert_eq!(read(), 0);
        storage.save_library(&scope, &page, 100).unwrap();
        assert_eq!(oversized(current, 101), Some(bytes));
        assert_eq!(read(), 0);

        storage.save_library(&scope, &page, 102).unwrap();
        storage
            .conn
            .lock()
            .unwrap()
            .execute_batch("PRAGMA query_only=ON")
            .unwrap();
        assert_eq!(read(), 102);
        storage
            .conn
            .lock()
            .unwrap()
            .execute_batch(
                "PRAGMA query_only=OFF; UPDATE library_cache SET json='{}'; PRAGMA query_only=ON;",
            )
            .unwrap();
        assert!(storage.cached_library(&scope).unwrap().is_none());
    }
}
