//! Minecraft Anvil (.mca) and oversized chunk (.mcc) low-level reader and atomic writer.

use super::nbt::{read_root_nbt, write_root_nbt, NbtCompression, NbtValue};
use flate2::{
    read::{GzDecoder, ZlibDecoder},
    write::ZlibEncoder,
    Compression,
};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

const HEADER_BYTES: usize = 8192;
const SECTOR_BYTES: usize = 4096;
const MAX_INLINE_SECTORS: usize = 255;
const MAX_CHUNK_RAW_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct RawChunkPayload {
    pub compression: u8,
    pub data: Vec<u8>,
    pub timestamp: u32,
    pub external: bool,
}

pub fn chunk_to_region(cx: i32, cz: i32) -> (i32, i32) {
    (cx.div_euclid(32), cz.div_euclid(32))
}

pub fn chunk_local_index(cx: i32, cz: i32) -> usize {
    let lx = cx.rem_euclid(32) as usize;
    let lz = cz.rem_euclid(32) as usize;
    lx + lz * 32
}

pub fn local_index_to_chunk(rx: i32, rz: i32, idx: usize) -> (i32, i32) {
    let lx = (idx % 32) as i32;
    let lz = (idx / 32) as i32;
    (rx * 32 + lx, rz * 32 + lz)
}

pub fn parse_region_filename(name: &str) -> Option<(i32, i32)> {
    let rest = name.strip_prefix("r.")?.strip_suffix(".mca")?;
    let (x_str, z_str) = rest.split_once('.')?;
    let rx = x_str.parse::<i32>().ok()?;
    let rz = z_str.parse::<i32>().ok()?;
    Some((rx, rz))
}

pub fn region_filename(rx: i32, rz: i32) -> String {
    format!("r.{rx}.{rz}.mca")
}

pub fn external_chunk_filename(cx: i32, cz: i32) -> String {
    format!("c.{cx}.{cz}.mcc")
}

pub fn scan_region_header(mca_path: &Path) -> Result<Vec<(i32, i32)>, String> {
    let name = mca_path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "区域文件名无效".to_owned())?;
    let (rx, rz) = parse_region_filename(name)
        .ok_or_else(|| format!("不是有效的区域文件名：{name}"))?;
    let mut file = fs::File::open(mca_path).map_err(|e| format!("打开区域文件失败：{e}"))?;
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    if len < HEADER_BYTES as u64 {
        return Ok(Vec::new());
    }
    let mut header = vec![0u8; 4096];
    file.read_exact(&mut header)
        .map_err(|e| format!("读取区域文件头失败：{e}"))?;
    let mut chunks = Vec::new();
    for idx in 0..1024 {
        let off = idx * 4;
        let offset_sectors =
            ((header[off] as u32) << 16) | ((header[off + 1] as u32) << 8) | header[off + 2] as u32;
        let sector_count = header[off + 3];
        if offset_sectors >= 2 && sector_count > 0 {
            chunks.push(local_index_to_chunk(rx, rz, idx));
        }
    }
    Ok(chunks)
}

pub fn read_region_chunks(mca_path: &Path) -> Result<HashMap<(i32, i32), RawChunkPayload>, String> {
    let name = mca_path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "区域文件名无效".to_owned())?;
    let (rx, rz) = parse_region_filename(name)
        .ok_or_else(|| format!("不是有效的区域文件名：{name}"))?;
    let bytes = fs::read(mca_path).map_err(|e| format!("读取区域文件失败：{e}"))?;
    if bytes.len() < HEADER_BYTES {
        return Ok(HashMap::new());
    }
    let dir = mca_path.parent().unwrap_or_else(|| Path::new("."));
    let mut result = HashMap::new();
    for idx in 0..1024 {
        let coords = local_index_to_chunk(rx, rz, idx);
        if let Some(payload) = extract_chunk_from_bytes(&bytes, dir, coords.0, coords.1, idx)? {
            result.insert(coords, payload);
        }
    }
    Ok(result)
}

