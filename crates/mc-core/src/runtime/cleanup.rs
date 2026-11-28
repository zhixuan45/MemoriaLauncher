use serde::Deserialize;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

pub const LAUNCHER_MAX_BYTES: u64 = 64 * 1024 * 1024;
const PLAN_EXPIRY_SECONDS: i64 = 1800;

#[derive(Debug, Default, Clone)]
pub struct CleanupProtect<'a> {
    pub active_native: Option<&'a str>,
    pub active_log: Option<&'a str>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CleanupReport {
    pub bytes_before: u64,
    pub bytes_after: u64,
    pub removed_entries: usize,
    pub skipped_errors: usize,
}

#[derive(Debug)]
struct EvictCandidate {
    priority: u8,
    created_at: SystemTime,
    sort_key: String,
    bytes: u64,
    paths: Vec<PathBuf>,
}

pub(crate) fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

pub(crate) fn safe_remove_path(path: &Path) -> std::io::Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if is_link(&meta) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("refusing to remove link {}", path.display()),
        ));
    }
    if meta.is_dir() {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            safe_remove_path(&entry.path())?;
        }
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

fn entry_created_time(meta: &fs::Metadata) -> SystemTime {
    meta.created()
        .or_else(|_| meta.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

fn dir_size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if is_link(&meta) {
        return 0;
    }
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0_u64;
    for entry in entries.flatten() {
        total = total.saturating_add(dir_size(&entry.path()));
    }
    total
}

fn collect_natives(
    natives_dir: &Path,
    protect: &CleanupProtect<'_>,
    total_bytes: &mut u64,
    candidates: &mut Vec<EvictCandidate>,
    report: &mut CleanupReport,
) {
    let Ok(dir_meta) = fs::symlink_metadata(natives_dir) else {
        return;
    };
    if is_link(&dir_meta) || !dir_meta.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(natives_dir) else {
        return;
    };

    struct NativeGroup {
        dir_path: Option<PathBuf>,
        dir_bytes: u64,
        dir_time: Option<SystemTime>,
        manifest_path: Option<PathBuf>,
        manifest_bytes: u64,
        manifest_time: Option<SystemTime>,
    }

    let mut groups: std::collections::BTreeMap<String, NativeGroup> =
        std::collections::BTreeMap::new();

    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_link(&meta) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(".tmp-") {
            match safe_remove_path(&path) {
                Ok(()) => report.removed_entries += 1,
                Err(error) => {
                    tracing::warn!(path = %path.display(), %error, "清理残留 native 临时文件失败");
                    report.skipped_errors += 1;
                    *total_bytes = total_bytes.saturating_add(dir_size(&path));
                }
            }
            continue;
        }
        if meta.is_dir() {
            let bytes = dir_size(&path);
            *total_bytes = total_bytes.saturating_add(bytes);
            let group = groups.entry(name).or_insert(NativeGroup {
                dir_path: None,
                dir_bytes: 0,
                dir_time: None,
                manifest_path: None,
                manifest_bytes: 0,
                manifest_time: None,
            });
            group.dir_path = Some(path);
            group.dir_bytes = bytes;
            group.dir_time = Some(entry_created_time(&meta));
        } else if meta.is_file() {
            let bytes = meta.len();
            *total_bytes = total_bytes.saturating_add(bytes);
            if let Some(stem) = name.strip_suffix(".json") {
                let group = groups.entry(stem.to_string()).or_insert(NativeGroup {
                    dir_path: None,
                    dir_bytes: 0,
                    dir_time: None,
                    manifest_path: None,
                    manifest_bytes: 0,
                    manifest_time: None,
                });
                group.manifest_path = Some(path);
                group.manifest_bytes = bytes;
                group.manifest_time = Some(entry_created_time(&meta));
            }
        }
    }

    for (name, group) in groups {
        if protect.active_native == Some(name.as_str()) {
            continue;
        }
        match (group.dir_path, group.manifest_path) {
            (Some(dir_path), Some(manifest_path)) => {
                let created_at = match (group.dir_time, group.manifest_time) {
                    (Some(a), Some(b)) => a.min(b),
                    (Some(a), None) | (None, Some(a)) => a,
                    (None, None) => SystemTime::UNIX_EPOCH,
                };
                candidates.push(EvictCandidate {
                    priority: 1,
                    created_at,
                    sort_key: format!("natives/{name}"),
                    bytes: group.dir_bytes.saturating_add(group.manifest_bytes),
                    // Remove manifest first so a partial failure never leaves a valid-looking cache.
                    paths: vec![manifest_path, dir_path],
                });
            }
            (Some(dir_path), None) => {
                candidates.push(EvictCandidate {
                    priority: 0,
                    created_at: group.dir_time.unwrap_or(SystemTime::UNIX_EPOCH),
                    sort_key: format!("natives/{name}"),
                    bytes: group.dir_bytes,
                    paths: vec![dir_path],
                });
            }
            (None, Some(manifest_path)) => {
                candidates.push(EvictCandidate {
                    priority: 0,
                    created_at: group.manifest_time.unwrap_or(SystemTime::UNIX_EPOCH),
                    sort_key: format!("natives/{name}.json"),
                    bytes: group.manifest_bytes,
                    paths: vec![manifest_path],
                });
            }
            (None, None) => {}
        }
    }
}

