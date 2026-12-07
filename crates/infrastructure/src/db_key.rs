//! Where the database key is kept, outside the database.
//!
//! On Android the app provides its own store, backed by the Android Keystore
//! (see `crates/app/src/android.rs`). Elsewhere the key goes in the operating
//! system's keychain, or in a key file when there is none.

use std::path::{Path, PathBuf};

use larder_application::error::{AppError, AppResult};

use crate::sqlite::DatabaseKey;

pub trait DatabaseKeyStore: Send + Sync {
    /// The key, created and stored on first use.
    fn load_or_create(&self) -> AppResult<DatabaseKey>;
}

fn storage(e: impl std::fmt::Display) -> AppError {
    AppError::Storage(format!("database key: {e}"))
}

/// A file holding the key in hex, readable by its owner only.
pub struct KeyFile(pub PathBuf);

impl KeyFile {
    pub fn exists(&self) -> bool {
        self.0.exists()
    }
}

impl DatabaseKeyStore for KeyFile {
    fn load_or_create(&self) -> AppResult<DatabaseKey> {
        match std::fs::read_to_string(&self.0) {
            Ok(hex) => return DatabaseKey::from_hex(&hex),
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(storage(e)),
            Err(_) => {}
        }
        let key = DatabaseKey::generate()?;
        // Written beside, then renamed: a crash midway leaves no empty key
        // file, which would refuse every later start.
        let mut partial = self.0.clone().into_os_string();
        partial.push(".partial");
        let partial = PathBuf::from(partial);
        match std::fs::remove_file(&partial) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(storage(e)),
            _ => {}
        }
        write_private(&partial, key.to_hex().as_bytes())?;
        std::fs::rename(&partial, &self.0).map_err(storage)?;
        Ok(key)
    }
}

/// Creates the file with owner-only permissions from the start, so the key
/// is never readable by others even for a moment.
fn write_private(path: &Path, content: &[u8]) -> AppResult<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(storage)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(storage)?;
    file.write_all(content).map_err(storage)?;
    file.sync_all().map_err(storage)
}

/// The operating system's keychain: Secret Service (GNOME Keyring, KWallet)
/// on Linux, Keychain on macOS and iOS, Credential Manager on Windows.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios", windows))]
pub struct OsKeychain;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios", windows))]
impl DatabaseKeyStore for OsKeychain {
    fn load_or_create(&self) -> AppResult<DatabaseKey> {
        let entry = keyring::Entry::new("larder", "database-key").map_err(storage)?;
        match entry.get_password() {
            Ok(hex) => DatabaseKey::from_hex(&hex),
            Err(keyring::Error::NoEntry) => {
                let key = DatabaseKey::generate()?;
                entry.set_password(&key.to_hex()).map_err(storage)?;
                Ok(key)
            }
            Err(e) => Err(storage(e)),
        }
    }
}

/// The keychain if there is one, otherwise a key file.
///
/// Once a key file exists it is always used, even if a keychain appears
/// later: the file holds the key the database was encrypted with.
///
/// The key file is only started for a new database. When a database exists
/// and has no key file, its key is in the keychain: a keychain that fails
/// (locked, session without one) is then an error, not a reason to make
/// another key the database could not be read with.
pub struct KeychainOrFile {
    pub keychain: Box<dyn DatabaseKeyStore>,
    pub file: KeyFile,
    /// The database file the key is for.
    pub database: PathBuf,
}

impl DatabaseKeyStore for KeychainOrFile {
    fn load_or_create(&self) -> AppResult<DatabaseKey> {
        if self.file.exists() {
            return self.file.load_or_create();
        }
        match self.keychain.load_or_create() {
            Ok(key) => Ok(key),
            Err(e) if self.database.exists() => Err(AppError::Storage(format!(
                "the keychain holding the database key cannot be reached ({e}). \
                 Nothing was changed: unlock the keychain and start Larder again"
            ))),
            Err(e) => {
                eprintln!(
                    "larder: no usable keychain ({e}); keeping the database key in {}",
                    self.file.0.display()
                );
                self.file.load_or_create()
            }
        }
    }
}

