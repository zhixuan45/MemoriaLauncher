//! Chunk merge (with arbitrary coordinate translation), chunk deletion/reset, and backup recovery.

use super::anvil::{
    chunk_to_region, decode_chunk_nbt, encode_chunk_nbt, external_chunk_filename, parse_mcc_filename,
    read_region_chunks, read_single_chunk, region_filename, write_bytes_atomic, write_region_atomic,
    RawChunkPayload,
};
use super::metadata::{dimension_root, is_world_locked, update_level_dat_seed};
use super::nbt::NbtValue;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictPolicy {
    Overwrite,
    FillEmptyOnly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputMode {
    NewWorldCopy { new_folder_name: String },
    InPlaceWithBackup,
}

#[derive(Debug, Clone)]
pub struct MergeRequest {
    pub source_world: PathBuf,
    pub target_world: PathBuf,
    pub dimension_rel: PathBuf,
    pub chunks: Vec<(i32, i32)>,
    pub offset: (i32, i32),
    pub include_entities: bool,
    pub include_poi: bool,
    pub clear_edge_light: bool,
    pub conflict: ConflictPolicy,
    pub output: OutputMode,
}

#[derive(Debug, Clone)]
pub struct DeleteRequest {
    pub target_world: PathBuf,
    pub dimension_rel: PathBuf,
    pub chunks: Vec<(i32, i32)>,
    pub include_entities: bool,
    pub include_poi: bool,
    pub override_seed: Option<i64>,
    pub output: OutputMode,
}

#[derive(Debug, Clone)]
pub struct OperationReport {
    pub output_world: PathBuf,
    pub backup_dir: Option<PathBuf>,
    pub affected_chunks: usize,
    pub skipped_chunks: usize,
    pub affected_regions: usize,
    pub summary: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct BackupManifest {
    version: u32,
    target_world: PathBuf,
    created_epoch_ms: u128,
    restored_files: Vec<BackupFileEntry>,
    created_files: Vec<PathBuf>,
}

#[derive(Debug, Serialize, Deserialize)]
struct BackupFileEntry {
    relative: PathBuf,
    backup_name: String,
}

struct BufferedSourceChunk {
    src_coords: (i32, i32),
    dst_coords: (i32, i32),
    payload: RawChunkPayload,
}

pub fn execute_merge(req: MergeRequest) -> Result<OperationReport, String> {
    if req.chunks.is_empty() {
        return Err("请先选择至少一个区块。".into());
    }
    if !req.source_world.is_dir() {
        return Err(format!("源存档不存在：{}", req.source_world.display()));
    }
    if !req.target_world.is_dir() {
        return Err(format!("目标存档不存在：{}", req.target_world.display()));
    }
    if is_world_locked(&req.source_world) {
        return Err("源存档当前正在被游戏占用（session.lock 已锁定），请先关闭游戏。".into());
    }
    if is_world_locked(&req.target_world) {
        return Err("目标存档当前正在被游戏占用（session.lock 已锁定），请先关闭游戏。".into());
    }

    let selected_set: HashSet<(i32, i32)> = req.chunks.iter().copied().collect();
    let (dx, dz) = req.offset;

    // 1. Buffer all selected source chunks in memory BEFORE mutating target (supports source == target).
    let src_dim = dimension_root(&req.source_world, &req.dimension_rel);
    let mut subdirs = vec!["region"];
    if req.include_entities {
        subdirs.push("entities");
    }
    if req.include_poi {
        subdirs.push("poi");
    }

    let mut buffered: HashMap<&'static str, Vec<BufferedSourceChunk>> = HashMap::new();
    for subdir in &subdirs {
        let dir = src_dim.join(subdir);
        let mut by_region: BTreeMap<(i32, i32), Vec<(i32, i32)>> = BTreeMap::new();
        for &(cx, cz) in &selected_set {
            by_region
                .entry(chunk_to_region(cx, cz))
                .or_default()
                .push((cx, cz));
        }
        let mut list = Vec::new();
        for ((rx, rz), coords_list) in by_region {
            let mca = dir.join(region_filename(rx, rz));
            if !mca.is_file() {
                continue;
            }
            for (cx, cz) in coords_list {
                if let Some(payload) = read_single_chunk(&mca, cx, cz)? {
                    list.push(BufferedSourceChunk {
                        src_coords: (cx, cz),
                        dst_coords: (cx + dx, cz + dz),
                        payload,
                    });
                }
            }
        }
        buffered.insert(*subdir, list);
    }

    if buffered
        .get("region")
        .is_none_or(|items| items.is_empty())
    {
        return Err("所选区域在源存档中没有任何已生成的地形区块。".into());
    }

    // 2. Prepare output world & optional backup.
    let (out_world, mut backup) = prepare_output_world(&req.target_world, &req.output)?;
    let out_dim = dimension_root(&out_world, &req.dimension_rel);

    let mut affected_chunks = 0usize;
    let mut skipped_chunks = 0usize;
    let mut touched_regions: HashSet<(&'static str, (i32, i32))> = HashSet::new();

    for subdir in &subdirs {
        let Some(items) = buffered.get(subdir) else {
            continue;
        };
        if items.is_empty() {
            continue;
        }
        let target_dir = out_dim.join(subdir);
        let mut grouped: BTreeMap<(i32, i32), Vec<&BufferedSourceChunk>> = BTreeMap::new();
        for item in items {
            grouped
                .entry(chunk_to_region(item.dst_coords.0, item.dst_coords.1))
                .or_default()
                .push(item);
        }

        for ((rx, rz), region_items) in grouped {
            let mca_path = target_dir.join(region_filename(rx, rz));
            let mut existing = if mca_path.is_file() {
                read_region_chunks(&mca_path)?
            } else {
                HashMap::new()
            };

            let mut changed = false;
            let mut incoming = Vec::new();
            for item in region_items {
                if req.conflict == ConflictPolicy::FillEmptyOnly
                    && existing.contains_key(&item.dst_coords)
                {
                    if *subdir == "region" {
                        skipped_chunks += 1;
                    }
                    continue;
                }
                let is_edge = req.clear_edge_light && is_selection_edge(item.src_coords, &selected_set);
                let mut payload = if dx == 0 && dz == 0 && !(*subdir == "region" && is_edge) {
                    item.payload.clone()
                } else {
                    let (root_name, mut nbt) = decode_chunk_nbt(&item.payload)?;
                    match *subdir {
                        "region" => translate_region_chunk_nbt(&mut nbt, dx, dz, is_edge),
                        "entities" => translate_entities_chunk_nbt(&mut nbt, dx, dz),
                        "poi" => translate_poi_chunk_nbt(&mut nbt, dx, dz),
                        _ => {}
                    }
                    encode_chunk_nbt(&root_name, &nbt, item.payload.timestamp)?
                };
                payload.timestamp = item.payload.timestamp;
                incoming.push((item.dst_coords, payload));
                changed = true;
            }

            if !changed {
                continue;
            }

            if let Some(bk) = backup.as_mut() {
                bk.snapshot_region(&out_world, &target_dir, rx, rz)?;
            }

            for (coords, payload) in incoming {
                existing.insert(coords, payload);
                if *subdir == "region" {
                    affected_chunks += 1;
                }
            }

            let written = write_region_atomic(&target_dir, rx, rz, &existing)?;
            if let Some(bk) = backup.as_mut() {
                for path in written {
                    bk.record_possible_new_file(&out_world, &path);
                }
            }
            touched_regions.insert((*subdir, (rx, rz)));
        }
    }

    let backup_dir = match backup {
        Some(bk) => Some(bk.finalize()?),
        None => None,
    };

    let region_count = touched_regions
        .iter()
        .filter(|(s, _)| *s == "region")
        .count();
    let summary = if dx == 0 && dz == 0 {
        format!(
            "已合并 {affected_chunks} 个区块（跳过 {skipped_chunks} 个），涉及 {region_count} 个区域文件。"
        )
    } else {
        format!(
            "已合并并平移 ({dx:+}, {dz:+}) 共 {affected_chunks} 个区块（跳过 {skipped_chunks} 个），涉及 {region_count} 个区域文件。"
        )
    };

    Ok(OperationReport {
        output_world: out_world,
        backup_dir,
        affected_chunks,
        skipped_chunks,
        affected_regions: region_count,
        summary,
    })
}

pub fn execute_delete(req: DeleteRequest) -> Result<OperationReport, String> {
    if req.chunks.is_empty() {
        return Err("请先选择至少一个要删除的区块。".into());
    }
    if !req.target_world.is_dir() {
        return Err(format!("目标存档不存在：{}", req.target_world.display()));
    }
    if is_world_locked(&req.target_world) {
        return Err("目标存档当前正在被游戏占用（session.lock 已锁定），请先关闭游戏。".into());
    }

    let selected_set: HashSet<(i32, i32)> = req.chunks.iter().copied().collect();
    let (out_world, mut backup) = prepare_output_world(&req.target_world, &req.output)?;
    let out_dim = dimension_root(&out_world, &req.dimension_rel);

    let mut subdirs = vec!["region"];
    if req.include_entities {
        subdirs.push("entities");
    }
    if req.include_poi {
        subdirs.push("poi");
    }

    let mut by_region: BTreeMap<(i32, i32), Vec<(i32, i32)>> = BTreeMap::new();
    for &(cx, cz) in &selected_set {
        by_region
            .entry(chunk_to_region(cx, cz))
            .or_default()
            .push((cx, cz));
    }

    let mut affected_chunks = 0usize;
    let mut touched_regions: HashSet<(i32, i32)> = HashSet::new();

    for subdir in subdirs {
        let dir = out_dim.join(subdir);
        if !dir.is_dir() {
            continue;
        }
        for ((rx, rz), coords_list) in &by_region {
            let mca_path = dir.join(region_filename(*rx, *rz));
            if !mca_path.is_file() {
                continue;
            }
            let mut existing = read_region_chunks(&mca_path)?;
            let mut removed_here = 0usize;
            for coords in coords_list {
                if existing.remove(coords).is_some() {
                    removed_here += 1;
                }
            }
            if removed_here == 0 {
                continue;
            }
            if let Some(bk) = backup.as_mut() {
                bk.snapshot_region(&out_world, &dir, *rx, *rz)?;
            }
            let written = write_region_atomic(&dir, *rx, *rz, &existing)?;
            if let Some(bk) = backup.as_mut() {
                for path in written {
                    bk.record_possible_new_file(&out_world, &path);
                }
            }
            if subdir == "region" {
                affected_chunks += removed_here;
                touched_regions.insert((*rx, *rz));
            }
        }
    }

    if let Some(seed) = req.override_seed {
        if let Some(bk) = backup.as_mut() {
            bk.snapshot_file(&out_world, Path::new("level.dat"))?;
        }
        update_level_dat_seed(&out_world, Some(seed), None)?;
    }

    let backup_dir = match backup {
        Some(bk) => Some(bk.finalize()?),
        None => None,
    };

    let seed_msg = req
        .override_seed
        .map(|s| format!("，并已将存档种子更新为 {s}"))
        .unwrap_or_default();
    let summary = format!(
        "已清空 {affected_chunks} 个区块（涉及 {} 个区域文件）{seed_msg}；游戏重新加载这些区块时将按当前种子重新生成。",
        touched_regions.len()
    );

    Ok(OperationReport {
        output_world: out_world,
        backup_dir,
        affected_chunks,
        skipped_chunks: 0,
        affected_regions: touched_regions.len(),
        summary,
    })
}

pub fn restore_backup(backup_dir: &Path) -> Result<String, String> {
    let manifest_path = backup_dir.join("manifest.json");
    let bytes = fs::read(&manifest_path)
        .map_err(|e| format!("读取备份清单 {} 失败：{e}", manifest_path.display()))?;
    let manifest: BackupManifest =
        serde_json::from_slice(&bytes).map_err(|e| format!("解析备份清单失败：{e}"))?;
    if is_world_locked(&manifest.target_world) {
        return Err("目标存档当前正在被游戏占用，请关闭游戏后再恢复备份。".into());
    }

    for created in &manifest.created_files {
        let target = manifest.target_world.join(created);
        if target.exists() {
            let _ = fs::remove_file(&target);
        }
    }
    let mut restored_count = 0usize;
    for entry in &manifest.restored_files {
        let src = backup_dir.join(&entry.backup_name);
        let dst = manifest.target_world.join(&entry.relative);
        let data = fs::read(&src).map_err(|e| format!("读取备份文件失败：{e}"))?;
        write_bytes_atomic(&dst, &data)?;
        restored_count += 1;
    }

    Ok(format!(
        "已成功恢复 {restored_count} 个备份文件至 {}。",
        manifest.target_world.display()
    ))
}

fn is_selection_edge(coords: (i32, i32), selected: &HashSet<(i32, i32)>) -> bool {
    let (cx, cz) = coords;
    ![
        (cx - 1, cz),
        (cx + 1, cz),
        (cx, cz - 1),
        (cx, cz + 1),
    ]
    .into_iter()
    .all(|n| selected.contains(&n))
}

fn prepare_output_world(
    target_world: &Path,
    output: &OutputMode,
) -> Result<(PathBuf, Option<BackupRecorder>), String> {
    match output {
        OutputMode::NewWorldCopy { new_folder_name } => {
            let name = new_folder_name.trim();
            validate_folder_name(name)?;
            let parent = target_world
                .parent()
                .ok_or_else(|| "无法确定目标存档所在父目录".to_owned())?;
            let dst = parent.join(name);
            if dst.exists() {
                return Err(format!("输出存档目录已存在：{}", dst.display()));
            }
            copy_dir_recursive(target_world, &dst)?;
            if dst.join("level.dat").is_file() {
                let _ = update_level_dat_seed(&dst, None, Some(name));
            }
            Ok((dst, None))
        }
        OutputMode::InPlaceWithBackup => {
            let recorder = BackupRecorder::new(target_world)?;
            Ok((target_world.to_path_buf(), Some(recorder)))
        }
    }
}

fn validate_folder_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 120
        || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || name == "."
        || name == ".."
    {
        return Err("新存档名称无效或包含非法字符。".into());
    }
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("创建副本目录失败：{e}"))?;
    let entries = fs::read_dir(src).map_err(|e| format!("读取目标存档失败：{e}"))?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == "session.lock" || name_str == ".memoria-chunk-backups" {
            continue;
        }
        let from = entry.path();
        let to = dst.join(&name);
        let meta = fs::symlink_metadata(&from).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else if meta.is_file() {
            fs::copy(&from, &to).map_err(|e| format!("复制 {} 失败：{e}", from.display()))?;
        }
    }
    Ok(())
}

