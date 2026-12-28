//! SQLite databases encrypted with SQLCipher (AES-256, a MAC on every page, the write-ahead log
//! included), and moving a database between plain and encrypted.

use crate::keyfile::DbKey;
use anyhow::{bail, Context, Result};
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{ConnectOptions, Connection, SqliteConnection, SqlitePool};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

/// What a plain SQLite file starts with. An encrypted one starts with its random salt.
const PLAIN_HEADER: &[u8; 16] = b"SQLite format 3\0";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbState {
    /// No file yet (or an empty one): whoever opens it first decides.
    Missing,
    Plain,
    Encrypted,
}

/// The file behind a `sqlite://` URL, or `None` for an in-memory database.
pub fn db_path(url: &str) -> Result<Option<PathBuf>> {
    let opts = SqliteConnectOptions::from_str(url).with_context(|| format!("invalid database URL {url:?}"))?;
    let path = opts.get_filename().to_path_buf();
    let name = path.to_string_lossy();
    if name.is_empty() || name.contains(":memory:") || name.contains("mode=memory") || url.contains(":memory:") {
        return Ok(None);
    }
    Ok(Some(path))
}

/// Where the key file of the database at `url` is kept: beside it, as `<database>.keys`.
pub fn keys_path(url: &str) -> Result<Option<PathBuf>> {
    Ok(db_path(url)?.map(|p| {
        let mut name = p.file_name().unwrap_or_default().to_os_string();
        name.push(".keys");
        p.with_file_name(name)
    }))
}

pub fn db_state(path: &Path) -> Result<DbState> {
    use std::io::Read;
    let mut file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(DbState::Missing),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let mut header = [0u8; 16];
    let mut read = 0;
    while read < header.len() {
        match file.read(&mut header[read..]).with_context(|| format!("reading {}", path.display()))? {
            0 => break,
            n => read += n,
        }
    }
    Ok(match read {
        0 => DbState::Missing,
        16 if &header == PLAIN_HEADER => DbState::Plain,
        _ => DbState::Encrypted,
    })
}

/// `opts` for a database encrypted under `key`. The key is given raw, so SQLCipher runs no
/// password stretching of its own on every connection (the key file already did, once).
///
/// Statements on such a connection are never logged. sqlx logs whole statements, at `debug` and,
/// when one takes over a second, at `warn`; the one that opens the database holds the key. There
/// is no turning the log back on for the statements after it.
pub fn keyed(opts: SqliteConnectOptions, key: &DbKey) -> SqliteConnectOptions {
    // sqlx sends `PRAGMA key` before every other pragma, as SQLCipher needs.
    opts.disable_statement_logging().pragma("key", format!("\"x'{}'\"", key.to_hex().as_str()))
}

/// Encrypt the plain database at `path` under `key`, in place. Nothing else may have it open.
///
/// The encrypted copy is written beside it, checked, and renamed over it, so a crash leaves one
/// whole database or the other. The old file's blocks are not scrubbed (a file system or an SSD
/// may keep them a while): full-disk encryption is what covers those.
pub async fn encrypt_file(path: &Path, key: &DbKey) -> Result<()> {
    if db_state(path)? != DbState::Plain {
        bail!("{} is not a plain SQLite database", path.display());
    }
    export(path, None, Some(key)).await.with_context(|| format!("encrypting {}", path.display()))
}

/// The reverse of [`encrypt_file`].
pub async fn decrypt_file(path: &Path, key: &DbKey) -> Result<()> {
    if db_state(path)? != DbState::Encrypted {
        bail!("{} is not an encrypted database", path.display());
    }
    export(path, Some(key), None).await.with_context(|| format!("decrypting {}", path.display()))
}

/// Move the encrypted database at `path` to the key `to`, from whichever of the earlier keys `from`
/// it is under; the way [`encrypt_file`] does it. Whether that was needed: not for one that is
/// under `to` already (a rotation that was interrupted), or that is plain or missing.
pub async fn change_key(path: &Path, from: &[DbKey], to: &DbKey) -> Result<bool> {
    if from.is_empty() || db_state(path)? != DbState::Encrypted || opens_with(path, to).await? {
        return Ok(false);
    }
    for key in from.iter().rev() {
        if opens_with(path, key).await? {
            export(path, Some(key), Some(to)).await.with_context(|| format!("moving {} to the new key", path.display()))?;
            return Ok(true);
        }
    }
    bail!("{} opens with neither the current key nor an earlier one", path.display())
}

