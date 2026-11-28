//! Top-down terrain tile renderer for Anvil regions (256x256 RGBA, 8x8 px per chunk).

use super::anvil::{decode_chunk_nbt, read_region_chunks, region_filename};
use super::metadata::dimension_root;
use super::nbt::NbtValue;
use std::path::Path;

pub const TILE_SIZE: u32 = 256;
const PX_PER_CHUNK: usize = 8;
const BLOCK_STEP: usize = 2;

#[derive(Debug, Clone)]
pub struct RegionTile {
    pub rx: i32,
    pub rz: i32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Copy)]
struct ColumnSample {
    color: [u8; 3],
    height: i32,
    present: bool,
}

impl Default for ColumnSample {
    fn default() -> Self {
        Self {
            color: [0, 0, 0],
            height: 0,
            present: false,
        }
    }
}

pub fn render_region_tile(
    world_dir: &Path,
    dim_rel: &Path,
    rx: i32,
    rz: i32,
) -> Result<Option<RegionTile>, String> {
    let mca_path = dimension_root(world_dir, dim_rel)
        .join("region")
        .join(region_filename(rx, rz));
    if !mca_path.is_file() {
        return Ok(None);
    }
    let chunks = read_region_chunks(&mca_path)?;
    if chunks.is_empty() {
        return Ok(None);
    }

    let size = TILE_SIZE as usize;
    let mut samples = vec![ColumnSample::default(); size * size];
    let min_cx = rx * 32;
    let min_cz = rz * 32;

    for ((cx, cz), payload) in chunks {
        let lx = (cx - min_cx) as usize;
        let lz = (cz - min_cz) as usize;
        if lx >= 32 || lz >= 32 {
            continue;
        }
        let Ok((_, root)) = decode_chunk_nbt(&payload) else {
            continue;
        };
        sample_chunk(&root, lx * PX_PER_CHUNK, lz * PX_PER_CHUNK, size, &mut samples);
    }

    let mut rgba = vec![0u8; size * size * 4];
    for py in 0..size {
        for px in 0..size {
            let idx = py * size + px;
            let s = samples[idx];
            if !s.present {
                continue;
            }
            let left_h = if px > 0 && samples[idx - 1].present {
                samples[idx - 1].height
            } else {
                s.height
            };
            let up_h = if py > 0 && samples[idx - size].present {
                samples[idx - size].height
            } else {
                s.height
            };
            let slope = (s.height - left_h) + (s.height - up_h);
            let shade = (1.0 + (slope as f32) * 0.045).clamp(0.74, 1.22);
            let out = idx * 4;
            rgba[out] = ((s.color[0] as f32) * shade).clamp(0.0, 255.0) as u8;
            rgba[out + 1] = ((s.color[1] as f32) * shade).clamp(0.0, 255.0) as u8;
            rgba[out + 2] = ((s.color[2] as f32) * shade).clamp(0.0, 255.0) as u8;
            rgba[out + 3] = 255;
        }
    }

    Ok(Some(RegionTile {
        rx,
        rz,
        width: TILE_SIZE,
        height: TILE_SIZE,
        rgba,
    }))
}

enum SectionBlocks<'a> {
    Modern {
        palette: Vec<String>,
        data: Option<&'a [i64]>,
        spanning: bool,
    },
    Legacy {
        blocks: &'a [i8],
    },
}

struct ParsedSection<'a> {
    y: i32,
    blocks: SectionBlocks<'a>,
}