struct BackupRecorder {
    target_world: PathBuf,
    backup_dir: PathBuf,
    epoch_ms: u128,
    seen_rel: HashSet<PathBuf>,
    restored_files: Vec<BackupFileEntry>,
    created_files: Vec<PathBuf>,
}

impl BackupRecorder {
    fn new(target_world: &Path) -> Result<Self, String> {
        let epoch_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let dir = target_world
            .join(".memoria-chunk-backups")
            .join(format!("backup-{epoch_ms}"));
        fs::create_dir_all(&dir).map_err(|e| format!("创建备份目录失败：{e}"))?;
        Ok(Self {
            target_world: target_world.to_path_buf(),
            backup_dir: dir,
            epoch_ms,
            seen_rel: HashSet::new(),
            restored_files: Vec::new(),
            created_files: Vec::new(),
        })
    }

    fn snapshot_file(&mut self, world_root: &Path, rel: &Path) -> Result<(), String> {
        if !self.seen_rel.insert(rel.to_path_buf()) {
            return Ok(());
        }
        let full = world_root.join(rel);
        if full.is_file() {
            let backup_name = format!("f_{:04}.bak", self.restored_files.len());
            fs::copy(&full, self.backup_dir.join(&backup_name))
                .map_err(|e| format!("备份文件 {} 失败：{e}", full.display()))?;
            self.restored_files.push(BackupFileEntry {
                relative: rel.to_path_buf(),
                backup_name,
            });
        } else {
            self.created_files.push(rel.to_path_buf());
        }
        Ok(())
    }

