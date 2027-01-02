//! Encryption at rest for Cedar.
//!
//! * [`Vault`]: the key file beside cedar's database. It holds one random master key, wrapped
//!   once per way of opening it: the password, the recovery key, and a key per enrolled device
//!   (what a phone releases after Face ID). Nothing in the file opens the databases by itself.
//! * [`db`]: SQLite databases encrypted with SQLCipher under a key derived from the master key.
//! * [`stream`]: a stream (an archive of a workspace's files) encrypted in authenticated chunks.
//! * [`envelope`]: single secrets (an API key, a password), each under a key of its own that is
//!   wrapped under a key derived from the master key.
//! * [`pq`]: what is sealed to, or signed with, a key pair, with post-quantum algorithms.
//! * [`restart`]: how a server gets back to its locked state, by starting itself afresh, so no
//!   background task is left holding the database or the key.

pub mod db;
pub mod envelope;
mod keyfile;
pub mod harden;
pub mod pq;
pub mod tls;
mod restart;
pub mod stream;

pub use keyfile::{Credential, DbKey, DeviceInfo, KdfParams, MasterKey, UnlockError, Vault, MIN_PASSWORD_CHARS};
pub use restart::restart;
/// For the secrets callers hold on their way here (a password read from a file).
pub use zeroize;

/// The purpose cedar's own database key is derived for.
pub const CEDAR_DB: &str = "db:cedar";
/// The purpose cedar-chat's database key is derived for; cedar hands it to the chat in front.
pub const CHAT_DB: &str = "db:chat";
/// The purpose the key of cedar's sealed workspaces is derived for (see [`stream`]).
pub const WORKSPACES: &str = "workspaces";
/// The purpose the key that wraps the keys of saved credentials is derived for (see [`envelope`]).
pub const CREDENTIALS: &str = "credentials";
