//! A memory export as a file: encrypted to a passphrase in the [age](https://age-encryption.org)
//! format (scrypt for the key, ChaCha20-Poly1305 for the content) and ASCII-armored, so it is
//! text that `age -d` opens without cedar. No export leaves the server any other way.

use age::armor::{ArmoredReader, ArmoredWriter, Format};
use age::secrecy::SecretString;
use age::{DecryptError, Decryptor, Encryptor};
use std::io::{Read, Write};

/// The fewest characters a passphrase an export is encrypted to may have.
pub const MIN_PASSPHRASE_CHARS: usize = 8;
/// The most plaintext an encrypted file may hold: far above what an owner's budgets allow, and
/// low enough that a crafted file can't fill memory.
const MAX_PLAINTEXT_BYTES: u64 = 64 << 20;
/// The largest scrypt work factor accepted when opening a file (N = 2^22, what the age tool
/// accepts): a file sealed on a faster computer still opens, one made to cost hours does not.
const MAX_WORK_FACTOR: u8 = 22;

/// The first line of an armored age file.
const ARMOR_BEGIN: &str = "-----BEGIN AGE ENCRYPTED FILE-----";

/// Why a file did not open.
#[derive(Debug, PartialEq, Eq)]
pub enum OpenError {
    /// Not an armored age file.
    NotAge,
    /// An age file that isn't encrypted to a passphrase.
    NotPassphrase,
    /// The passphrase is wrong.
    WrongPassphrase,
    /// The file is cut short or was changed.
    Damaged,
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            OpenError::NotAge => "that is not an encrypted memory export (an armored age file)",
            OpenError::NotPassphrase => "that age file is not encrypted to a passphrase",
            OpenError::WrongPassphrase => "wrong passphrase",
            OpenError::Damaged => "the file is damaged or incomplete",
        })
    }
}

/// Whether `text` looks like an armored age file.
pub fn is_sealed(text: &str) -> bool {
    text.trim_start().starts_with(ARMOR_BEGIN)
}

/// Encrypt `plaintext` to `passphrase`, armored. Takes about a second (scrypt), so call it off
/// the async threads.
pub fn seal(passphrase: &str, plaintext: &[u8]) -> std::io::Result<String> {
    let encryptor = Encryptor::with_user_passphrase(SecretString::from(passphrase.to_owned()));
    let armor = ArmoredWriter::wrap_output(Vec::new(), Format::AsciiArmor)?;
    let mut writer = encryptor.wrap_output(armor)?;
    writer.write_all(plaintext)?;
    let out = writer.finish()?.finish()?;
    String::from_utf8(out).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

/// Decrypt what [`seal`] (or `age -p -a`) made. Takes about a second, like [`seal`].
pub fn open(passphrase: &str, armored: &str) -> Result<Vec<u8>, OpenError> {
    if !is_sealed(armored) {
        return Err(OpenError::NotAge);
    }
    let decryptor =
        Decryptor::new(ArmoredReader::new(armored.trim().as_bytes())).map_err(|_| OpenError::Damaged)?;
    if !decryptor.is_scrypt() {
        return Err(OpenError::NotPassphrase);
    }
    let mut identity = age::scrypt::Identity::new(SecretString::from(passphrase.to_owned()));
    identity.set_max_work_factor(MAX_WORK_FACTOR);
    let reader = decryptor
        .decrypt(std::iter::once(&identity as &dyn age::Identity))
        .map_err(|e| match e {
            DecryptError::DecryptionFailed
            | DecryptError::KeyDecryptionFailed
            | DecryptError::NoMatchingKeys => OpenError::WrongPassphrase,
            _ => OpenError::Damaged,
        })?;
    let mut out = Vec::new();
    reader
        .take(MAX_PLAINTEXT_BYTES + 1)
        .read_to_end(&mut out)
        .map_err(|_| OpenError::Damaged)?;
    if out.len() as u64 > MAX_PLAINTEXT_BYTES {
        return Err(OpenError::Damaged);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sealed_file_opens_with_its_passphrase_only() {
        let sealed = seal("correct horse battery", b"{\"items\":[]}").unwrap();
        assert!(is_sealed(&sealed));
        assert!(sealed.trim_end().ends_with("-----END AGE ENCRYPTED FILE-----"));
        assert!(!sealed.contains("items"));
        assert_eq!(open("correct horse battery", &sealed).unwrap(), b"{\"items\":[]}");
        assert_eq!(open("correct horse", &sealed), Err(OpenError::WrongPassphrase));
        assert_eq!(open("x", "{\"items\":[]}"), Err(OpenError::NotAge));
        // A changed byte in the body.
        let mut lines: Vec<String> = sealed.lines().map(String::from).collect();
        let last = lines.len() - 2;
        lines[last] = lines[last].chars().rev().collect();
        assert!(open("correct horse battery", &lines.join("\n")).is_err());
    }
}
