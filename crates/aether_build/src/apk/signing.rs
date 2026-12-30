//! Signs Android apps, with version 2 of Android's scheme. All phones that the player supports
//! know it. App bundles are signed like Java archives, which is what stores check.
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

/// `rsaEncryption` and, with another last byte, `sha256WithRSAEncryption`.
const RSA: [u8; 9] = [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
const SHA_256: [u8; 9] = [0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01];
/// What PKCS #7 calls data; the last byte 2 means signed data.
const DATA: [u8; 9] = [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x01];

/// An element of a certificate.
struct Der<'a> {
    tag: u8,
    content: &'a [u8],
    /// All of it, with its tag and length.
    whole: &'a [u8],
    /// What comes after it.
    rest: &'a [u8],
}

/// Splits off the first element.
fn read_der(from: &[u8]) -> Option<Der<'_>> {
    let (&tag, rest) = from.split_first()?;
    let (&first, mut rest) = rest.split_first()?;
    let mut length = usize::from(first);
    if first >= 128 {
        let (bytes, after) = rest.split_at_checked(usize::from(first & 127))?;
        if bytes.len() > 4 {
            return None;
        }
        length = bytes.iter().fold(0, |sum, &b| sum << 8 | usize::from(b));
        rest = after;
    }
    let (content, after) = rest.split_at_checked(length)?;
    Some(Der { tag, content, whole: &from[..from.len() - after.len()], rest: after })
}

/// The issuer and the serial number of a certificate, which signatures name it by.
fn issuer_and_serial(certificate: &[u8]) -> Option<Vec<u8>> {
    let signed = read_der(read_der(certificate)?.content)?;
    let mut serial = read_der(signed.content)?;
    // The first version of certificates does not say that it is one.
    if serial.tag == 0xa0 {
        serial = read_der(serial.rest)?;
    }
    let algorithm = read_der(serial.rest)?;
    let issuer = read_der(algorithm.rest)?;
    Some([issuer.whole, serial.whole].concat())
}

/// The files that sign an archive like a Java archive, for `META-INF`. `files` are its names and
/// contents.
pub fn sign_like_jar(
    files: &[(&str, &[u8])],
    identity: &Identity,
) -> Result<[(&'static str, Vec<u8>); 3], Failed> {
    let sum = |content: &[u8]| STANDARD.encode(Sha256::digest(content));
    let sections: Vec<String> = files
        .iter()
        .map(|(name, content)| {
            format!("{}SHA-256-Digest: {}\r\n\r\n", header("Name", name), sum(content))
        })
        .collect();
    let start = "Manifest-Version: 1.0\r\nCreated-By: Aether\r\n\r\n";
    let manifest = [start, &sections.concat()].concat();
    let mut signed = format!(
        "Signature-Version: 1.0\r\nCreated-By: Aether\r\nSHA-256-Digest-Manifest: {}\r\n\r\n",
        sum(manifest.as_bytes())
    );
    for ((name, _), section) in files.iter().zip(&sections) {
        let digest = sum(section.as_bytes());
        signed += &format!("{}SHA-256-Digest: {digest}\r\n\r\n", header("Name", name));
    }

    const SEQUENCE: u8 = 0x30;
    const SET: u8 = 0x31;
    let algorithm = |id: &[u8]| der(SEQUENCE, &[der(0x06, id), der(0x05, &[])].concat());
    let one = der(0x02, &[1]);
    let certificate = &identity.certificate;
    let named = issuer_and_serial(certificate).ok_or("the certificate is damaged")?;
    let signature = identity.key.sign(signed.as_bytes()).to_vec();
    let signer = [
        one.clone(),
        der(SEQUENCE, &named),
        algorithm(&SHA_256),
        algorithm(&RSA),
        der(0x04, &signature),
    ];
    let content = [
        one,
        der(SET, &algorithm(&SHA_256)),
        der(SEQUENCE, &der(0x06, &DATA)),
        der(0xa0, certificate),
        der(SET, &der(SEQUENCE, &signer.concat())),
    ];
    let mut signed_data = DATA;
    signed_data[8] = 2;
    let content = der(0xa0, &der(SEQUENCE, &content.concat()));
    let block = der(SEQUENCE, &[der(0x06, &signed_data), content].concat());
    Ok([
        ("META-INF/MANIFEST.MF", manifest.into_bytes()),
        ("META-INF/AETHER.SF", signed.into_bytes()),
        ("META-INF/AETHER.RSA", block),
    ])
}

/// A line of a Java manifest. Long ones go on in the next line, after a space.
fn header(name: &str, value: &str) -> String {
    let mut out = String::new();
    let mut length = 0;
    for c in format!("{name}: {value}").chars() {
        if length + c.len_utf8() > 70 {
            out += "\r\n ";
            length = 1;
        }
        out.push(c);
        length += c.len_utf8();
    }
    out + "\r\n"
}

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
    fn certificates_are_named_by_their_issuer() {
        let folder = std::env::temp_dir().join(format!("aether-issuer-{}", std::process::id()));
        let identity = Identity::load(&folder.join("key.pem")).unwrap();
        let named = issuer_and_serial(&identity.certificate).unwrap();
        let Der { tag, content: issuer, rest, .. } = read_der(&named).unwrap();
        assert_eq!(tag, 0x30);
        assert!(issuer.ends_with(b"Game made with Aether"));
        assert_eq!((rest[0], rest[1], rest.len()), (2, 8, 10));
        for length in 0..100 {
            // Damaged ones are noticed, without a panic.
            assert_eq!(issuer_and_serial(&identity.certificate[..length]), None);
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn long_lines_of_manifests_are_broken() {
        let name = "ä".repeat(100);
        let line = header("Name", &name);
        assert!(line.split("\r\n").all(|l| l.len() <= 70));
        assert_eq!(line.replace("\r\n ", ""), format!("Name: {name}\r\n"));
    }

    #[test]
    fn lengths_are_written_like_certificates_need_them() {
        assert_eq!(der(5, &[]), [5, 0]);
        assert_eq!(der(4, &[7; 127])[..2], [4, 127]);
        assert_eq!(der(4, &[7; 128])[..3], [4, 0x81, 128]);
        assert_eq!(der(4, &[7; 300])[..4], [4, 0x82, 1, 44]);
    }
}