/// Close every connection of `pool`, for a server whose database is about to be replaced or opened
/// by its next run. Waits at most `within` for those in use; how many are still open after that.
///
/// `Pool::close` alone may return before: for each idle connection it closes, sqlx counts one more
/// free place than there is, so it can miss one that is in use. What that one still writes would be
/// lost, and Windows replaces no file that is open, in the old process, which stays (see
/// [`crate::restart`]).
pub async fn close(pool: &SqlitePool, within: Duration) -> u32 {
    let closed = async {
        loop {
            pool.close().await;
            if pool.size() == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let _ = tokio::time::timeout(within, closed).await;
    pool.size()
}

/// Whether the encrypted database at `path` is under `key`.
async fn opens_with(path: &Path, key: &DbKey) -> Result<bool> {
    let read = async {
        let mut conn = SqliteConnection::connect_with(&open_options(path, Some(key))).await?;
        let read = sqlx::query("SELECT count(*) FROM sqlite_master").execute(&mut conn).await;
        conn.close().await?;
        read
    };
    match read.await {
        Ok(_) => Ok(true),
        // SQLITE_NOTADB: what a wrong key makes of it.
        Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("26") => Ok(false),
        Err(e) => Err(e).with_context(|| format!("opening {}", path.display())),
    }
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

fn open_options(path: &Path, key: Option<&DbKey>) -> SqliteConnectOptions {
    let opts = SqliteConnectOptions::new().filename(path).create_if_missing(false).disable_statement_logging();
    match key {
        Some(key) => keyed(opts, key),
        None => opts,
    }
}

/// Where [`export`] writes the new database until it is whole.
fn copy_path(path: &Path) -> PathBuf {
    sibling(path, ".rekey")
}

/// Remove the unfinished copy that encrypting or decrypting the database at `path` leaves when the
/// process dies on the way: when decrypting, that copy is plain text. Called at every start, before
/// anything is unlocked. Whether there was one. The original is whole whenever a copy is there.
pub fn remove_unfinished_copy(path: &Path) -> Result<bool> {
    let tmp = copy_path(path);
    let mut found = false;
    for file in [sibling(&tmp, "-journal"), sibling(&tmp, "-wal"), sibling(&tmp, "-shm"), tmp] {
        match std::fs::remove_file(&file) {
            Ok(()) => found = true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("removing {}, an unfinished and maybe readable copy of the database", file.display())),
        }
    }
    Ok(found)
}

async fn export(path: &Path, from: Option<&DbKey>, to: Option<&DbKey>) -> Result<()> {
    remove_unfinished_copy(path)?;
    let done = replace(path, from, to).await;
    if let Err(e) = done {
        // The copy may be plain while the database stays encrypted, so it must not stay behind.
        return Err(match remove_unfinished_copy(path) {
            Ok(_) => e,
            Err(left) => e.context(format!("{left:#}")),
        });
    }
    Ok(())
}

async fn replace(path: &Path, from: Option<&DbKey>, to: Option<&DbKey>) -> Result<()> {
    let tmp = copy_path(path);
    // An empty file is a new database to SQLite (and ATTACH creates nothing on a connection opened
    // read-write). Only its owner may read it until it takes the original's place.
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(&tmp).context("creating the new database")?;

    let mut conn = SqliteConnection::connect_with(&open_options(path, from)).await.context("opening the database")?;
    let copied = copy(&mut conn, &tmp, to).await;
    // Closed whether or not that worked, so that nothing holds the copy when it is removed.
    let closed = conn.close().await;
    let before = copied?;
    closed?;

    // Read the copy back with the key it should have before the original goes.
    let mut check = SqliteConnection::connect_with(&open_options(&tmp, to)).await.context("checking the new database")?;
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_master").fetch_one(&mut check).await.context("checking the new database")?;
    check.close().await?;
    if after != before {
        bail!("the copy has {after} tables and indexes, the original {before}");
    }
    // Opened for writing: Windows refuses to flush a handle that was opened read-only.
    std::fs::OpenOptions::new().write(true).open(&tmp).and_then(|f| f.sync_all()).context("writing the new database")?;

    if let Ok(meta) = std::fs::metadata(path) {
        let _ = std::fs::set_permissions(&tmp, meta.permissions());
    }

    // A log left from the old database must not be read as the new one's.
    for suffix in ["-wal", "-shm"] {
        match std::fs::remove_file(sibling(path, suffix)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).context("removing the old write-ahead log"),
        }
    }
    std::fs::rename(&tmp, path).context("putting the new database in place")?;
    for suffix in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(sibling(&tmp, suffix));
    }
    Ok(())
}

