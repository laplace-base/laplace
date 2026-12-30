//! The lapp archive, `.lar`: a zip of a lapp as its author ships it.
//!
//! ```text
//! back/**                the directory of the lapp backends, as it is deployed:
//!   back/manifest.toml   the manifest of the lapp
//!   back/back.wasm       its backend, if it has one
//!   back/icon.png        its icon, if it has one
//! front/**               its frontend
//! signature.toml         the signature of its author, if it is signed
//! ```
//!
//! The signature is an ed25519 one of [`Lar::digest`] — the SHA-256 of the sorted list of every
//! other file with the SHA-256 of its content — so it holds whatever the order and the compression
//! of the zip entries are. A path is canonical — plain components joined by `/`, no control
//! characters — so that what is signed is what is unpacked.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Read, Seek, Write};
use std::path::{Component, Path};

use ed25519_dalek::{Signature, Signer as _, SigningKey, Verifier as _, VerifyingKey};
use sha2::{Digest as _, Sha256};
use thiserror::Error;

/// The directories of the archive: the deployed back and front directories of the lapp.
pub const BACK: &str = "back/";
pub const FRONT: &str = "front/";
/// The manifest in the archive.
pub const MANIFEST: &str = "back/manifest.toml";
pub const SIGNATURE: &str = "signature.toml";

/// The backend file in the back directory of a lapp, in the archive and deployed: the name the host
/// looks for, the same for every lapp.
pub const BACK_FILE: &str = "back.wasm";

/// The icon of the lapp in its back directory, next to the manifest, if it has one.
pub const ICON_FILE: &str = "icon.png";

const ALGORITHM: &str = "ed25519";

/// The version of the signature format: of the signature file and of what [`Lar::digest`] hashes.
pub const SIGNATURE_VERSION: i64 = 1;

#[derive(Debug, Error)]
pub enum LarError {
    #[error("Archive file operation error: {0}")]
    Io(#[from] io::Error),

    #[error("Archive error: {0}")]
    Zip(#[from] zip::result::ZipError),

    #[error("The archive has no {MANIFEST}")]
    NoManifest,

    #[error("The archive entry '{0}' is not a file of a lapp")]
    InvalidEntry(String),

    #[error("The archive has more than {0} files")]
    TooManyFiles(usize),

    #[error("The archive unpacks to more than {0} bytes")]
    TooLarge(u64),

    #[error("Invalid signature file: {0}")]
    InvalidSignatureFile(String),

    #[error("The signature does not match the files of the archive")]
    BadSignature,
}

pub type LarResult<T> = Result<T, LarError>;

/// What an archive may hold, against archive bombs.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_files: usize,
    pub max_size: u64,
}

impl Default for Limits {
    /// 10 000 files, 256 MiB unpacked.
    fn default() -> Self {
        Self {
            max_files: 10_000,
            max_size: 256 * 1024 * 1024,
        }
    }
}

/// The signature of an archive: the public key of the author and its signature of the digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LarSignature {
    pub public_key: VerifyingKey,
    pub signature: Signature,
}

impl LarSignature {
    fn parse(content: &[u8]) -> LarResult<Self> {
        let invalid = |reason: &str| LarError::InvalidSignatureFile(reason.into());
        let table: toml::Table = std::str::from_utf8(content)
            .map_err(|_| invalid("not UTF-8"))?
            .parse()
            .map_err(|err| LarError::InvalidSignatureFile(format!("{err}")))?;
        let field = |name: &str| {
            table
                .get(name)
                .and_then(toml::Value::as_str)
                .ok_or_else(|| invalid(name))
        };

        if table.get("version").and_then(toml::Value::as_integer) != Some(SIGNATURE_VERSION) {
            return Err(invalid("version"));
        }
        if field("algorithm")? != ALGORITHM {
            return Err(invalid("algorithm"));
        }
        let public_key = hex_decode::<32>(field("public_key")?).ok_or_else(|| invalid("public_key"))?;
        let signature = hex_decode::<64>(field("signature")?).ok_or_else(|| invalid("signature"))?;
        Ok(Self {
            public_key: VerifyingKey::from_bytes(&public_key).map_err(|_| invalid("public_key"))?,
            signature: Signature::from_bytes(&signature),
        })
    }

    fn to_toml(&self) -> String {
        format!(
            "version = {SIGNATURE_VERSION}\nalgorithm = \"{ALGORITHM}\"\npublic_key = \"{}\"\nsignature = \"{}\"\n",
            hex(self.public_key.as_bytes()),
            hex(&self.signature.to_bytes())
        )
    }
}