pub fn read_single_chunk(
    mca_path: &Path,
    cx: i32,
    cz: i32,
) -> Result<Option<RawChunkPayload>, String> {
    let mut file = match fs::File::open(mca_path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("打开区域文件失败：{e}")),
    };
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    if len < HEADER_BYTES as u64 {
        return Ok(None);
    }
    let idx = chunk_local_index(cx, cz);
    let mut header = [0u8; HEADER_BYTES];
    file.read_exact(&mut header)
        .map_err(|e| format!("读取区域文件头失败：{e}"))?;
    let off = idx * 4;
    let offset_sectors =
        ((header[off] as u32) << 16) | ((header[off + 1] as u32) << 8) | header[off + 2] as u32;
    let sector_count = header[off + 3];
    if offset_sectors < 2 || sector_count == 0 {
        return Ok(None);
    }
    let ts_off = 4096 + idx * 4;
    let timestamp = u32::from_be_bytes([
        header[ts_off],
        header[ts_off + 1],
        header[ts_off + 2],
        header[ts_off + 3],
    ]);
    let byte_offset = (offset_sectors as u64) * (SECTOR_BYTES as u64);
    if byte_offset + 5 > len {
        return Err(format!("区块 ({cx}, {cz}) 偏移超出区域文件范围"));
    }
    file.seek(SeekFrom::Start(byte_offset))
        .map_err(|e| e.to_string())?;
    let mut prefix = [0u8; 5];
    file.read_exact(&mut prefix).map_err(|e| e.to_string())?;
    let declared_len = u32::from_be_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]) as usize;
    let raw_comp = prefix[4];
    let dir = mca_path.parent().unwrap_or_else(|| Path::new("."));
    if raw_comp & 0x80 != 0 {
        let compression = raw_comp & 0x7F;
        let mcc_path = dir.join(external_chunk_filename(cx, cz));
        let data = fs::read(&mcc_path)
            .map_err(|e| format!("读取外置区块文件 {} 失败：{e}", mcc_path.display()))?;
        if data.len() > MAX_CHUNK_RAW_BYTES {
            return Err("外置区块文件过大".into());
        }
        return Ok(Some(RawChunkPayload {
            compression,
            data,
            timestamp,
            external: true,
        }));
    }
    if declared_len == 0 || declared_len - 1 > MAX_CHUNK_RAW_BYTES {
        return Err(format!("区块 ({cx}, {cz}) 长度无效：{declared_len}"));
    }
    let payload_len = declared_len - 1;
    if byte_offset + 5 + payload_len as u64 > len {
        return Err(format!("区块 ({cx}, {cz}) 数据被截断"));
    }
    let mut data = vec![0u8; payload_len];
    file.read_exact(&mut data).map_err(|e| e.to_string())?;
    Ok(Some(RawChunkPayload {
        compression: raw_comp,
        data,
        timestamp,
        external: false,
    }))
}

fn extract_chunk_from_bytes(
    bytes: &[u8],
    dir: &Path,
    cx: i32,
    cz: i32,
    idx: usize,
) -> Result<Option<RawChunkPayload>, String> {
    let off = idx * 4;
    let offset_sectors =
        ((bytes[off] as u32) << 16) | ((bytes[off + 1] as u32) << 8) | bytes[off + 2] as u32;
    let sector_count = bytes[off + 3];
    if offset_sectors < 2 || sector_count == 0 {
        return Ok(None);
    }
    let ts_off = 4096 + idx * 4;
    let timestamp = u32::from_be_bytes([
        bytes[ts_off],
        bytes[ts_off + 1],
        bytes[ts_off + 2],
        bytes[ts_off + 3],
    ]);
    let byte_offset = (offset_sectors as usize) * SECTOR_BYTES;
    if byte_offset + 5 > bytes.len() {
        return Err(format!("区块 ({cx}, {cz}) 偏移越界"));
    }
    let declared_len = u32::from_be_bytes([
        bytes[byte_offset],
        bytes[byte_offset + 1],
        bytes[byte_offset + 2],
        bytes[byte_offset + 3],
    ]) as usize;
    let raw_comp = bytes[byte_offset + 4];
    if raw_comp & 0x80 != 0 {
        let compression = raw_comp & 0x7F;
        let mcc_path = dir.join(external_chunk_filename(cx, cz));
        let data = fs::read(&mcc_path)
            .map_err(|e| format!("读取外置区块文件 {} 失败：{e}", mcc_path.display()))?;
        return Ok(Some(RawChunkPayload {
            compression,
            data,
            timestamp,
            external: true,
        }));
    }
    if declared_len == 0 || declared_len - 1 > MAX_CHUNK_RAW_BYTES {
        return Err(format!("区块 ({cx}, {cz}) 载荷长度无效"));
    }
    let payload_len = declared_len - 1;
    let start = byte_offset + 5;
    let end = start + payload_len;
    if end > bytes.len() {
        return Err(format!("区块 ({cx}, {cz}) 载荷被截断"));
    }
    Ok(Some(RawChunkPayload {
        compression: raw_comp,
        data: bytes[start..end].to_vec(),
        timestamp,
        external: false,
    }))
}