/// Write everything in the database open as `conn` to a new one at `tmp`, encrypted under `to` (or
/// plain). How many tables and indexes there are to find in it.
async fn copy(conn: &mut SqliteConnection, tmp: &Path, to: Option<&DbKey>) -> Result<i64> {
    let tmp = tmp.to_str().context("the database path is not UTF-8")?;
    // Fold the write-ahead log in, so the file left behind afterwards is one file.
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)").execute(&mut *conn).await.context("reading the database")?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_master").fetch_one(&mut *conn).await.context("reading the database")?;
    let user_version: i64 = sqlx::query_scalar("PRAGMA user_version").fetch_one(&mut *conn).await?;
    // The key is a literal by SQLCipher's grammar (hex digits only, so nothing to escape); an
    // empty key means a plain database.
    let key_sql = match to {
        Some(key) => format!("\"x'{}'\"", key.to_hex().as_str()),
        None => "''".to_string(),
    };
    sqlx::query(&format!("ATTACH DATABASE ? AS rekeyed KEY {key_sql}")).bind(tmp).execute(&mut *conn).await.context("creating the new database")?;
    sqlx::query("SELECT sqlcipher_export('rekeyed')").execute(&mut *conn).await.context("copying the database")?;
    sqlx::query(&format!("PRAGMA rekeyed.user_version = {user_version}")).execute(&mut *conn).await?;
    sqlx::query("DETACH DATABASE rekeyed").execute(&mut *conn).await?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyfile::{KdfParams, Vault};
    use sqlx::pool::PoolConnection;
    use sqlx::sqlite::{Sqlite, SqliteJournalMode, SqlitePoolOptions};

    async fn open(path: &Path, key: Option<&DbKey>) -> sqlx::Result<SqliteConnection> {
        let opts = SqliteConnectOptions::new().filename(path).create_if_missing(true).journal_mode(SqliteJournalMode::Wal);
        let opts = match key {
            Some(k) => keyed(opts, k),
            None => opts,
        };
        SqliteConnection::connect_with(&opts).await
    }

    fn key(dir: &Path, name: &str) -> DbKey {
        Vault::create(&dir.join(name), "a password", None, KdfParams::for_tests()).unwrap().1.db_key("db:test")
    }

    #[test]
    fn paths() {
        assert_eq!(db_path("sqlite://cedar.db").unwrap(), Some(PathBuf::from("cedar.db")));
        assert_eq!(db_path("sqlite:///var/lib/cedar/cedar.db").unwrap(), Some(PathBuf::from("/var/lib/cedar/cedar.db")));
        assert_eq!(db_path("sqlite::memory:").unwrap(), None);
        assert_eq!(keys_path("sqlite:///var/lib/cedar/cedar.db").unwrap(), Some(PathBuf::from("/var/lib/cedar/cedar.db.keys")));
        assert_eq!(keys_path("sqlite::memory:").unwrap(), None);
    }

    /// A pool on the database at `path`, with one connection in use and one idle.
    async fn pool_in_use(path: &Path) -> (SqlitePool, PoolConnection<Sqlite>) {
        let opts = SqliteConnectOptions::new().filename(path).create_if_missing(true).journal_mode(SqliteJournalMode::Wal);
        let pool = SqlitePoolOptions::new().max_connections(8).connect_with(opts).await.unwrap();
        let (mut busy, idle) = (pool.acquire().await.unwrap(), pool.acquire().await.unwrap());
        sqlx::query("CREATE TABLE notes (body TEXT)").execute(&mut *busy).await.unwrap();
        drop(idle);
        while pool.num_idle() == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        (pool, busy)
    }

    #[tokio::test]
    async fn closing_a_pool_waits_for_the_connections_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.db");
        let (pool, busy) = pool_in_use(&path).await;
        let closing = tokio::spawn({
            let pool = pool.clone();
            async move { close(&pool, Duration::from_secs(60)).await }
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!closing.is_finished(), "closed, with a connection still open");
        drop(busy);
        assert_eq!(closing.await.unwrap(), 0);
        // SQLite removes the log with the last connection.
        assert!(!sibling(&path, "-wal").exists());
    }

    /// Locking must not hang on it.
    #[tokio::test]
    async fn closing_a_pool_gives_up_on_a_connection_that_stays_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let (pool, _busy) = pool_in_use(&dir.path().join("a.db")).await;
        let closed = tokio::time::timeout(Duration::from_secs(20), close(&pool, Duration::from_millis(100))).await;
        assert_eq!(closed.expect("it still waits"), 1);
    }

    #[tokio::test]
    async fn a_database_is_encrypted_in_place_and_decrypted_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.db");
        assert_eq!(db_state(&path).unwrap(), DbState::Missing);
        let mut conn = open(&path, None).await.unwrap();
        sqlx::query("CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL)").execute(&mut conn).await.unwrap();
        sqlx::query("CREATE INDEX notes_body ON notes (body)").execute(&mut conn).await.unwrap();
        sqlx::query("INSERT INTO notes (body) VALUES ('the secret plan')").execute(&mut conn).await.unwrap();
        sqlx::query("PRAGMA user_version = 7").execute(&mut conn).await.unwrap();
        conn.close().await.unwrap();
        assert_eq!(db_state(&path).unwrap(), DbState::Plain);

        let key = key(dir.path(), "k1");
        encrypt_file(&path, &key).await.unwrap();
        assert_eq!(db_state(&path).unwrap(), DbState::Encrypted);
        let raw = std::fs::read(&path).unwrap();
        assert!(!raw.windows(15).any(|w| w == b"the secret plan"), "the text is still readable in the file");
        assert!(!raw.windows(5).any(|w| w == b"notes"));
        assert!(encrypt_file(&path, &key).await.is_err(), "it is encrypted already");

        // The right key reads it, and what is written goes to an encrypted log.
        let mut conn = open(&path, Some(&key)).await.unwrap();
        let body: String = sqlx::query_scalar("SELECT body FROM notes").fetch_one(&mut conn).await.unwrap();
        assert_eq!(body, "the secret plan");
        let version: i64 = sqlx::query_scalar("PRAGMA user_version").fetch_one(&mut conn).await.unwrap();
        assert_eq!(version, 7);
        sqlx::query("INSERT INTO notes (body) VALUES ('another secret line')").execute(&mut conn).await.unwrap();
        let wal = std::fs::read(sibling(&path, "-wal")).unwrap_or_default();
        assert!(!wal.is_empty(), "nothing was written to the log");
        assert!(!wal.windows(19).any(|w| w == b"another secret line"), "the log is readable");
        conn.close().await.unwrap();

        // No key, or another one, reads nothing.
        let wrong = self::key(dir.path(), "k2");
        for k in [None, Some(&wrong)] {
            let read = match open(&path, k).await {
                Ok(mut conn) => sqlx::query_scalar::<_, String>("SELECT body FROM notes").fetch_one(&mut conn).await.map(|_| ()),
                Err(e) => Err(e),
            };
            assert!(read.is_err());
        }

        decrypt_file(&path, &key).await.unwrap();
        assert_eq!(db_state(&path).unwrap(), DbState::Plain);
        let mut conn = open(&path, None).await.unwrap();
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notes").fetch_one(&mut conn).await.unwrap();
        assert_eq!(count, 2);
    }

    #[tokio::test]
    async fn a_failed_decryption_leaves_no_readable_copy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.db");
        let key = key(dir.path(), "k");
        let mut conn = open(&path, Some(&key)).await.unwrap();
        // More than SQLite's cache holds, so the copy has some of it on disk when it fails.
        sqlx::query("CREATE TABLE notes (body TEXT)").execute(&mut conn).await.unwrap();
        for _ in 0..80 {
            sqlx::query("INSERT INTO notes VALUES (?)").bind("the secret plan ".repeat(4096)).execute(&mut conn).await.unwrap();
        }
        conn.close().await.unwrap();
        // A damaged page three quarters in: its MAC is wrong, so reading it fails.
        let mut raw = std::fs::read(&path).unwrap();
        let at = raw.len() / 4 * 3;
        raw[at..at + 64].fill(0);
        std::fs::write(&path, &raw).unwrap();

        let e = decrypt_file(&path, &key).await.unwrap_err();
        assert!(format!("{e:#}").contains("copying the database"), "{e:#}");
        assert_eq!(db_state(&path).unwrap(), DbState::Encrypted);
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|f| f.unwrap().file_name()).filter(|f| f.to_string_lossy().contains(".rekey")).collect();
        assert!(left.is_empty(), "{left:?}");
        assert!(std::fs::read(&path).unwrap() == raw, "the database was changed");
    }

    #[tokio::test]
    async fn a_database_moves_to_a_new_key() {
        let dir = tempfile::tempdir().unwrap();
        let live = dir.path().join("live.db");
        let path = dir.path().join("a.db");
        let (k1, k2, k3) = (key(dir.path(), "k1"), key(dir.path(), "k2"), key(dir.path(), "k3"));
        let mut conn = open(&live, Some(&k1)).await.unwrap();
        sqlx::query("CREATE TABLE notes (body TEXT)").execute(&mut conn).await.unwrap();
        sqlx::query("INSERT INTO notes VALUES ('written last')").execute(&mut conn).await.unwrap();
        // As a crash leaves it, with the row in the log only: trying keys must not lose that.
        std::fs::copy(&live, &path).unwrap();
        std::fs::copy(sibling(&live, "-wal"), sibling(&path, "-wal")).unwrap();
        conn.close().await.unwrap();

        assert!(change_key(&path, std::slice::from_ref(&k2), &k3).await.is_err(), "k1 is in neither place");
        assert!(change_key(&path, &[k1.clone(), k2.clone()], &k3).await.unwrap());
        assert!(!change_key(&path, &[k1.clone(), k2], &k3).await.unwrap(), "it has moved already");
        assert!(!opens_with(&path, &k1).await.unwrap());
        let mut conn = open(&path, Some(&k3)).await.unwrap();
        let body: String = sqlx::query_scalar("SELECT body FROM notes").fetch_one(&mut conn).await.unwrap();
        assert_eq!(body, "written last");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_new_database_keeps_the_permissions_of_the_old() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.db");
        let mut conn = open(&path, None).await.unwrap();
        sqlx::query("CREATE TABLE notes (body TEXT)").execute(&mut conn).await.unwrap();
        conn.close().await.unwrap();
        let key = key(dir.path(), "k");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        encrypt_file(&path, &key).await.unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o640);
    }

    #[tokio::test]
    async fn what_was_only_in_the_log_is_encrypted_too() {
        let dir = tempfile::tempdir().unwrap();
        let live = dir.path().join("live.db");
        let mut conn = open(&live, None).await.unwrap();
        sqlx::query("CREATE TABLE notes (body TEXT)").execute(&mut conn).await.unwrap();
        sqlx::query("INSERT INTO notes VALUES ('written last')").execute(&mut conn).await.unwrap();
        // The files as a crash leaves them: the row is in the log only, and no process holds
        // them open (Windows would not let a log still open be removed).
        let path = dir.path().join("a.db");
        std::fs::copy(&live, &path).unwrap();
        std::fs::copy(sibling(&live, "-wal"), sibling(&path, "-wal")).unwrap();
        assert!(std::fs::metadata(sibling(&path, "-wal")).unwrap().len() > 0);
        conn.close().await.unwrap();
        let key = key(dir.path(), "k");
        encrypt_file(&path, &key).await.unwrap();
        assert!(!sibling(&path, "-wal").exists() || std::fs::metadata(sibling(&path, "-wal")).unwrap().len() == 0);
        let mut conn = open(&path, Some(&key)).await.unwrap();
        let body: String = sqlx::query_scalar("SELECT body FROM notes").fetch_one(&mut conn).await.unwrap();
        assert_eq!(body, "written last");
    }
}