/// The store used outside Android, for the database file at `database`.
/// `LARDER_KEY_FILE` forces a key file at that path (for tests and machines
/// without a keychain).
#[cfg(not(target_os = "android"))]
pub fn default_key_store(database: &Path) -> Box<dyn DatabaseKeyStore> {
    if let Ok(path) = std::env::var("LARDER_KEY_FILE") {
        return Box::new(KeyFile(PathBuf::from(path)));
    }
    let config = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|_| std::env::var("HOME").map(|h| PathBuf::from(h).join(".config")))
        .or_else(|_| std::env::var("APPDATA").map(PathBuf::from))
        .unwrap_or_else(|_| PathBuf::from("."));
    let file = KeyFile(config.join("larder").join("db.key"));
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios", windows))]
    {
        Box::new(KeychainOrFile {
            keychain: Box::new(OsKeychain),
            file,
            database: database.to_path_buf(),
        })
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "ios", windows)))]
    {
        let _ = database;
        Box::new(file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("larder-key-{}", larder_domain::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn key_file_is_created_once_and_private() {
        let dir = temp_dir();
        let file = KeyFile(dir.join("sub").join("db.key"));
        let key = file.load_or_create().unwrap();
        assert_eq!(file.load_or_create().unwrap(), key);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file.0).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_corrupt_key_file_is_an_error_not_a_new_key() {
        let dir = temp_dir();
        let path = dir.join("db.key");
        std::fs::write(&path, "not hex").unwrap();
        assert!(KeyFile(path).load_or_create().is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    struct Broken;
    impl DatabaseKeyStore for Broken {
        fn load_or_create(&self) -> AppResult<DatabaseKey> {
            Err(AppError::Storage("no keychain".into()))
        }
    }

    struct Fixed(DatabaseKey);
    impl DatabaseKeyStore for Fixed {
        fn load_or_create(&self) -> AppResult<DatabaseKey> {
            Ok(self.0.clone())
        }
    }

    #[test]
    fn falls_back_to_the_file_and_then_sticks_to_it() {
        let dir = temp_dir();
        let path = dir.join("db.key");
        let fallback = KeychainOrFile {
            keychain: Box::new(Broken),
            file: KeyFile(path.clone()),
            database: dir.join("larder.db"),
        };
        let key = fallback.load_or_create().unwrap();
        // A keychain that works later must not replace the file's key.
        let later = KeychainOrFile {
            keychain: Box::new(Fixed(DatabaseKey::generate().unwrap())),
            file: KeyFile(path),
            database: dir.join("larder.db"),
        };
        assert_eq!(later.load_or_create().unwrap(), key);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failing_keychain_never_gives_an_existing_database_another_key() {
        let dir = temp_dir();
        std::fs::write(dir.join("larder.db"), "encrypted with the keychain's key").unwrap();
        let store = KeychainOrFile {
            keychain: Box::new(Broken),
            file: KeyFile(dir.join("db.key")),
            database: dir.join("larder.db"),
        };
        assert!(store.load_or_create().is_err());
        assert!(!dir.join("db.key").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_key_file_left_half_written_does_not_block_the_next_start() {
        let dir = temp_dir();
        std::fs::write(dir.join("db.key.partial"), "").unwrap();
        let file = KeyFile(dir.join("db.key"));
        let key = file.load_or_create().unwrap();
        assert_eq!(file.load_or_create().unwrap(), key);
        assert!(!dir.join("db.key.partial").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_keychain_is_preferred_when_there_is_no_file() {
        let dir = temp_dir();
        let wanted = DatabaseKey::generate().unwrap();
        let store = KeychainOrFile {
            keychain: Box::new(Fixed(wanted.clone())),
            file: KeyFile(dir.join("db.key")),
            database: dir.join("larder.db"),
        };
        assert_eq!(store.load_or_create().unwrap(), wanted);
        assert!(!dir.join("db.key").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