pub fn decompress_chunk_payload(payload: &RawChunkPayload) -> Result<Vec<u8>, String> {
    match payload.compression & 0x7F {
        1 => read_bounded_decoder(GzDecoder::new(payload.data.as_slice())),
        2 => read_bounded_decoder(ZlibDecoder::new(payload.data.as_slice())),
        3 => {
            if payload.data.len() > MAX_CHUNK_RAW_BYTES {
                return Err("区块数据超出 64 MiB 限制".into());
            }
            Ok(payload.data.clone())
        }
        4 => Err("暂不支持 LZ4 压缩格式的区块（1.20.5+ custom regionCompression=lz4）".into()),
        other => Err(format!("未知的区块压缩类型：{other}")),
    }
}

pub fn decode_chunk_nbt(payload: &RawChunkPayload) -> Result<(Vec<u8>, NbtValue), String> {
    let comp = match payload.compression & 0x7F {
        1 => NbtCompression::GZip,
        2 => NbtCompression::Zlib,
        3 => NbtCompression::None,
        4 => {
            return Err("暂不支持 LZ4 压缩格式的区块（1.20.5+ custom regionCompression=lz4）".into())
        }
        other => return Err(format!("未知的区块压缩类型：{other}")),
    };
    let raw = decompress_chunk_payload(payload)?;
    let _ = comp;
    super::nbt::decode_root_nbt(&raw)
}

pub fn encode_chunk_nbt(
    root_name: &[u8],
    value: &NbtValue,
    timestamp: u32,
) -> Result<RawChunkPayload, String> {
    let encoded = write_root_nbt(root_name, value, NbtCompression::None)?;
    let mut payload = compress_chunk_zlib(&encoded)?;
    payload.timestamp = timestamp;
    Ok(payload)
}

pub fn compress_chunk_zlib(nbt_bytes: &[u8]) -> Result<RawChunkPayload, String> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(nbt_bytes).map_err(|e| e.to_string())?;
    let data = encoder.finish().map_err(|e| e.to_string())?;
    let external = data.len() + 5 > MAX_INLINE_SECTORS * SECTOR_BYTES;
    Ok(RawChunkPayload {
        compression: 2,
        data,
        timestamp: 0,
        external,
    })
}

fn read_bounded_decoder<R: Read>(decoder: R) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    decoder
        .take(MAX_CHUNK_RAW_BYTES as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("解压区块失败：{e}"))?;
    if out.len() > MAX_CHUNK_RAW_BYTES {
        return Err("解压后的区块超出 64 MiB 安全限制".into());
    }
    Ok(out)
}