/// The fingerprint of the public key of an author, as the launcher shows it: the hex of the first
/// 16 bytes of its SHA-256.
pub fn fingerprint(public_key: &VerifyingKey) -> String {
    hex(&Sha256::digest(public_key.as_bytes())[..16])
}

/// The [`fingerprint`] of the public key written as hex, as the installation record keeps it.
pub fn fingerprint_of_hex(public_key: &str) -> Option<String> {
    let key = VerifyingKey::from_bytes(&hex_decode::<32>(public_key)?).ok()?;
    Some(fingerprint(&key))
}

/// A lapp archive in memory: its files by their paths, and its signature.
#[derive(Debug, Clone, Default)]
pub struct Lar {
    files: BTreeMap<String, Vec<u8>>,
    signature: Option<LarSignature>,
}

impl Lar {
    /// Reads an archive, checking every entry: only the files of a lapp, as plain files, within
    /// `limits`.
    pub fn read(reader: impl Read + Seek, limits: Limits) -> LarResult<Self> {
        let mut archive = zip::ZipArchive::new(reader)?;
        // Every entry counts, the directories too: they unpack to nothing, but are still read.
        if archive.len() > limits.max_files {
            return Err(LarError::TooManyFiles(limits.max_files));
        }
        let mut lar = Self::default();
        let mut size = 0;

        for index in 0..archive.len() {
            let entry = archive.by_index(index)?;

            if entry.is_dir() {
                continue;
            }

            let path = entry.name()?.into_owned();
            if entry.is_symlink() || !is_lapp_path(&path) {
                return Err(LarError::InvalidEntry(path));
            }

            // The declared size is not trusted: reading stops past the limit.
            let mut content = Vec::new();
            let left = limits.max_size - size;

            entry.take(left + 1).read_to_end(&mut content)?;

            size += content.len() as u64;
            if size > limits.max_size {
                return Err(LarError::TooLarge(limits.max_size));
            }

            if path == SIGNATURE {
                if lar.signature.replace(LarSignature::parse(&content)?).is_some() {
                    return Err(LarError::InvalidEntry(path));
                }
            } else if lar.files.insert(path.clone(), content).is_some() {
                return Err(LarError::InvalidEntry(path));
            }
        }

        if !lar.files.contains_key(MANIFEST) {
            return Err(LarError::NoManifest);
        }

        Ok(lar)
    }

    pub fn read_file(path: impl AsRef<Path>, limits: Limits) -> LarResult<Self> {
        Self::read(fs::File::open(path)?, limits)
    }

    /// The archive of a deployed lapp: every file of `back_dir`, which has the manifest, and of
    /// `front_dir`, if there is one. Hidden files and symlinks are left out, and `warn` is told of
    /// them and of the files of `back_dir` a lapp is not known to have.
    pub fn from_dirs(back_dir: &Path, front_dir: Option<&Path>, warn: &mut dyn FnMut(String)) -> LarResult<Self> {
        let mut lar = Self::default();
        add_dir(&mut lar.files, BACK, back_dir, back_dir, warn)?;
        if let Some(front_dir) = front_dir {
            add_dir(&mut lar.files, FRONT, front_dir, front_dir, warn)?;
        }
        for (path, _) in lar.back() {
            if !matches!(path, "manifest.toml" | BACK_FILE | ICON_FILE) {
                warn(format!(
                    "'{BACK}{path}' is packed, though a lapp is not known to have it"
                ));
            }
        }

        if !lar.files.contains_key(MANIFEST) {
            return Err(LarError::NoManifest);
        }

        Ok(lar)
    }

    pub fn manifest(&self) -> &[u8] {
        &self.files[MANIFEST]
    }

    /// Whether the lapp has a backend, [`BACK_FILE`] in its back directory.
    pub fn has_backend(&self) -> bool {
        self.files.contains_key(&format!("{BACK}{BACK_FILE}"))
    }

    /// The files of the back directory, by their paths within it.
    pub fn back(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.dir(BACK)
    }

    /// The files of the frontend, by their paths within it.
    pub fn front(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.dir(FRONT)
    }