fn collect_logs(
    logs_dir: &Path,
    protect: &CleanupProtect<'_>,
    total_bytes: &mut u64,
    candidates: &mut Vec<EvictCandidate>,
) {
    let Ok(dir_meta) = fs::symlink_metadata(logs_dir) else {
        return;
    };
    if is_link(&dir_meta) || !dir_meta.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(logs_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_link(&meta) {
            continue;
        }
        let bytes = if meta.is_dir() {
            dir_size(&path)
        } else if meta.is_file() {
            meta.len()
        } else {
            continue;
        };
        *total_bytes = total_bytes.saturating_add(bytes);
        if !meta.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if protect.active_log == Some(name.as_str()) {
            continue;
        }
        candidates.push(EvictCandidate {
            priority: 1,
            created_at: entry_created_time(&meta),
            sort_key: format!("logs/{name}"),
            bytes,
            paths: vec![path],
        });
    }
}

fn is_plan_finalized(game_directory: &Path, plan_dir: &Path, plan_id: &str, dir_meta: &fs::Metadata) -> bool {
    if plan_dir.join("applied.json").exists() || plan_dir.join("cancelled.json").exists() {
        return true;
    }
    if crate::service::file_transaction::committed(game_directory, plan_id).unwrap_or(false)
        || crate::service::file_transaction::rolled_back(game_directory, plan_id).unwrap_or(false)
    {
        return true;
    }
    if plan_dir.join("applying.json").exists() {
        return false;
    }
    #[derive(Deserialize)]
    struct MinimalPlan {
        created: i64,
    }
    let plan_file = plan_dir.join("plan.json");
    if let Ok(meta) = fs::symlink_metadata(&plan_file) {
        if !is_link(&meta) && meta.is_file() && meta.len() <= 1024 * 1024 {
            if let Ok(bytes) = fs::read(&plan_file) {
                if let Ok(parsed) = serde_json::from_slice::<MinimalPlan>(&bytes) {
                    return chrono::Utc::now()
                        .timestamp()
                        .checked_sub(parsed.created)
                        .is_some_and(|age| age > PLAN_EXPIRY_SECONDS);
                }
            }
        }
    }
    dir_meta
        .modified()
        .ok()
        .and_then(|m| m.elapsed().ok())
        .is_some_and(|age| age.as_secs() > PLAN_EXPIRY_SECONDS as u64)
}

fn collect_mcp(
    game_directory: &Path,
    mcp_dir: &Path,
    total_bytes: &mut u64,
    candidates: &mut Vec<EvictCandidate>,
) {
    let Ok(mcp_meta) = fs::symlink_metadata(mcp_dir) else {
        return;
    };
    if is_link(&mcp_meta) || !mcp_meta.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(mcp_dir) else {
        return;
    };

    let mut protected_plans = HashSet::new();
    let mut has_plans = false;
    let mut has_backups = false;

    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_link(&meta) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == "plans" && meta.is_dir() {
            has_plans = true;
        } else if name == "backups" && meta.is_dir() {
            has_backups = true;
        } else {
            *total_bytes = total_bytes.saturating_add(dir_size(&path));
        }
    }

    if has_plans {
        let plans_dir = mcp_dir.join("plans");
        if let Ok(entries) = fs::read_dir(&plans_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if is_link(&meta) {
                    continue;
                }
                let bytes = dir_size(&path);
                *total_bytes = total_bytes.saturating_add(bytes);
                if !meta.is_dir() {
                    continue;
                }
                let id = entry.file_name().to_string_lossy().into_owned();
                if is_plan_finalized(game_directory, &path, &id, &meta) {
                    candidates.push(EvictCandidate {
                        priority: 1,
                        created_at: entry_created_time(&meta),
                        sort_key: format!("mcp/plans/{id}"),
                        bytes,
                        paths: vec![path],
                    });
                } else {
                    protected_plans.insert(id);
                }
            }
        }
    }

    if has_backups {
        let backups_dir = mcp_dir.join("backups");
        if let Ok(entries) = fs::read_dir(&backups_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if is_link(&meta) {
                    continue;
                }
                let bytes = dir_size(&path);
                *total_bytes = total_bytes.saturating_add(bytes);
                if !meta.is_dir() {
                    continue;
                }
                let id = entry.file_name().to_string_lossy().into_owned();
                if protected_plans.contains(&id) {
                    continue;
                }
                candidates.push(EvictCandidate {
                    priority: 1,
                    created_at: entry_created_time(&meta),
                    sort_key: format!("mcp/backups/{id}"),
                    bytes,
                    paths: vec![path],
                });
            }
        }
    }
}