    fn snapshot_region(
        &mut self,
        world_root: &Path,
        region_dir: &Path,
        rx: i32,
        rz: i32,
    ) -> Result<(), String> {
        let mca = region_dir.join(region_filename(rx, rz));
        if let Ok(rel) = mca.strip_prefix(world_root) {
            self.snapshot_file(world_root, rel)?;
        }
        let min_cx = rx * 32;
        let min_cz = rz * 32;
        if region_dir.is_dir() {
            if let Ok(entries) = fs::read_dir(region_dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
                        if let Some((cx, cz)) = parse_mcc_filename(name) {
                            if cx >= min_cx && cx < min_cx + 32 && cz >= min_cz && cz < min_cz + 32
                            {
                                let mcc = region_dir.join(external_chunk_filename(cx, cz));
                                if let Ok(rel) = mcc.strip_prefix(world_root) {
                                    self.snapshot_file(world_root, rel)?;
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn record_possible_new_file(&mut self, world_root: &Path, abs_path: &Path) {
        if let Ok(rel) = abs_path.strip_prefix(world_root) {
            if self.seen_rel.insert(rel.to_path_buf()) {
                self.created_files.push(rel.to_path_buf());
            }
        }
    }

    fn finalize(self) -> Result<PathBuf, String> {
        let manifest = BackupManifest {
            version: 1,
            target_world: self.target_world,
            created_epoch_ms: self.epoch_ms,
            restored_files: self.restored_files,
            created_files: self.created_files,
        };
        let bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
        write_bytes_atomic(&self.backup_dir.join("manifest.json"), &bytes)?;
        Ok(self.backup_dir)
    }
}

/// Translates coordinates inside a `region/*.mca` chunk NBT compound (`1.18+` root or `1.17-` Level).
pub fn translate_region_chunk_nbt(root: &mut NbtValue, dx: i32, dz: i32, clear_light: bool) {
    let bx = dx * 16;
    let bz = dz * 16;

    // 1.17 and earlier wrap chunk fields inside `Level`; 1.18+ places them at root.
    if root.get("Level").is_some() {
        if let Some(level) = root.get_mut("Level") {
            translate_chunk_body(level, dx, dz, bx, bz, clear_light);
        }
    } else {
        translate_chunk_body(root, dx, dz, bx, bz, clear_light);
    }
}

fn translate_chunk_body(
    body: &mut NbtValue,
    dx: i32,
    dz: i32,
    bx: i32,
    bz: i32,
    clear_light: bool,
) {
    if dx != 0 || dz != 0 {
        shift_int_field(body, "xPos", dx);
        shift_int_field(body, "zPos", dz);

        for list_key in ["block_entities", "TileEntities"] {
            if let Some(items) = body.get_mut(list_key).and_then(|v| v.as_list_mut()) {
                for be in items {
                    shift_int_field(be, "x", bx);
                    shift_int_field(be, "z", bz);
                }
            }
        }

        for list_key in ["block_ticks", "fluid_ticks", "TileTicks", "LiquidTicks"] {
            if let Some(items) = body.get_mut(list_key).and_then(|v| v.as_list_mut()) {
                for tick in items {
                    shift_int_field(tick, "x", bx);
                    shift_int_field(tick, "z", bz);
                }
            }
        }

        // Legacy pre-1.17 entities embedded inside region chunk
        if let Some(entities) = body.get_mut("Entities").and_then(|v| v.as_list_mut()) {
            for entity in entities {
                translate_entity_nbt(entity, bx, bz);
            }
        }

        for struct_key in ["structures", "Structures"] {
            if let Some(structures) = body.get_mut(struct_key) {
                for starts_key in ["starts", "Starts"] {
                    if let Some(NbtValue::Compound(entries)) = structures.get_mut(starts_key) {
                        for (_, start_val) in entries.iter_mut() {
                            shift_int_field(start_val, "ChunkX", dx);
                            shift_int_field(start_val, "ChunkZ", dz);
                            shift_bb_field(start_val, "BB", bx, bz);
                            if let Some(children) =
                                start_val.get_mut("Children").and_then(|v| v.as_list_mut())
                            {
                                for child in children {
                                    shift_bb_field(child, "BB", bx, bz);
                                }
                            }
                        }
                    }
                }
                for refs_key in ["References", "references"] {
                    if let Some(NbtValue::Compound(entries)) = structures.get_mut(refs_key) {
                        for (_, ref_val) in entries.iter_mut() {
                            if let NbtValue::LongArray(packed) = ref_val {
                                for v in packed.iter_mut() {
                                    let cx = (*v as i32) + dx;
                                    let cz = ((*v >> 32) as i32) + dz;
                                    *v = ((cx as u32 as i64) & 0xFFFF_FFFF)
                                        | ((cz as u32 as i64) << 32);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if clear_light || dx != 0 || dz != 0 {
        if body.get("isLightOn").is_some() {
            body.set("isLightOn", NbtValue::Byte(0));
        }
        if body.get("LightPopulated").is_some() {
            body.set("LightPopulated", NbtValue::Byte(0));
        }
    }
}

pub fn translate_entities_chunk_nbt(root: &mut NbtValue, dx: i32, dz: i32) {
    if dx == 0 && dz == 0 {
        return;
    }
    if let Some(NbtValue::IntArray(pos)) = root.get_mut("Position") {
        if pos.len() >= 2 {
            pos[0] += dx;
            pos[1] += dz;
        }
    }
    let bx = dx * 16;
    let bz = dz * 16;
    if let Some(entities) = root.get_mut("Entities").and_then(|v| v.as_list_mut()) {
        for entity in entities {
            translate_entity_nbt(entity, bx, bz);
        }
    }
}

fn translate_entity_nbt(entity: &mut NbtValue, bx: i32, bz: i32) {
    if let Some(pos) = entity.get_mut("Pos").and_then(|v| v.as_list_mut()) {
        if pos.len() >= 3 {
            if let NbtValue::Double(x) = &mut pos[0] {
                *x += bx as f64;
            }
            if let NbtValue::Double(z) = &mut pos[2] {
                *z += bz as f64;
            }
        }
    }
    shift_int_field(entity, "TileX", bx);
    shift_int_field(entity, "TileZ", bz);
    shift_int_field(entity, "BoundX", bx);
    shift_int_field(entity, "BoundZ", bz);
    shift_int_field(entity, "SleepingX", bx);
    shift_int_field(entity, "SleepingZ", bz);
    shift_int_field(entity, "APX", bx);
    shift_int_field(entity, "APZ", bz);
    shift_int_array_xz(entity, "block_pos", bx, bz);
    shift_int_array_xz(entity, "HomePos", bx, bz);
    shift_int_array_xz(entity, "attached_block_pos", bx, bz);

    for nested in ["PatrolTarget", "Leash"] {
        if let Some(sub) = entity.get_mut(nested) {
            shift_int_field(sub, "X", bx);
            shift_int_field(sub, "Z", bz);
        }
    }
    if let Some(passengers) = entity.get_mut("Passengers").and_then(|v| v.as_list_mut()) {
        for p in passengers {
            translate_entity_nbt(p, bx, bz);
        }
    }
}

pub fn translate_poi_chunk_nbt(root: &mut NbtValue, dx: i32, dz: i32) {
    if dx == 0 && dz == 0 {
        return;
    }
    let bx = dx * 16;
    let bz = dz * 16;
    if let Some(NbtValue::Compound(sections)) = root.get_mut("Sections") {
        for (_, sec_val) in sections.iter_mut() {
            if let Some(records) = sec_val.get_mut("Records").and_then(|v| v.as_list_mut()) {
                for rec in records {
                    shift_int_array_xz(rec, "pos", bx, bz);
                }
            }
        }
    }
}

fn shift_int_field(compound: &mut NbtValue, key: &str, delta: i32) {
    if delta == 0 {
        return;
    }
    if let Some(NbtValue::Int(v)) = compound.get_mut(key) {
        *v += delta;
    }
}

fn shift_int_array_xz(compound: &mut NbtValue, key: &str, bx: i32, bz: i32) {
    if let Some(NbtValue::IntArray(arr)) = compound.get_mut(key) {
        if arr.len() >= 3 {
            arr[0] += bx;
            arr[2] += bz;
        }
    }
}

fn shift_bb_field(compound: &mut NbtValue, key: &str, bx: i32, bz: i32) {
    if let Some(NbtValue::IntArray(arr)) = compound.get_mut(key) {
        if arr.len() >= 6 {
            arr[0] += bx;
            arr[2] += bz;
            arr[3] += bx;
            arr[5] += bz;
        }
    }
}
