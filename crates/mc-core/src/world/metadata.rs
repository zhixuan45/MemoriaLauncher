//! World discovery, dimension enumeration, level.dat inspection, and lock checks.

use super::anvil::{parse_region_filename, scan_region_header};
use super::nbt::{read_root_nbt, write_root_nbt, NbtCompression, NbtValue};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DimensionInfo {
    pub id: String,
    pub label: String,
    pub rel_path: PathBuf,
}

impl std::fmt::Display for DimensionInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorldSummary {
    pub name: String,
    pub folder_name: String,
    pub path: PathBuf,
    pub version_name: String,
    pub data_version: Option<i32>,
    pub seed: Option<i64>,
    pub spawn: Option<(i32, i32)>,
    pub player_pos: Option<(f64, f64)>,
    pub dimensions: Vec<DimensionInfo>,
}

impl std::fmt::Display for WorldSummary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.name == self.folder_name || self.name.is_empty() {
            f.write_str(&self.folder_name)
        } else {
            write!(f, "{} ({})", self.name, self.folder_name)
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct DimensionIndex {
    pub regions: HashSet<(i32, i32)>,
    pub chunks: HashSet<(i32, i32)>,
    pub bounds: Option<(i32, i32, i32, i32)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionCompatibility {
    Compatible,
    UpgradeNotice(String),
    DowngradeWarning(String),
    Unknown,
}

pub fn list_instance_worlds(game_dir: &Path) -> Vec<WorldSummary> {
    let saves = game_dir.join("saves");
    let Ok(entries) = fs::read_dir(&saves) else {
        return Vec::new();
    };
    let mut worlds = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if !path.join("level.dat").is_file() && !path.join("region").is_dir() {
            continue;
        }
        if let Ok(summary) = inspect_world(&path) {
            worlds.push(summary);
        }
    }
    worlds.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    worlds
}

pub fn inspect_world(world_dir: &Path) -> Result<WorldSummary, String> {
    if !world_dir.is_dir() {
        return Err(format!("存档目录不存在：{}", world_dir.display()));
    }
    let folder_name = world_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("world")
        .to_owned();

    let mut name = folder_name.clone();
    let mut version_name = "未知版本".to_owned();
    let mut data_version = None;
    let mut seed = None;
    let mut spawn = None;
    let mut player_pos = None;

    let level_dat = world_dir.join("level.dat");
    if level_dat.is_file() {
        let bytes = fs::read(&level_dat).map_err(|e| format!("读取 level.dat 失败：{e}"))?;
        let (_, root) = read_level_dat_bytes(&bytes)?;
        let data = root.get("Data").unwrap_or(&root);
        if let Some(level_name) = data.get("LevelName").and_then(|v| v.as_str()) {
            if !level_name.trim().is_empty() {
                name = level_name;
            }
        }
        if let Some(ver) = data
            .get("Version")
            .and_then(|v| v.get("Name"))
            .and_then(|v| v.as_str())
        {
            version_name = ver;
        }
        data_version = data
            .get("DataVersion")
            .and_then(|v| v.as_i32())
            .or_else(|| root.get("DataVersion").and_then(|v| v.as_i32()));
        seed = data
            .get("WorldGenSettings")
            .and_then(|w| w.get("seed"))
            .and_then(|v| v.as_i64())
            .or_else(|| data.get("RandomSeed").and_then(|v| v.as_i64()));
        if let (Some(sx), Some(sz)) = (
            data.get("SpawnX").and_then(|v| v.as_i32()),
            data.get("SpawnZ").and_then(|v| v.as_i32()),
        ) {
            spawn = Some((sx, sz));
        } else if let Some(pos) = data
            .get("spawn")
            .and_then(|s| s.get("pos"))
            .and_then(|p| match p {
                NbtValue::IntArray(arr) if arr.len() >= 3 => Some((arr[0], arr[2])),
                _ => None,
            })
        {
            spawn = Some(pos);
        }
        if let Some(pos) = data
            .get("Player")
            .and_then(|p| p.get("Pos"))
            .and_then(|p| p.as_list())
        {
            if pos.len() >= 3 {
                if let (Some(px), Some(pz)) = (pos[0].as_f64(), pos[2].as_f64()) {
                    player_pos = Some((px, pz));
                }
            }
        }
    }

    let dimensions = discover_dimensions(world_dir);
    Ok(WorldSummary {
        name,
        folder_name,
        path: world_dir.to_path_buf(),
        version_name,
        data_version,
        seed,
        spawn,
        player_pos,
        dimensions,
    })
}

fn read_level_dat_bytes(bytes: &[u8]) -> Result<(Vec<u8>, NbtValue), String> {
    if bytes.starts_with(&[0x1F, 0x8B]) {
        read_root_nbt(bytes, NbtCompression::GZip)
    } else if bytes.first() == Some(&0x78) {
        read_root_nbt(bytes, NbtCompression::Zlib)
    } else {
        read_root_nbt(bytes, NbtCompression::None)
    }
}

pub fn discover_dimensions(world_dir: &Path) -> Vec<DimensionInfo> {
    let mut dims = vec![DimensionInfo {
        id: "overworld".into(),
        label: "主世界 (Overworld)".into(),
        rel_path: PathBuf::from("."),
    }];
    if world_dir.join("DIM-1").is_dir() {
        dims.push(DimensionInfo {
            id: "the_nether".into(),
            label: "下界 (DIM-1)".into(),
            rel_path: PathBuf::from("DIM-1"),
        });
    }
    if world_dir.join("DIM1").is_dir() {
        dims.push(DimensionInfo {
            id: "the_end".into(),
            label: "末地 (DIM1)".into(),
            rel_path: PathBuf::from("DIM1"),
        });
    }
    let custom_root = world_dir.join("dimensions");
    if let Ok(namespaces) = fs::read_dir(&custom_root) {
        let mut custom = Vec::new();
        for ns in namespaces.flatten() {
            let ns_path = ns.path();
            if !ns_path.is_dir() {
                continue;
            }
            let ns_name = ns.file_name().to_string_lossy().into_owned();
            if let Ok(names) = fs::read_dir(&ns_path) {
                for dim in names.flatten() {
                    let dim_path = dim.path();
                    if !dim_path.is_dir() {
                        continue;
                    }
                    let dim_name = dim.file_name().to_string_lossy().into_owned();
                    if dim_path.join("region").is_dir() {
                        custom.push(DimensionInfo {
                            id: format!("{ns_name}:{dim_name}"),
                            label: format!("{ns_name}:{dim_name}"),
                            rel_path: PathBuf::from("dimensions").join(&ns_name).join(&dim_name),
                        });
                    }
                }
            }
        }
        custom.sort_by(|a, b| a.id.cmp(&b.id));
        dims.extend(custom);
    }
    dims
}

pub fn dimension_root(world_dir: &Path, dim_rel: &Path) -> PathBuf {
    if dim_rel == Path::new(".") || dim_rel.as_os_str().is_empty() {
        world_dir.to_path_buf()
    } else {
        world_dir.join(dim_rel)
    }
}

pub fn scan_dimension_index(world_dir: &Path, dim_rel: &Path) -> Result<DimensionIndex, String> {
    let region_dir = dimension_root(world_dir, dim_rel).join("region");
    let mut index = DimensionIndex::default();
    if !region_dir.is_dir() {
        return Ok(index);
    }
    let entries = fs::read_dir(&region_dir).map_err(|e| format!("扫描区域目录失败：{e}"))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some((rx, rz)) = parse_region_filename(name) else {
            continue;
        };
        let chunks = scan_region_header(&path)?;
        if !chunks.is_empty() {
            index.regions.insert((rx, rz));
        }
        for (cx, cz) in chunks {
            index.chunks.insert((cx, cz));
            index.bounds = Some(match index.bounds {
                None => (cx, cz, cx, cz),
                Some((min_x, min_z, max_x, max_z)) => {
                    (min_x.min(cx), min_z.min(cz), max_x.max(cx), max_z.max(cz))
                }
            });
        }
    }
    Ok(index)
}

