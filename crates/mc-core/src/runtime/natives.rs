use super::layout::checked_join;
use crate::{LauncherError, LauncherResult};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub(crate) const SHORT_HASH_LEN: usize = 16;
const MANIFEST_VERSION: u32 = 1;
const MAX_MANIFEST_BYTES: u64 = 4 * 1024 * 1024;
const MAX_EXTRACT_BYTES: u64 = 512 * 1024 * 1024;

pub(crate) struct NativeArchive {
    pub path: PathBuf,
    pub exclude: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NativeManifest {
    version: u32,
    fingerprint: String,
    files: Vec<NativeManifestEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NativeManifestEntry {
    path: String,
    size: u64,
}

fn is_link(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

pub(crate) fn short_hash(fingerprint: &str) -> &str {
    &fingerprint[..SHORT_HASH_LEN.min(fingerprint.len())]
}

pub(crate) fn fingerprint(archives: &[NativeArchive]) -> LauncherResult<String> {
    let mut hasher = Sha256::new();
    hasher.update(b"memoria-natives-v1\0");
    hasher.update((archives.len() as u64).to_le_bytes());

    let mut buffer = [0_u8; 64 * 1024];
    for archive in archives {
        let meta = std::fs::symlink_metadata(&archive.path)?;
        if is_link(&meta) || !meta.is_file() {
            return Err(LauncherError::UnsafePath(
                archive.path.display().to_string(),
            ));
        }
        let mut file = File::open(&archive.path)?;
        let mut file_hasher = Sha256::new();
        loop {
            let n = file.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            file_hasher.update(&buffer[..n]);
        }
        hasher.update(file_hasher.finalize());

        let mut excludes = archive.exclude.clone();
        excludes.sort();
        excludes.dedup();
        hasher.update((excludes.len() as u64).to_le_bytes());
        for exclude in excludes {
            hasher.update((exclude.len() as u64).to_le_bytes());
            hasher.update(exclude.as_bytes());
        }
    }

    Ok(format!("{:x}", hasher.finalize()))
}

fn manifest_path(target: &Path) -> LauncherResult<PathBuf> {
    let parent = target
        .parent()
        .ok_or_else(|| LauncherError::UnsafePath(target.display().to_string()))?;
    let name = target
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| LauncherError::UnsafePath(target.display().to_string()))?;
    Ok(parent.join(format!("{name}.json")))
}

pub(crate) fn is_valid_cache(target: &Path, expected_fingerprint: &str) -> bool {
    let Ok(dir_meta) = std::fs::symlink_metadata(target) else {
        return false;
    };
    if is_link(&dir_meta) || !dir_meta.is_dir() {
        return false;
    }
    let Ok(manifest_file) = manifest_path(target) else {
        return false;
    };
    let Ok(file_meta) = std::fs::symlink_metadata(&manifest_file) else {
        return false;
    };
    if is_link(&file_meta) || !file_meta.is_file() || file_meta.len() > MAX_MANIFEST_BYTES {
        return false;
    }
    let Ok(bytes) = std::fs::read(&manifest_file) else {
        return false;
    };
    let Ok(manifest) = serde_json::from_slice::<NativeManifest>(&bytes) else {
        return false;
    };
    if manifest.version != MANIFEST_VERSION || manifest.fingerprint != expected_fingerprint {
        return false;
    }
    for entry in &manifest.files {
        let Ok(joined) = checked_join(target, Path::new(&entry.path)) else {
            return false;
        };
        let mut cursor = target.to_path_buf();
        for component in Path::new(&entry.path).components() {
            cursor.push(component);
            let Ok(meta) = std::fs::symlink_metadata(&cursor) else {
                return false;
            };
            if is_link(&meta) {
                return false;
            }
        }
        let Ok(meta) = std::fs::symlink_metadata(&joined) else {
            return false;
        };
        if is_link(&meta) || !meta.is_file() || meta.len() != entry.size {
            return false;
        }
    }
    true
}

/// Ensures `target` holds the extracted `archives` matching `expected_fingerprint`.
/// Returns `Ok(true)` on cache hit (extraction skipped), `Ok(false)` when newly extracted.
pub(crate) fn ensure_extracted(
    archives: &[NativeArchive],
    target: &Path,
    expected_fingerprint: &str,
) -> LauncherResult<bool> {
    if is_valid_cache(target, expected_fingerprint) {
        return Ok(true);
    }

    let parent = target
        .parent()
        .ok_or_else(|| LauncherError::UnsafePath(target.display().to_string()))?;
    std::fs::create_dir_all(parent)?;
    let parent_meta = std::fs::symlink_metadata(parent)?;
    if is_link(&parent_meta) || !parent_meta.is_dir() {
        return Err(LauncherError::UnsafePath(parent.display().to_string()));
    }

    let manifest_file = manifest_path(target)?;
    for path in [target, manifest_file.as_path()] {
        match std::fs::symlink_metadata(path) {
            Ok(meta) if is_link(&meta) => {
                return Err(LauncherError::UnsafePath(path.display().to_string()));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }

    let token = uuid::Uuid::new_v4().simple().to_string();
    let staging = parent.join(format!(".tmp-{token}"));
    let entries = match extract_into_dir(archives, &staging) {
        Ok(entries) => entries,
        Err(error) => {
            let _ = super::cleanup::safe_remove_path(&staging);
            return Err(error);
        }
    };

    if manifest_file.exists() {
        super::cleanup::safe_remove_path(&manifest_file)?;
    }
    if target.exists() {
        super::cleanup::safe_remove_path(target)?;
    }

    if let Err(error) = std::fs::rename(&staging, target) {
        let _ = super::cleanup::safe_remove_path(&staging);
        return Err(error.into());
    }

    let manifest = NativeManifest {
        version: MANIFEST_VERSION,
        fingerprint: expected_fingerprint.to_string(),
        files: entries,
    };
    let manifest_bytes = serde_json::to_vec(&manifest)
        .map_err(|e| LauncherError::Internal(format!("序列化 native 清单失败: {e}")))?;
    let temp_manifest = parent.join(format!(".tmp-{token}.json"));
    let write_result = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_manifest)?;
        f.write_all(&manifest_bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&temp_manifest, &manifest_file)
    })();
    if let Err(error) = write_result {
        let _ = std::fs::remove_file(&temp_manifest);
        return Err(error.into());
    }

    Ok(false)
}

fn extract_into_dir(
    archives: &[NativeArchive],
    target: &Path,
) -> LauncherResult<Vec<NativeManifestEntry>> {
    std::fs::create_dir_all(target)?;
    let mut total = 0_u64;
    let mut entries = Vec::new();
    for archive in archives {
        let mut zip = zip::ZipArchive::new(File::open(&archive.path)?)
            .map_err(|e| LauncherError::InvalidMetadata(format!("native ZIP: {e}")))?;
        for i in 0..zip.len() {
            let mut file = zip
                .by_index(i)
                .map_err(|e| LauncherError::InvalidMetadata(e.to_string()))?;
            let name = file.name().to_string();
            if file.is_dir()
                || name.starts_with("META-INF/")
                || archive.exclude.iter().any(|e| name.starts_with(e))
            {
                continue;
            }
            if file.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
                return Err(LauncherError::UnsafePath(name));
            }
            let path = checked_join(target, Path::new(&name))?;
            total = total
                .checked_add(file.size())
                .ok_or_else(|| LauncherError::InvalidMetadata("native 解压体积溢出".into()))?;
            if total > MAX_EXTRACT_BYTES {
                return Err(LauncherError::InvalidMetadata(
                    "native 解压体积超过 512 MiB".into(),
                ));
            }
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut output = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)?;
            let copied = std::io::copy(&mut file, &mut output)?;
            entries.push(NativeManifestEntry {
                path: name,
                size: copied,
            });
        }
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn make_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        for (name, content) in files {
            writer.start_file(*name, options).unwrap();
            writer.write_all(content).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn identical_archives_reuse_short_hash_and_skip_reextraction() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/natives-tests")
            .join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&root).unwrap();
        let jar_path = root.join("lwjgl.jar");
        std::fs::write(
            &jar_path,
            make_zip(&[
                ("lwjgl.dll", b"native-binary-bytes"),
                ("META-INF/MANIFEST.MF", b"ignored"),
                ("excluded/test.dll", b"skip-me"),
            ]),
        )
        .unwrap();