    fn dir<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = (&'a str, &'a [u8])> + 'a {
        self.files
            .iter()
            .filter_map(move |(path, content)| Some((path.strip_prefix(prefix)?, content.as_slice())))
    }

    pub fn signature(&self) -> Option<&LarSignature> {
        self.signature.as_ref()
    }

    /// The SHA-256 of the sorted lines `<path length>:<path> <hex SHA-256 of the content>` of every
    /// file but the signature. A path has no line break (see `is_relative_path`), and its length
    /// keeps the lines apart whatever it has.
    pub fn digest(&self) -> [u8; 32] {
        let mut list = String::new();
        for (path, content) in &self.files {
            writeln!(list, "{}:{path} {}", path.len(), hex(&Sha256::digest(content))).expect("writing to a string");
        }
        Sha256::digest(list.as_bytes()).into()
    }

    /// The key of the author, if the archive is signed and its signature holds; `None` if it is not
    /// signed.
    pub fn verify(&self) -> LarResult<Option<&VerifyingKey>> {
        let Some(signature) = &self.signature else {
            return Ok(None);
        };
        signature
            .public_key
            .verify(&self.digest(), &signature.signature)
            .map_err(|_| LarError::BadSignature)?;
        Ok(Some(&signature.public_key))
    }

    pub fn sign(&mut self, key: &SigningKey) {
        self.signature = Some(LarSignature {
            public_key: key.verifying_key(),
            signature: key.sign(&self.digest()),
        });
    }

    pub fn write(&self, writer: impl Write + Seek) -> LarResult<()> {
        let mut zip = zip::ZipWriter::new(writer);
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (path, content) in &self.files {
            zip.start_file(path.as_str(), options)?;
            zip.write_all(content)?;
        }
        if let Some(signature) = &self.signature {
            zip.start_file(SIGNATURE, options)?;
            zip.write_all(signature.to_toml().as_bytes())?;
        }
        zip.finish()?;
        Ok(())
    }

    /// Unpacks the lapp: the back directory into `back_dir`, the frontend into `front_dir`. The paths
    /// are checked when the archive is read, and once more here.
    pub fn unpack(&self, back_dir: &Path, front_dir: &Path) -> LarResult<()> {
        for (prefix, dir) in [(BACK, back_dir), (FRONT, front_dir)] {
            fs::create_dir_all(dir)?;
            for (path, content) in self.dir(prefix) {
                if !is_relative_path(path) {
                    return Err(LarError::InvalidEntry(format!("{prefix}{path}")));
                }
                let file = dir.join(path);
                if let Some(parent) = file.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(file, content)?;
            }
        }
        Ok(())
    }
}

/// The name an archive file `file_name` proposes for its lapp: its stem, without the `-<version>`
/// suffix `cargo make lar` adds. The installation may choose another local name.
pub fn proposed_name<'a>(file_name: &'a str, version: &str) -> &'a str {
    let stem = file_name.strip_suffix(".lar").unwrap_or(file_name);
    (!version.is_empty())
        .then(|| stem.strip_suffix(version)?.strip_suffix('-'))
        .flatten()
        .unwrap_or(stem)
}

fn is_lapp_path(path: &str) -> bool {
    path == SIGNATURE
        || [BACK, FRONT]
            .iter()
            .any(|prefix| path.strip_prefix(prefix).is_some_and(is_relative_path))
}

/// Whether `path` is canonical: plain components joined by `/` — no `..`, `.`, root, empty
/// component or `\` — and no control characters. So two paths of an archive are never one file when
/// unpacked, and a path cannot pass for two lines of the digest.
fn is_relative_path(path: &str) -> bool {
    !path.is_empty()
        && !path.chars().any(|ch| ch == '\\' || ch.is_control())
        && path.split('/').all(|component| {
            let mut components = Path::new(component).components();
            matches!(components.next(), Some(Component::Normal(normal)) if normal.to_str() == Some(component))
                && components.next().is_none()
        })
}

fn add_dir(
    files: &mut BTreeMap<String, Vec<u8>>,
    prefix: &str,
    root: &Path,
    dir: &Path,
    warn: &mut dyn FnMut(String),
) -> LarResult<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        if entry.file_name().to_string_lossy().starts_with('.') {
            warn(format!("'{}' is hidden and left out", path.display()));
        } else if file_type.is_symlink() {
            warn(format!("'{}' is a symlink and left out", path.display()));
        } else if file_type.is_dir() {
            add_dir(files, prefix, root, &path, warn)?;
        } else if file_type.is_file() {
            let relative = path.strip_prefix(root).expect("a path within the root");
            let relative = relative
                .to_str()
                .ok_or_else(|| LarError::InvalidEntry(relative.display().to_string()))?
                .replace(std::path::MAIN_SEPARATOR, "/");
            // What is packed can be read back.
            if !is_relative_path(&relative) {
                return Err(LarError::InvalidEntry(format!("{prefix}{relative}")));
            }
            files.insert(format!("{prefix}{relative}"), fs::read(&path)?);
        }
    }
    Ok(())
}

pub fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
            write!(out, "{byte:02x}").expect("writing to a string");
            out
        })
}