pub(crate) fn sweep_launcher_dir(
    game_directory: &Path,
    protect: &CleanupProtect<'_>,
) -> CleanupReport {
    sweep_launcher_dir_with_limit(game_directory, protect, LAUNCHER_MAX_BYTES)
}

pub(crate) fn sweep_launcher_dir_with_limit(
    game_directory: &Path,
    protect: &CleanupProtect<'_>,
    max_bytes: u64,
) -> CleanupReport {
    let mut report = CleanupReport::default();
    let Ok(game_meta) = fs::symlink_metadata(game_directory) else {
        return report;
    };
    if is_link(&game_meta) || !game_meta.is_dir() {
        return report;
    }

    let launcher_dir = game_directory.join(".launcher");
    let Ok(launcher_meta) = fs::symlink_metadata(&launcher_dir) else {
        return report;
    };
    if is_link(&launcher_meta) || !launcher_meta.is_dir() {
        return report;
    }

    let Ok(entries) = fs::read_dir(&launcher_dir) else {
        return report;
    };

    let mut total_bytes = 0_u64;
    let mut candidates = Vec::new();

    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_link(&meta) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == "natives" && meta.is_dir() {
            collect_natives(&path, protect, &mut total_bytes, &mut candidates, &mut report);
        } else if name == "logs" && meta.is_dir() {
            collect_logs(&path, protect, &mut total_bytes, &mut candidates);
        } else if name == "mcp" && meta.is_dir() {
            collect_mcp(game_directory, &path, &mut total_bytes, &mut candidates);
        } else {
            // Protected files such as mod-list.json count toward total_bytes without eviction.
            total_bytes = total_bytes.saturating_add(dir_size(&path));
        }
    }

    report.bytes_before = total_bytes;
    if total_bytes > max_bytes {
        candidates.sort_by(|a, b| {
            a.priority
                .cmp(&b.priority)
                .then(a.created_at.cmp(&b.created_at))
                .then(a.sort_key.cmp(&b.sort_key))
        });

        for candidate in candidates {
            if total_bytes <= max_bytes {
                break;
            }
            let mut failed = false;
            let mut remaining = 0_u64;
            for path in &candidate.paths {
                if let Err(error) = safe_remove_path(path) {
                    tracing::warn!(path = %path.display(), %error, "淘汰 .launcher 缓存项失败，跳过");
                    failed = true;
                    report.skipped_errors += 1;
                    remaining = remaining.saturating_add(dir_size(path));
                }
            }
            let freed = candidate.bytes.saturating_sub(remaining);
            total_bytes = total_bytes.saturating_sub(freed);
            if !failed || freed > 0 {
                report.removed_entries += 1;
            }
        }
    }

    report.bytes_after = total_bytes;
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn make_instance() -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/cleanup-tests")
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(dir.join(".launcher/natives")).unwrap();
        fs::create_dir_all(dir.join(".launcher/logs")).unwrap();
        fs::create_dir_all(dir.join(".launcher/mcp/plans")).unwrap();
        fs::create_dir_all(dir.join(".launcher/mcp/backups")).unwrap();
        dir
    }

    #[test]
    fn default_limit_is_64_mib() {
        assert_eq!(LAUNCHER_MAX_BYTES, 64 * 1024 * 1024);
    }

    #[test]
    fn sweeps_tmp_under_limit_and_evicts_oldest_over_limit_respecting_protections() {
        let dir = make_instance();
        let launcher = dir.join(".launcher");

        // Protected permanent files
        fs::write(launcher.join("mod-list.json"), vec![b'm'; 100]).unwrap();
        fs::write(launcher.join("mcp/item-registry.json"), vec![b'r'; 100]).unwrap();

        // Crash leftover temp dir should be deleted even when below limit
        fs::create_dir_all(launcher.join("natives/.tmp-crash")).unwrap();
        fs::write(launcher.join("natives/.tmp-crash/a.dll"), vec![1; 50]).unwrap();

        // Legacy native without manifest (priority 0)
        fs::create_dir_all(launcher.join("natives/legacy-uuid")).unwrap();
        fs::write(launcher.join("natives/legacy-uuid/old.dll"), vec![2; 400]).unwrap();
        std::thread::sleep(Duration::from_millis(35));

        // Oldest log (priority 1)
        fs::write(launcher.join("logs/oldest.log"), vec![b'a'; 500]).unwrap();
        std::thread::sleep(Duration::from_millis(35));

        // Active native (protected even though older than newer logs)
        fs::create_dir_all(launcher.join("natives/activehash")).unwrap();
        fs::write(launcher.join("natives/activehash/n.dll"), vec![3; 500]).unwrap();
        fs::write(launcher.join("natives/activehash.json"), b"{}").unwrap();
        std::thread::sleep(Duration::from_millis(35));

        // Applied MCP plan & backup (evictable)
        let applied_id = uuid::Uuid::new_v4().to_string();
        fs::create_dir_all(launcher.join(format!("mcp/plans/{applied_id}"))).unwrap();
        fs::write(
            launcher.join(format!("mcp/plans/{applied_id}/applied.json")),
            vec![b'p'; 400],
        )
        .unwrap();
        fs::create_dir_all(launcher.join(format!("mcp/backups/{applied_id}"))).unwrap();
        fs::write(
            launcher.join(format!("mcp/backups/{applied_id}/old.json")),
            vec![b'b'; 400],
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(35));

        // Pending MCP plan & applying backup (protected)
        let pending_id = uuid::Uuid::new_v4().to_string();
        fs::create_dir_all(launcher.join(format!("mcp/plans/{pending_id}"))).unwrap();
        fs::write(
            launcher.join(format!("mcp/plans/{pending_id}/plan.json")),
            serde_json::json!({"created": chrono::Utc::now().timestamp()})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        fs::create_dir_all(launcher.join(format!("mcp/backups/{pending_id}"))).unwrap();
        fs::write(
            launcher.join(format!("mcp/backups/{pending_id}/keep.json")),
            vec![b'k'; 400],
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(35));

        // Newer log & active log
        fs::write(launcher.join("logs/newer.log"), vec![b'n'; 500]).unwrap();
        fs::write(launcher.join("logs/active.log"), vec![b'x'; 500]).unwrap();

        let protect = CleanupProtect {
            active_native: Some("activehash"),
            active_log: Some("active.log"),
        };

        // First run with generous limit: only .tmp-crash is removed
        let under = sweep_launcher_dir_with_limit(&dir, &protect, 100_000);
        assert!(!launcher.join("natives/.tmp-crash").exists());
        assert_eq!(under.removed_entries, 1);
        assert_eq!(under.bytes_before, under.bytes_after);

        // Now run with tight limit (2200 bytes) to trigger FIFO eviction
        let over = sweep_launcher_dir_with_limit(&dir, &protect, 2200);
        assert!(over.bytes_after <= 2200);
        assert!(!launcher.join("natives/legacy-uuid").exists());
        assert!(!launcher.join("logs/oldest.log").exists());
        // Protected entries MUST remain
        assert!(launcher.join("mod-list.json").is_file());
        assert!(launcher.join("mcp/item-registry.json").is_file());
        assert!(launcher.join("natives/activehash/n.dll").is_file());
        assert!(launcher.join("natives/activehash.json").is_file());
        assert!(launcher.join("logs/active.log").is_file());
        assert!(launcher.join(format!("mcp/plans/{pending_id}/plan.json")).is_file());
        assert!(launcher.join(format!("mcp/backups/{pending_id}/keep.json")).is_file());
        assert!(launcher.join("logs/newer.log").is_file());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn refuses_symlinked_launcher_directory() {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/cleanup-symlink-tests")
            .join(uuid::Uuid::new_v4().to_string());
        let dir = base.join("instance");
        let outside = base.join("outside");
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(outside.join("logs")).unwrap();
        fs::write(outside.join("logs/keep.log"), vec![b'z'; 1024]).unwrap();

        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_dir(&outside, dir.join(".launcher"));
        #[cfg(not(windows))]
        let linked = std::os::unix::fs::symlink(&outside, dir.join(".launcher"));

        if linked.is_ok() {
            let report = sweep_launcher_dir_with_limit(&dir, &CleanupProtect::default(), 0);
            assert_eq!(report, CleanupReport::default());
            assert!(outside.join("logs/keep.log").is_file());
        }

        let _ = fs::remove_dir_all(base);
    }
}