pub fn check_version_compatibility(
    src: Option<i32>,
    dst: Option<i32>,
) -> VersionCompatibility {
    match (src, dst) {
        (Some(s), Some(d)) if s == d => VersionCompatibility::Compatible,
        (Some(s), Some(d)) if s < d => VersionCompatibility::UpgradeNotice(format!(
            "源存档数据版本 ({s}) 低于目标 ({d})，游戏加载时会自动升级区块；如含 Mod 方块请确认兼容性。"
        )),
        (Some(s), Some(d)) if s > d => VersionCompatibility::DowngradeWarning(format!(
            "警告：源存档数据版本 ({s}) 高于目标 ({d})，降级合并可能导致目标游戏崩溃或区块丢失！"
        )),
        _ => VersionCompatibility::Unknown,
    }
}

pub fn is_world_locked(world_dir: &Path) -> bool {
    let lock_path = world_dir.join("session.lock");
    if !lock_path.exists() {
        return false;
    }
    #[cfg(windows)]
    {
        // Minecraft holds an exclusive OS lock on session.lock while the world is open.
        use std::os::windows::fs::OpenOptionsExt;
        // share_mode(0) requests exclusive access; fails with sharing violation if Minecraft holds it.
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&lock_path)
            .is_err()
    }
    #[cfg(not(windows))]
    {
        match fs::OpenOptions::new().read(true).write(true).open(&lock_path) {
            Ok(file) => file.try_lock().is_err(),
            Err(_) => true,
        }
    }
}

pub fn update_level_dat_seed(
    world_dir: &Path,
    new_seed: Option<i64>,
    new_level_name: Option<&str>,
) -> Result<(), String> {
    let level_dat = world_dir.join("level.dat");
    if !level_dat.is_file() {
        return Err("目标存档缺少 level.dat，无法更新存档元数据".into());
    }
    let bytes = fs::read(&level_dat).map_err(|e| format!("读取 level.dat 失败：{e}"))?;
    let (root_name, mut root) = read_level_dat_bytes(&bytes)?;
    let data = root
        .get_mut("Data")
        .ok_or_else(|| "level.dat 缺少 Data 节点".to_owned())?;

    if let Some(name) = new_level_name {
        data.set("LevelName", NbtValue::String(name.as_bytes().to_vec()));
    }
    if let Some(seed) = new_seed {
        if let Some(wgs) = data.get_mut("WorldGenSettings") {
            wgs.set("seed", NbtValue::Long(seed));
            if let Some(NbtValue::Compound(dims)) = wgs.get_mut("dimensions") {
                for (_, dim_val) in dims.iter_mut() {
                    if let Some(gen) = dim_val.get_mut("generator") {
                        if gen.get("seed").is_some() {
                            gen.set("seed", NbtValue::Long(seed));
                        }
                        if let Some(bs) = gen.get_mut("biome_source") {
                            if bs.get("seed").is_some() {
                                bs.set("seed", NbtValue::Long(seed));
                            }
                        }
                    }
                }
            }
        }
        if data.get("RandomSeed").is_some() || data.get("WorldGenSettings").is_none() {
            data.set("RandomSeed", NbtValue::Long(seed));
        }
    }

    let encoded = write_root_nbt(&root_name, &root, NbtCompression::GZip)?;
    super::anvil::write_bytes_atomic(&level_dat, &encoded)
}