pub fn hex_decode<const N: usize>(text: &str) -> Option<[u8; N]> {
    let text = text.trim();
    if text.len() != N * 2 {
        return None;
    }
    let mut bytes = [0; N];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(bytes)
}

/// A new signing key of an author, from the random source of the system.
pub fn generate_key() -> SigningKey {
    let mut secret = [0; 32];
    getrandom::fill(&mut secret).expect("the system has a random source");
    SigningKey::from_bytes(&secret)
}

/// Writes `key` as the hex of its secret to the new file `path`, which only its owner can read; an
/// existing file is an error, not replaced.
pub fn write_key(path: &Path, key: &SigningKey) -> LarResult<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)?.write_all(hex(&key.to_bytes()).as_bytes())?;
    Ok(())
}

/// A signing key kept as the hex of its secret, as [`write_key`] writes it.
pub fn read_key(path: &Path) -> LarResult<SigningKey> {
    let content = fs::read_to_string(path)?;
    let secret = hex_decode::<32>(&content).ok_or_else(|| {
        LarError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("'{}' is not a signing key", path.display()),
        ))
    })?;
    Ok(SigningKey::from_bytes(&secret))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::{env, process};

    use super::*;

    fn lar() -> Lar {
        let mut lar = Lar::default();
        lar.files
            .insert(MANIFEST.into(), b"[application]\ntitle = \"T\"\n".to_vec());
        lar.files.insert(format!("{BACK}{BACK_FILE}"), b"\0asm".to_vec());
        lar.files.insert(format!("{BACK}data/seed.json"), b"{}".to_vec());
        lar.files.insert(format!("{FRONT}index.html"), b"<html>".to_vec());
        lar.files.insert(format!("{FRONT}dist/a.js"), b"a()".to_vec());
        lar
    }

    fn round_trip(lar: &Lar) -> LarResult<Lar> {
        let mut bytes = Cursor::new(Vec::new());
        lar.write(&mut bytes).unwrap();
        Lar::read(Cursor::new(bytes.into_inner()), Limits::default())
    }

    /// A zip of the entries `(path, content)` as they are, unchecked.
    fn raw_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (path, content) in entries {
            zip.start_file(*path, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(content).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn written_archive_reads_and_unpacks_the_same() {
        let read = round_trip(&lar()).unwrap();
        assert_eq!(read.files, lar().files);
        assert_eq!(read.verify().unwrap(), None);

        let dir = env::temp_dir().join(format!("laplace-lar-{}", process::id()));
        fs::remove_dir_all(&dir).ok();
        read.unpack(&dir.join("back"), &dir.join("front")).unwrap();
        assert_eq!(fs::read(dir.join("back/back.wasm")).unwrap(), b"\0asm");
        assert_eq!(fs::read(dir.join("back/manifest.toml")).unwrap(), read.manifest());
        assert_eq!(fs::read(dir.join("back/data/seed.json")).unwrap(), b"{}");
        assert_eq!(fs::read(dir.join("front/dist/a.js")).unwrap(), b"a()");

        // Hidden files and symlinks are left out, with warnings; so is told an unknown back file.
        fs::write(dir.join("front/.DS_Store"), b"x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/os-release", dir.join("front/link")).unwrap();
        let mut warnings = Vec::new();
        let packed = Lar::from_dirs(&dir.join("back"), Some(&dir.join("front")), &mut |warning| {
            warnings.push(warning)
        })
        .unwrap();
        assert_eq!(packed.files, lar().files);
        assert!(
            warnings.iter().any(|warning| warning.contains(".DS_Store")),
            "{warnings:?}"
        );
        assert!(
            warnings.iter().any(|warning| warning.contains("data/seed.json")),
            "{warnings:?}"
        );
        #[cfg(unix)]
        assert!(
            warnings.iter().any(|warning| warning.contains("symlink")),
            "{warnings:?}"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn signature_holds_for_the_files_signed_only() {
        let key = generate_key();
        let mut signed = lar();
        signed.sign(&key);

        let read = round_trip(&signed).unwrap();
        assert_eq!(read.verify().unwrap(), Some(&key.verifying_key()));

        let mut changed = read.clone();
        changed.files.insert(format!("{FRONT}index.html"), b"<evil>".to_vec());
        assert!(matches!(changed.verify(), Err(LarError::BadSignature)));

        let mut added = read.clone();
        added.files.insert(format!("{FRONT}more.js"), Vec::new());
        assert!(matches!(added.verify(), Err(LarError::BadSignature)));

        let mut other_key = read;
        let stranger = generate_key();
        other_key.signature.as_mut().unwrap().public_key = stranger.verifying_key();
        assert!(matches!(other_key.verify(), Err(LarError::BadSignature)));
        assert_eq!(fingerprint(&key.verifying_key()).len(), 32);
    }

    #[test]
    fn entries_outside_of_a_lapp_are_refused() {
        let manifest: (&str, &[u8]) = (MANIFEST, b"");
        for path in [
            "front/../escape",
            "/etc/os-release",
            "../escape",
            "back/../escape",
            "manifest.toml",
            "other.txt",
            "front/a\\..\\b",
            // Not canonical: they would be one file with `front/a/b` when unpacked.
            "front/a/./b",
            "front/a//b",
            // A line break would let a path pass for two lines of the digest.
            "front/x 00\nfront/y",
            "front/a\tb",
        ] {
            let bytes = raw_zip(&[manifest, (path, b"x")]);
            assert!(
                matches!(
                    Lar::read(Cursor::new(bytes), Limits::default()),
                    Err(LarError::InvalidEntry(_))
                ),
                "{path}"
            );
        }
        let no_manifest = raw_zip(&[("front/index.html", b""), ("back/back.wasm", b"")]);
        assert!(matches!(
            Lar::read(Cursor::new(no_manifest), Limits::default()),
            Err(LarError::NoManifest)
        ));
    }

    #[test]
    fn broken_signature_file_is_refused() {
        for signature in [
            "",
            "version = 1\nalgorithm = \"rsa\"\npublic_key = \"00\"\nsignature = \"00\"",
            "version = 1\nalgorithm = \"ed25519\"\npublic_key = \"zz\"\nsignature = \"00\"",
            // No version, or another one.
            "algorithm = \"ed25519\"\npublic_key = \"00\"\nsignature = \"00\"",
            "version = 2\nalgorithm = \"ed25519\"\npublic_key = \"00\"\nsignature = \"00\"",
            "not toml =",
        ] {
            let bytes = raw_zip(&[(MANIFEST, b""), (SIGNATURE, signature.as_bytes())]);
            assert!(
                matches!(
                    Lar::read(Cursor::new(bytes), Limits::default()),
                    Err(LarError::InvalidSignatureFile(_))
                ),
                "{signature}"
            );
        }
    }

    #[test]
    fn key_file_is_private_and_not_replaced() {
        let path = env::temp_dir().join(format!("laplace-lar-key-{}", process::id()));
        fs::remove_file(&path).ok();
        let key = generate_key();

        write_key(&path, &key).unwrap();
        assert_eq!(read_key(&path).unwrap().to_bytes(), key.to_bytes());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert!(write_key(&path, &generate_key()).is_err());
        assert_eq!(read_key(&path).unwrap().to_bytes(), key.to_bytes());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn symlinks_are_refused() {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file(MANIFEST, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.add_symlink(
            "front/link",
            "/etc/os-release",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        let bytes = zip.finish().unwrap().into_inner();
        assert!(matches!(
            Lar::read(Cursor::new(bytes), Limits::default()),
            Err(LarError::InvalidEntry(_))
        ));
    }

    #[test]
    fn limits_are_kept() {
        let big = vec![0; 1000];
        let bytes = raw_zip(&[(MANIFEST, b""), ("front/big", &big)]);
        let small = Limits {
            max_files: 10,
            max_size: 999,
        };
        assert!(matches!(
            Lar::read(Cursor::new(bytes), small),
            Err(LarError::TooLarge(999))
        ));

        // Directory entries count too.
        let many = raw_zip(&[(MANIFEST, b""), ("front/a", b""), ("front/d/", b"")]);
        let few = Limits {
            max_files: 2,
            max_size: 1000,
        };
        assert!(matches!(
            Lar::read(Cursor::new(many), few),
            Err(LarError::TooManyFiles(2))
        ));
    }

    #[test]
    fn name_proposed_by_the_file() {
        assert_eq!(proposed_name("todo-0.1.0.lar", "0.1.0"), "todo");
        assert_eq!(proposed_name("todo.lar", "0.1.0"), "todo");
        assert_eq!(proposed_name("my-todo.lar", ""), "my-todo");
        assert_eq!(proposed_name("todo-0.2.0.lar", "0.1.0"), "todo-0.2.0");
    }

    #[test]
    fn hex_round_trip() {
        let bytes = [0u8, 1, 0xab, 0xff];
        assert_eq!(hex(&bytes), "0001abff");
        assert_eq!(hex_decode::<4>("0001abff"), Some(bytes));
        assert_eq!(hex_decode::<4>("0001ab"), None);
        assert_eq!(hex_decode::<2>("zz00"), None);
    }
}