fn sample_chunk(
    root: &NbtValue,
    base_px: usize,
    base_pz: usize,
    stride: usize,
    samples: &mut [ColumnSample],
) {
    let data_version = root
        .get("DataVersion")
        .and_then(|v| v.as_i32())
        .unwrap_or(2844);
    let level = root.get("Level");
    let sections_nbt = root
        .get("sections")
        .or_else(|| level.and_then(|l| l.get("Sections")))
        .and_then(|v| v.as_list());
    let Some(sections_list) = sections_nbt else {
        return;
    };

    let spanning = data_version < 2529;
    let mut sections: Vec<ParsedSection<'_>> = Vec::with_capacity(sections_list.len());
    for sec in sections_list {
        let Some(sec_y) = sec.get("Y").and_then(|v| v.as_i32()) else {
            continue;
        };
        if let Some(bs) = sec.get("block_states") {
            let Some(palette_list) = bs.get("palette").and_then(|p| p.as_list()) else {
                continue;
            };
            let palette = extract_palette(palette_list);
            let data = bs.get("data").and_then(|d| match d {
                NbtValue::LongArray(arr) => Some(arr.as_slice()),
                _ => None,
            });
            sections.push(ParsedSection {
                y: sec_y,
                blocks: SectionBlocks::Modern {
                    palette,
                    data,
                    spanning: false,
                },
            });
        } else if let Some(palette_list) = sec.get("Palette").and_then(|p| p.as_list()) {
            let palette = extract_palette(palette_list);
            let data = sec.get("BlockStates").and_then(|d| match d {
                NbtValue::LongArray(arr) => Some(arr.as_slice()),
                _ => None,
            });
            sections.push(ParsedSection {
                y: sec_y,
                blocks: SectionBlocks::Modern {
                    palette,
                    data,
                    spanning,
                },
            });
        } else if let Some(NbtValue::ByteArray(blocks)) = sec.get("Blocks") {
            if blocks.len() >= 4096 {
                sections.push(ParsedSection {
                    y: sec_y,
                    blocks: SectionBlocks::Legacy { blocks },
                });
            }
        }
    }
    if sections.is_empty() {
        return;
    }
    sections.sort_by(|a, b| b.y.cmp(&a.y));

    for sz in 0..PX_PER_CHUNK {
        let bz = sz * BLOCK_STEP;
        for sx in 0..PX_PER_CHUNK {
            let bx = sx * BLOCK_STEP;
            let sample = trace_column(&sections, bx, bz);
            let idx = (base_pz + sz) * stride + (base_px + sx);
            samples[idx] = sample;
        }
    }
}

fn extract_palette(palette_list: &[NbtValue]) -> Vec<String> {
    palette_list
        .iter()
        .map(|entry| {
            entry
                .get("Name")
                .and_then(|n| n.as_str())
                .unwrap_or_else(|| "minecraft:stone".to_owned())
        })
        .collect()
}