        let archives = vec![NativeArchive {
            path: jar_path.clone(),
            exclude: vec!["excluded/".into()],
        }];
        let fp1 = fingerprint(&archives).unwrap();
        let fp2 = fingerprint(&archives).unwrap();
        assert_eq!(fp1, fp2);
        assert_eq!(short_hash(&fp1).len(), SHORT_HASH_LEN);

        let target = root
            .join(".launcher/natives")
            .join(short_hash(&fp1));
        assert!(!ensure_extracted(&archives, &target, &fp1).unwrap());
        assert!(target.join("lwjgl.dll").is_file());
        assert!(!target.join("excluded/test.dll").exists());
        assert!(manifest_path(&target).unwrap().is_file());

        // Remove source content verification doesn't re-extract when cache is valid.
        assert!(ensure_extracted(&archives, &target, &fp1).unwrap());

        // Corrupt extracted file -> cache invalid -> re-extracted.
        std::fs::write(target.join("lwjgl.dll"), b"tampered").unwrap();
        assert!(!ensure_extracted(&archives, &target, &fp1).unwrap());
        assert_eq!(
            std::fs::read(target.join("lwjgl.dll")).unwrap(),
            b"native-binary-bytes"
        );

        // Changing fingerprint on same target dir forces re-extraction.
        let mut changed_fp = fp1.clone();
        changed_fp.replace_range(0..1, if changed_fp.starts_with('a') { "b" } else { "a" });
        assert!(!is_valid_cache(&target, &changed_fp));
        assert!(!ensure_extracted(&archives, &target, &changed_fp).unwrap());
        assert!(is_valid_cache(&target, &changed_fp));

        // Changing archive content or exclude changes fingerprint.
        let archives_changed_exclude = vec![NativeArchive {
            path: jar_path.clone(),
            exclude: vec![],
        }];
        assert_ne!(fingerprint(&archives_changed_exclude).unwrap(), fp1);

        std::fs::write(&jar_path, make_zip(&[("lwjgl.dll", b"v2")])).unwrap();
        assert_ne!(fingerprint(&archives).unwrap(), fp1);

        let _ = std::fs::remove_dir_all(root);
    }
}
