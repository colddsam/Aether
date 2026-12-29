//! Signs Android apps, with version 2 of Android's scheme. All phones that the player supports
//! know it.
//!
//! <https://source.android.com/docs/security/features/apksigning/v2>

use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rsa::PrivateKey;
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::{DecodePrivateKey, EncodePrivateKey, EncodePublicKey, LineEnding};
use rsa::signature::{SignatureEncoding, Signer};
use sha2::{Digest, Sha256};

/// Stores ask for at least this much.
const KEY_BITS: usize = 2048;
/// RSA with PKCS #1 v1.5 and SHA-256, in Android's list.
const ALGORITHM: u32 = 0x0103;
const SCHEME: u32 = 0x7109_871a;
const MAGIC: &[u8] = b"APK Sig Block 42";

/// Proves that updates of an app come from the same person.
pub struct Identity {
    key: SigningKey<Sha256>,
    public_key: Vec<u8>,
    certificate: Vec<u8>,
}

type Failed = Box<dyn std::error::Error + Send + Sync>;

impl Identity {
    /// Reads the identity of this user, or creates it the first time.
    pub fn load(file: &Path) -> Result<Self, Failed> {
        match std::fs::read_to_string(file) {
            Ok(text) => Self::from_pem(&text)
                .map_err(|e| format!("{} is damaged: {e}", file.display()).into()),
            // Anything else could mean that there is one, which must not be replaced.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let (identity, pem) = Self::create()?;
                aether_platform::write_private(file, pem.as_bytes())?;
                Ok(identity)
            }
            Err(error) => Err(format!("{} cannot be read: {error}", file.display()).into()),
        }
    }

    fn create() -> Result<(Self, String), Failed> {
        let key = PrivateKey::new(&mut getrandom::SysRng, KEY_BITS)?;
        let certificate = certificate(&key)?;
        let mut pem = key.to_pkcs8_pem(LineEnding::LF)?.to_string();
        pem += &format!("{BEGIN}\n");
        let text = STANDARD.encode(&certificate);
        for start in (0..text.len()).step_by(64) {
            pem += &text[start..text.len().min(start + 64)];
            pem.push('\n');
        }
        pem += &format!("{END}\n");
        Ok((Self::new(key, certificate)?, pem))
    }

    fn from_pem(text: &str) -> Result<Self, Failed> {
        let (key, rest) = text.split_once(BEGIN).ok_or("the certificate is missing")?;
        let certificate = rest.split_once(END).ok_or("the certificate is incomplete")?.0;
        let certificate: String = certificate.split_whitespace().collect();
        Self::new(PrivateKey::from_pkcs8_pem(key.trim())?, STANDARD.decode(certificate)?)
    }

    fn new(key: PrivateKey, certificate: Vec<u8>) -> Result<Self, Failed> {
        let public_key = key.to_public_key().to_public_key_der()?.into_vec();
        Ok(Self { key: SigningKey::new(key), public_key, certificate })
    }
}

const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
const END: &str = "-----END CERTIFICATE-----";

/// Tag, length and content, as certificates are written.
fn der(tag: u8, content: &[u8]) -> Vec<u8> {
    let length = content.len().to_be_bytes();
    let start = length.iter().position(|&b| b != 0).unwrap_or(length.len() - 1);
    let mut out = vec![tag];
    if content.len() < 128 {
        out.push(content.len() as u8);
    } else {
        out.push(0x80 | (length.len() - start) as u8);
        out.extend(&length[start..]);
    }
    out.extend(content);
    out
}

/// Android only compares certificates, so the user can vouch for themselves.
fn certificate(key: &PrivateKey) -> Result<Vec<u8>, Failed> {
    const SEQUENCE: u8 = 0x30;
    let algorithm = der(
        SEQUENCE,
        &[der(0x06, &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0b]), der(0x05, &[])]
            .concat(),
    );
    let public_key = key.to_public_key().to_public_key_der()?.into_vec();
    let mut serial = Sha256::digest(&public_key)[..8].to_vec();
    // Neither negative nor with a zero in front.
    serial[0] = serial[0] & 0x7f | 0x40;
    let name = [der(0x06, &[0x55, 0x04, 0x03]), der(0x0c, b"Game made with Aether")].concat();
    let name = der(SEQUENCE, &der(0x31, &der(SEQUENCE, &name)));
    // Stores want it to be valid for decades.
    let validity = [der(0x17, b"250101000000Z"), der(0x18, b"20750101000000Z")].concat();
    let parts = [
        der(0x02, &serial),
        algorithm.clone(),
        name.clone(),
        der(SEQUENCE, &validity),
        name,
        public_key,
    ];
    let content = der(SEQUENCE, &parts.concat());
    let signature = SigningKey::<Sha256>::new(key.clone()).sign(&content).to_vec();
    let signature = der(0x03, &[&[0][..], &signature].concat());
    Ok(der(SEQUENCE, &[content, algorithm, signature].concat()))
}