fn trace_column(sections: &[ParsedSection<'_>], bx: usize, bz: usize) -> ColumnSample {
    let mut water_surface: Option<i32> = None;
    let mut water_depth: i32 = 0;

    for sec in sections {
        // Fast skip if modern single-block palette is air.
        if let SectionBlocks::Modern { palette, data: None, .. } = &sec.blocks {
            if let Some(name) = palette.first() {
                if is_transparent_air(name) {
                    continue;
                }
                if is_water(name) {
                    let top_y = sec.y * 16 + 15;
                    if water_surface.is_none() {
                        water_surface = Some(top_y);
                    }
                    water_depth += 16;
                    continue;
                }
            }
        }

        for ly in (0..16).rev() {
            let block_idx = (ly << 8) | (bz << 4) | bx;
            let world_y = sec.y * 16 + ly as i32;
            match &sec.blocks {
                SectionBlocks::Modern {
                    palette,
                    data,
                    spanning,
                } => {
                    let pid = match data {
                        None => 0,
                        Some(longs) => {
                            if *spanning {
                                read_spanning_index(longs, palette.len(), block_idx)
                            } else {
                                read_non_spanning_index(longs, palette.len(), block_idx)
                            }
                        }
                    };
                    let name = palette
                        .get(pid)
                        .map(|s| s.as_str())
                        .unwrap_or("minecraft:stone");
                    if is_transparent_air(name) {
                        continue;
                    }
                    if is_water(name) {
                        if water_surface.is_none() {
                            water_surface = Some(world_y);
                        }
                        water_depth += 1;
                        continue;
                    }
                    if let Some(surface_y) = water_surface {
                        return ColumnSample {
                            color: water_color(water_depth),
                            height: surface_y,
                            present: true,
                        };
                    }
                    return ColumnSample {
                        color: block_color(name),
                        height: world_y,
                        present: true,
                    };
                }
                SectionBlocks::Legacy { blocks } => {
                    let id = blocks[block_idx] as u8;
                    if id == 0 {
                        continue;
                    }
                    if id == 8 || id == 9 {
                        if water_surface.is_none() {
                            water_surface = Some(world_y);
                        }
                        water_depth += 1;
                        continue;
                    }
                    if let Some(surface_y) = water_surface {
                        return ColumnSample {
                            color: water_color(water_depth),
                            height: surface_y,
                            present: true,
                        };
                    }
                    return ColumnSample {
                        color: legacy_block_color(id),
                        height: world_y,
                        present: true,
                    };
                }
            }
        }
    }

    if let Some(surface_y) = water_surface {
        return ColumnSample {
            color: water_color(water_depth),
            height: surface_y,
            present: true,
        };
    }

    ColumnSample {
        color: [22, 26, 24],
        height: -64,
        present: true,
    }
}

fn read_non_spanning_index(longs: &[i64], palette_len: usize, block_idx: usize) -> usize {
    if palette_len <= 1 || longs.is_empty() {
        return 0;
    }
    let bits = (usize::BITS - (palette_len - 1).leading_zeros()).max(4) as usize;
    let per_long = 64 / bits;
    let long_idx = block_idx / per_long;
    let bit_offset = (block_idx % per_long) * bits;
    let Some(&raw) = longs.get(long_idx) else {
        return 0;
    };
    let mask = (1u64 << bits) - 1;
    (((raw as u64) >> bit_offset) & mask) as usize
}

fn read_spanning_index(longs: &[i64], palette_len: usize, block_idx: usize) -> usize {
    if palette_len <= 1 || longs.is_empty() {
        return 0;
    }
    let bits = (usize::BITS - (palette_len - 1).leading_zeros()).max(4) as usize;
    let start_bit = block_idx * bits;
    let long_idx = start_bit / 64;
    let bit_in_long = start_bit % 64;
    let Some(&lo) = longs.get(long_idx) else {
        return 0;
    };
    let mask = (1u64 << bits) - 1;
    if bit_in_long + bits <= 64 {
        (((lo as u64) >> bit_in_long) & mask) as usize
    } else {
        let hi = longs.get(long_idx + 1).copied().unwrap_or(0) as u64;
        let low_bits = 64 - bit_in_long;
        ((((lo as u64) >> bit_in_long) | (hi << low_bits)) & mask) as usize
    }
}

fn is_transparent_air(name: &str) -> bool {
    matches!(
        name,
        "minecraft:air"
            | "minecraft:cave_air"
            | "minecraft:void_air"
            | "minecraft:barrier"
            | "minecraft:structure_void"
    )
}

fn is_water(name: &str) -> bool {
    matches!(
        name,
        "minecraft:water" | "minecraft:flowing_water" | "minecraft:bubble_column" | "minecraft:kelp" | "minecraft:kelp_plant" | "minecraft:seagrass" | "minecraft:tall_seagrass"
    )
}

fn water_color(depth: i32) -> [u8; 3] {
    let t = (depth.clamp(1, 24) as f32) / 24.0;
    let r = (68.0 - 38.0 * t) as u8;
    let g = (142.0 - 70.0 * t) as u8;
    let b = (218.0 - 60.0 * t) as u8;
    [r, g, b]
}

fn block_color(full_name: &str) -> [u8; 3] {
    let name = full_name.strip_prefix("minecraft:").unwrap_or(full_name);
    match name {
        "grass_block" | "short_grass" | "tall_grass" | "fern" | "large_fern" => [102, 166, 72],
        "dirt" | "coarse_dirt" | "rooted_dirt" | "mud" => [134, 96, 67],
        "dirt_path" | "farmland" => [148, 122, 74],
        "podzol" => [107, 82, 50],
        "mycelium" => [124, 108, 124],
        "sand" | "sandstone" | "smooth_sandstone" | "cut_sandstone" => [218, 207, 158],
        "red_sand" | "red_sandstone" => [190, 102, 34],
        "gravel" => [132, 128, 126],
        "clay" => [160, 166, 178],
        "stone" | "cobblestone" | "andesite" | "stone_bricks" | "mossy_cobblestone" => [126, 128, 130],
        "deepslate" | "cobbled_deepslate" | "deepslate_bricks" | "tuff" => [78, 80, 86],
        "granite" | "polished_granite" => [152, 106, 90],
        "diorite" | "polished_diorite" | "calcite" => [198, 198, 200],
        "bedrock" => [52, 52, 54],
        "obsidian" | "crying_obsidian" => [34, 24, 48],
        "snow" | "snow_block" | "powder_snow" => [238, 244, 248],
        "ice" | "packed_ice" | "blue_ice" => [142, 186, 242],
        "lava" | "magma_block" => [226, 98, 28],
        "oak_leaves" | "birch_leaves" | "jungle_leaves" | "acacia_leaves" | "dark_oak_leaves"
        | "mangrove_leaves" | "azalea_leaves" | "flowering_azalea_leaves" | "vine" => [72, 136, 52],
        "spruce_leaves" => [58, 102, 62],
        "cherry_leaves" => [236, 172, 196],
        "oak_log" | "oak_planks" | "oak_stairs" | "oak_slab" | "spruce_log" | "spruce_planks"
        | "dark_oak_log" | "dark_oak_planks" | "stripped_oak_log" => [146, 114, 72],
        "birch_log" | "birch_planks" => [206, 196, 152],
        "terracotta" => [152, 94, 68],
        "white_terracotta" | "white_concrete" | "white_wool" | "quartz_block" => [224, 222, 214],
        "orange_terracotta" | "orange_concrete" | "orange_wool" => [186, 102, 46],
        "yellow_terracotta" | "yellow_concrete" | "yellow_wool" => [212, 178, 56],
        "red_terracotta" | "red_concrete" | "red_wool" | "bricks" => [156, 66, 56],
        "brown_terracotta" | "brown_concrete" | "brown_wool" => [102, 68, 46],
        "moss_block" | "moss_carpet" | "cactus" | "sugar_cane" => [88, 146, 58],
        "netherrack" | "nether_bricks" | "crimson_nylium" => [124, 48, 48],
        "warped_nylium" | "warped_wart_block" => [44, 134, 122],
        "soul_sand" | "soul_soil" => [86, 68, 56],
        "basalt" | "blackstone" | "polished_blackstone" => [62, 60, 66],
        "end_stone" | "end_stone_bricks" => [216, 222, 158],
        "purpur_block" | "purpur_pillar" => [168, 122, 168],
        "sculk" | "sculk_vein" => [20, 44, 56],
        "copper_block" | "cut_copper" => [190, 110, 82],
        "iron_block" => [214, 216, 218],
        "gold_block" => [240, 206, 66],
        "diamond_block" => [94, 224, 214],
        "emerald_block" => [54, 208, 106],
        _ => {
            if name.contains("leaves") {
                [72, 136, 52]
            } else if name.contains("water") {
                [56, 118, 204]
            } else if name.contains("planks") || name.contains("wood") || name.contains("log") {
                [146, 114, 72]
            } else if name.contains("stone") || name.contains("brick") {
                [124, 126, 130]
            } else if name.contains("sand") {
                [214, 202, 152]
            } else if name.contains("snow") || name.contains("white") {
                [230, 234, 238]
            } else if name.contains("ice") {
                [142, 186, 242]
            } else {
                // Deterministic muted color for mod/unknown blocks
                let mut h: u32 = 2166136261;
                for b in full_name.bytes() {
                    h ^= b as u32;
                    h = h.wrapping_mul(16777619);
                }
                [
                    (90 + (h & 0x5F)) as u8,
                    (90 + ((h >> 8) & 0x5F)) as u8,
                    (90 + ((h >> 16) & 0x5F)) as u8,
                ]
            }
        }
    }
}

fn legacy_block_color(id: u8) -> [u8; 3] {
    match id {
        1 | 4 | 48 | 98 => [126, 128, 130],
        2 => [102, 166, 72],
        3 | 60 => [134, 96, 67],
        5 | 17 | 162 => [146, 114, 72],
        7 => [52, 52, 54],
        10 | 11 => [226, 98, 28],
        12 | 24 => [218, 207, 158],
        13 => [132, 128, 126],
        18 | 161 => [72, 136, 52],
        78 | 80 => [238, 244, 248],
        79 | 174 => [142, 186, 242],
        87 | 112 => [124, 48, 48],
        121 => [216, 222, 158],
        _ => [136, 138, 140],
    }
}