/// Atomically writes or deletes `r.<rx>.<rz>.mca` and manages any external `c.<cx>.<cz>.mcc` files.
/// Returns the list of paths created or modified relative to `dir` (filenames only).
pub fn write_region_atomic(
    dir: &Path,
    rx: i32,
    rz: i32,
    chunks: &HashMap<(i32, i32), RawChunkPayload>,
) -> Result<Vec<PathBuf>, String> {
    let mca_path = dir.join(region_filename(rx, rz));
    let mut touched = Vec::new();

    // Clean up orphaned .mcc files belonging to this region that are no longer external.
    let min_cx = rx * 32;
    let min_cz = rz * 32;
    if dir.is_dir() {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
                    if let Some((cx, cz)) = parse_mcc_filename(name) {
                        if cx >= min_cx && cx < min_cx + 32 && cz >= min_cz && cz < min_cz + 32 {
                            let still_external = chunks
                                .get(&(cx, cz))
                                .is_some_and(|p| p.external || (p.data.len() + 5 > MAX_INLINE_SECTORS * SECTOR_BYTES));
                            if !still_external {
                                let _ = fs::remove_file(&path);
                            }
                        }
                    }
                }
            }
        }
    }

    if chunks.is_empty() {
        if mca_path.exists() {
            fs::remove_file(&mca_path).map_err(|e| format!("删除空区域文件失败：{e}"))?;
        }
        return Ok(touched);
    }

    fs::create_dir_all(dir).map_err(|e| format!("创建区域目录失败：{e}"))?;
    let mut header = vec![0u8; HEADER_BYTES];
    let mut body = Vec::new();
    let mut next_sector: u32 = 2;
    let mut written_external = HashSet::new();

    for idx in 0..1024 {
        let coords = local_index_to_chunk(rx, rz, idx);
        let Some(payload) = chunks.get(&coords) else {
            continue;
        };
        let is_external =
            payload.external || payload.data.len() + 5 > MAX_INLINE_SECTORS * SECTOR_BYTES;
        let ts_off = 4096 + idx * 4;
        header[ts_off..ts_off + 4].copy_from_slice(&payload.timestamp.to_be_bytes());

        if is_external {
            let mcc_path = dir.join(external_chunk_filename(coords.0, coords.1));
            write_bytes_atomic(&mcc_path, &payload.data)?;
            written_external.insert(coords);
            touched.push(mcc_path);

            let sector_count = 1u8;
            let off = idx * 4;
            header[off] = ((next_sector >> 16) & 0xFF) as u8;
            header[off + 1] = ((next_sector >> 8) & 0xFF) as u8;
            header[off + 2] = (next_sector & 0xFF) as u8;
            header[off + 3] = sector_count;

            body.extend_from_slice(&1u32.to_be_bytes());
            body.push((payload.compression & 0x7F) | 0x80);
            body.resize(body.len() + SECTOR_BYTES - 5, 0);
            next_sector += 1;
        } else {
            let declared_len = (payload.data.len() + 1) as u32;
            let total_bytes = 4 + 1 + payload.data.len();
            let sector_count = total_bytes.div_ceil(SECTOR_BYTES) as u32;
            let off = idx * 4;
            header[off] = ((next_sector >> 16) & 0xFF) as u8;
            header[off + 1] = ((next_sector >> 8) & 0xFF) as u8;
            header[off + 2] = (next_sector & 0xFF) as u8;
            header[off + 3] = sector_count as u8;

            body.extend_from_slice(&declared_len.to_be_bytes());
            body.push(payload.compression & 0x7F);
            body.extend_from_slice(&payload.data);
            let pad = sector_count as usize * SECTOR_BYTES - total_bytes;
            body.resize(body.len() + pad, 0);
            next_sector += sector_count;
        }
    }

    let mut full = Vec::with_capacity(header.len() + body.len());
    full.extend_from_slice(&header);
    full.extend_from_slice(&body);
    write_bytes_atomic(&mca_path, &full)?;
    touched.push(mca_path);
    let _ = written_external;
    let _ = read_root_nbt;
    Ok(touched)
}

pub fn parse_mcc_filename(name: &str) -> Option<(i32, i32)> {
    let rest = name.strip_prefix("c.")?.strip_suffix(".mcc")?;
    let (x_str, z_str) = rest.split_once('.')?;
    let cx = x_str.parse::<i32>().ok()?;
    let cz = z_str.parse::<i32>().ok()?;
    Some((cx, cz))
}

pub fn write_bytes_atomic(target: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = target
        .parent()
        .ok_or_else(|| "目标文件路径无效".to_owned())?;
    fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
    let file_name = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("world");
    let tmp = parent.join(format!("{file_name}.tmp.{}", uuid::Uuid::new_v4()));
    let res = (|| {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, target)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res.map_err(|e| format!("写入文件 {} 失败：{e}", target.display()))
}