/// With its length in front.
fn sized(content: &[u8]) -> Vec<u8> {
    [&(content.len() as u32).to_le_bytes()[..], content].concat()
}

/// Android's checksum of an archive: that of the checksums of its pieces.
fn digest(sections: [&[u8]; 3]) -> Vec<u8> {
    let pieces: Vec<&[u8]> = sections.iter().flat_map(|s| s.chunks(1 << 20)).collect();
    let mut all = Sha256::new();
    all.update([0x5a]);
    all.update((pieces.len() as u32).to_le_bytes());
    for piece in pieces {
        let mut one = Sha256::new();
        one.update([0xa5]);
        one.update((piece.len() as u32).to_le_bytes());
        one.update(piece);
        all.update(one.finalize());
    }
    all.finalize().to_vec()
}

/// Puts a signature into a finished archive, between its files and its table of contents.
pub fn sign(archive: &[u8], identity: &Identity) -> Result<Vec<u8>, Failed> {
    // Archives of this crate have no comment, so the last part has a fixed length.
    let end = archive.len().checked_sub(22).ok_or("the archive is too short")?;
    let (rest, last) = archive.split_at(end);
    if !last.starts_with(b"PK\x05\x06") {
        return Err("the archive has no end".into());
    }
    let start = u32::from_le_bytes(last[16..20].try_into()?);
    let (files, table) = rest.split_at_checked(start as usize).ok_or("the archive is damaged")?;

    let algorithm = ALGORITHM.to_le_bytes();
    let of = |content: &[u8]| sized(&sized(&[&algorithm[..], &sized(content)].concat()));
    let signed = [
        of(&digest([files, table, last])),
        sized(&sized(&identity.certificate)),
        // No further attributes.
        sized(&[]),
    ]
    .concat();
    let signature = identity.key.sign(&signed).to_vec();
    let signer = [sized(&signed), of(&signature), sized(&identity.public_key)].concat();
    let value = sized(&sized(&signer));

    let pair = [&SCHEME.to_le_bytes()[..], &value].concat();
    // Everything after this first length, which is repeated before the end.
    let length = (8 + pair.len() + 8 + MAGIC.len()) as u64;
    let mut out = Vec::with_capacity(archive.len() + length as usize + 8);
    out.extend(files);
    out.extend(length.to_le_bytes());
    out.extend((pair.len() as u64).to_le_bytes());
    out.extend(&pair);
    out.extend(length.to_le_bytes());
    out.extend(MAGIC);
    let moved = u32::try_from(out.len()).map_err(|_| "the app is larger than 4 GB")?;
    out.extend(table);
    out.extend(&last[..16]);
    out.extend(moved.to_le_bytes());
    out.extend(&last[20..]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_identity_stays_the_same() {
        let folder = std::env::temp_dir().join(format!("aether-key-{}", std::process::id()));
        let file = folder.join("deeper/key.pem");
        let first = Identity::load(&file).unwrap();
        let second = Identity::load(&file).unwrap();
        assert_eq!(first.certificate, second.certificate);
        assert_eq!(first.public_key, second.public_key);
        // A damaged one is reported, not replaced.
        std::fs::write(&file, "x").unwrap();
        assert!(Identity::load(&file).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "x");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn lengths_are_written_like_certificates_need_them() {
        assert_eq!(der(5, &[]), [5, 0]);
        assert_eq!(der(4, &[7; 127])[..2], [4, 127]);
        assert_eq!(der(4, &[7; 128])[..3], [4, 0x81, 128]);
        assert_eq!(der(4, &[7; 300])[..4], [4, 0x82, 1, 44]);
    }
}
