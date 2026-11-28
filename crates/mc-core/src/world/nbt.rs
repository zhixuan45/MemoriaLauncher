//! Lossless, order-preserving Java Big-Endian binary NBT reader and writer.

use flate2::{
    read::{GzDecoder, ZlibDecoder},
    write::{GzEncoder, ZlibEncoder},
    Compression,
};
use std::io::{Read, Write};

const MAX_DEPTH: usize = 512;
const MAX_DECOMPRESSED_BYTES: usize = 64 * 1024 * 1024;
const MAX_LIST_ITEMS: usize = 4_194_304;

pub const TAG_END: u8 = 0;
pub const TAG_BYTE: u8 = 1;
pub const TAG_SHORT: u8 = 2;
pub const TAG_INT: u8 = 3;
pub const TAG_LONG: u8 = 4;
pub const TAG_FLOAT: u8 = 5;
pub const TAG_DOUBLE: u8 = 6;
pub const TAG_BYTE_ARRAY: u8 = 7;
pub const TAG_STRING: u8 = 8;
pub const TAG_LIST: u8 = 9;
pub const TAG_COMPOUND: u8 = 10;
pub const TAG_INT_ARRAY: u8 = 11;
pub const TAG_LONG_ARRAY: u8 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NbtCompression {
    None,
    GZip,
    Zlib,
}

#[derive(Debug, Clone, PartialEq)]
pub enum NbtValue {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<i8>),
    String(Vec<u8>),
    List { tag: u8, items: Vec<NbtValue> },
    Compound(Vec<(Vec<u8>, NbtValue)>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

impl NbtValue {
    pub fn tag(&self) -> u8 {
        match self {
            Self::Byte(_) => TAG_BYTE,
            Self::Short(_) => TAG_SHORT,
            Self::Int(_) => TAG_INT,
            Self::Long(_) => TAG_LONG,
            Self::Float(_) => TAG_FLOAT,
            Self::Double(_) => TAG_DOUBLE,
            Self::ByteArray(_) => TAG_BYTE_ARRAY,
            Self::String(_) => TAG_STRING,
            Self::List { .. } => TAG_LIST,
            Self::Compound(_) => TAG_COMPOUND,
            Self::IntArray(_) => TAG_INT_ARRAY,
            Self::LongArray(_) => TAG_LONG_ARRAY,
        }
    }

    pub fn get(&self, key: &str) -> Option<&NbtValue> {
        let Self::Compound(entries) = self else {
            return None;
        };
        let target = key.as_bytes();
        entries.iter().find(|(k, _)| k.as_slice() == target).map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut NbtValue> {
        let Self::Compound(entries) = self else {
            return None;
        };
        let target = key.as_bytes();
        entries
            .iter_mut()
            .find(|(k, _)| k.as_slice() == target)
            .map(|(_, v)| v)
    }

    pub fn set(&mut self, key: &str, value: NbtValue) -> bool {
        let Self::Compound(entries) = self else {
            return false;
        };
        let target = key.as_bytes();
        if let Some((_, slot)) = entries.iter_mut().find(|(k, _)| k.as_slice() == target) {
            *slot = value;
        } else {
            entries.push((target.to_vec(), value));
        }
        true
    }

    pub fn remove(&mut self, key: &str) -> Option<NbtValue> {
        let Self::Compound(entries) = self else {
            return None;
        };
        let target = key.as_bytes();
        let pos = entries.iter().position(|(k, _)| k.as_slice() == target)?;
        Some(entries.remove(pos).1)
    }

    pub fn as_str(&self) -> Option<String> {
        match self {
            Self::String(bytes) => Some(decode_mutf8(bytes)),
            _ => None,
        }
    }

    pub fn as_i32(&self) -> Option<i32> {
        match self {
            Self::Byte(v) => Some(*v as i32),
            Self::Short(v) => Some(*v as i32),
            Self::Int(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Byte(v) => Some(*v as i64),
            Self::Short(v) => Some(*v as i64),
            Self::Int(v) => Some(*v as i64),
            Self::Long(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(v) => Some(*v as f64),
            Self::Double(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_compound(&self) -> Option<&[(Vec<u8>, NbtValue)]> {
        match self {
            Self::Compound(entries) => Some(entries),
            _ => None,
        }
    }

    pub fn as_compound_mut(&mut self) -> Option<&mut Vec<(Vec<u8>, NbtValue)>> {
        match self {
            Self::Compound(entries) => Some(entries),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[NbtValue]> {
        match self {
            Self::List { items, .. } => Some(items),
            _ => None,
        }
    }

    pub fn as_list_mut(&mut self) -> Option<&mut Vec<NbtValue>> {
        match self {
            Self::List { items, .. } => Some(items),
            _ => None,
        }
    }
}

/// Parses a Minecraft Java Edition seed string: numeric i64 if valid, otherwise Java String.hashCode().
pub fn parse_minecraft_seed(input: &str) -> i64 {
    let trimmed = input.trim();
    if let Ok(num) = trimmed.parse::<i64>() {
        return num;
    }
    let mut hash: i32 = 0;
    for unit in trimmed.encode_utf16() {
        hash = hash.wrapping_mul(31).wrapping_add(unit as i32);
    }
    hash as i64
}

pub fn decode_mutf8(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        if !bytes.contains(&0xC0) {
            return s.to_owned();
        }
    }
    // Fallback for Java modified UTF-8 (0xC0 0x80 -> NUL, surrogate pairs)
    String::from_utf8_lossy(bytes).into_owned()
}

pub fn read_root_nbt(bytes: &[u8], compression: NbtCompression) -> Result<(Vec<u8>, NbtValue), String> {
    let raw = match compression {
        NbtCompression::None => {
            if bytes.len() > MAX_DECOMPRESSED_BYTES {
                return Err("NBT 数据超出大小上限".into());
            }
            bytes.to_vec()
        }
        NbtCompression::GZip => read_bounded(GzDecoder::new(bytes))?,
        NbtCompression::Zlib => read_bounded(ZlibDecoder::new(bytes))?,
    };
    decode_root_nbt(&raw)
}

pub fn write_root_nbt(
    root_name: &[u8],
    value: &NbtValue,
    compression: NbtCompression,
) -> Result<Vec<u8>, String> {
    let raw = encode_root_nbt(root_name, value)?;
    match compression {
        NbtCompression::None => Ok(raw),
        NbtCompression::GZip => {
            let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(&raw).map_err(|e| e.to_string())?;
            encoder.finish().map_err(|e| e.to_string())
        }
        NbtCompression::Zlib => {
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(&raw).map_err(|e| e.to_string())?;
            encoder.finish().map_err(|e| e.to_string())
        }
    }
}

pub fn decode_root_nbt(raw: &[u8]) -> Result<(Vec<u8>, NbtValue), String> {
    let mut reader = Cursor { data: raw, pos: 0 };
    let tag = reader.read_u8()?;
    if tag != TAG_COMPOUND {
        return Err(format!("无效的 NBT 根标签：{tag}"));
    }
    let name = reader.read_string_bytes()?;
    let value = reader.read_payload(TAG_COMPOUND, 0)?;
    Ok((name, value))
}

pub fn encode_root_nbt(root_name: &[u8], value: &NbtValue) -> Result<Vec<u8>, String> {
    if value.tag() != TAG_COMPOUND {
        return Err("NBT 根节点必须是 Compound".into());
    }
    let mut out = Vec::with_capacity(4096);
    out.push(TAG_COMPOUND);
    write_string_bytes(&mut out, root_name)?;
    write_payload(&mut out, value, 0)?;
    Ok(out)
}

fn read_bounded<R: Read>(decoder: R) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    decoder
        .take(MAX_DECOMPRESSED_BYTES as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("NBT 解压失败：{e}"))?;
    if out.len() > MAX_DECOMPRESSED_BYTES {
        return Err("NBT 解压后超出 64 MiB 安全限制".into());
    }
    Ok(out)
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn read_exact(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "NBT 偏移溢出".to_owned())?;
        if end > self.data.len() {
            return Err("NBT 数据意外截断".into());
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, String> {
        Ok(self.read_exact(1)?[0])
    }

    fn read_i8(&mut self) -> Result<i8, String> {
        Ok(self.read_u8()? as i8)
    }

    fn read_i16(&mut self) -> Result<i16, String> {
        let b = self.read_exact(2)?;
        Ok(i16::from_be_bytes([b[0], b[1]]))
    }

    fn read_u16(&mut self) -> Result<u16, String> {
        let b = self.read_exact(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn read_i32(&mut self) -> Result<i32, String> {
        let b = self.read_exact(4)?;
        Ok(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_i64(&mut self) -> Result<i64, String> {
        let b = self.read_exact(8)?;
        Ok(i64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_f32(&mut self) -> Result<f32, String> {
        let b = self.read_exact(4)?;
        Ok(f32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_f64(&mut self) -> Result<f64, String> {
        let b = self.read_exact(8)?;
        Ok(f64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_string_bytes(&mut self) -> Result<Vec<u8>, String> {
        let len = self.read_u16()? as usize;
        Ok(self.read_exact(len)?.to_vec())
    }

    fn read_payload(&mut self, tag: u8, depth: usize) -> Result<NbtValue, String> {
        if depth > MAX_DEPTH {
            return Err("NBT 嵌套深度超出限制".into());
        }
        match tag {
            TAG_BYTE => Ok(NbtValue::Byte(self.read_i8()?)),
            TAG_SHORT => Ok(NbtValue::Short(self.read_i16()?)),
            TAG_INT => Ok(NbtValue::Int(self.read_i32()?)),
            TAG_LONG => Ok(NbtValue::Long(self.read_i64()?)),
            TAG_FLOAT => Ok(NbtValue::Float(self.read_f32()?)),
            TAG_DOUBLE => Ok(NbtValue::Double(self.read_f64()?)),
            TAG_BYTE_ARRAY => {
                let len = self.read_i32()?;
                if len < 0 || len as usize > MAX_LIST_ITEMS {
                    return Err("NBT ByteArray 长度无效".into());
                }
                let raw = self.read_exact(len as usize)?;
                Ok(NbtValue::ByteArray(raw.iter().map(|&b| b as i8).collect()))
            }
            TAG_STRING => Ok(NbtValue::String(self.read_string_bytes()?)),
            TAG_LIST => {
                let elem_tag = self.read_u8()?;
                let len = self.read_i32()?;
                if len < 0 || len as usize > MAX_LIST_ITEMS {
                    return Err("NBT List 长度无效".into());
                }
                let count = len as usize;
                if elem_tag == TAG_END && count > 0 {
                    return Err("非空 NBT List 不能使用 TAG_End".into());
                }
                let mut items = Vec::with_capacity(count.min(1024));
                for _ in 0..count {
                    items.push(self.read_payload(elem_tag, depth + 1)?);
                }
                Ok(NbtValue::List {
                    tag: elem_tag,
                    items,
                })
            }
            TAG_COMPOUND => {
                let mut entries = Vec::new();
                loop {
                    let entry_tag = self.read_u8()?;
                    if entry_tag == TAG_END {
                        break;
                    }
                    let key = self.read_string_bytes()?;
                    let val = self.read_payload(entry_tag, depth + 1)?;
                    entries.push((key, val));
                }
                Ok(NbtValue::Compound(entries))
            }
            TAG_INT_ARRAY => {
                let len = self.read_i32()?;
                if len < 0 || len as usize > MAX_LIST_ITEMS {
                    return Err("NBT IntArray 长度无效".into());
                }
                let count = len as usize;
                let raw = self.read_exact(count * 4)?;
                let items = raw
                    .chunks_exact(4)
                    .map(|c| i32::from_be_bytes([c[0], c[1], c[2], c[3]]))
                    .collect();
                Ok(NbtValue::IntArray(items))
            }
            TAG_LONG_ARRAY => {
                let len = self.read_i32()?;
                if len < 0 || len as usize > MAX_LIST_ITEMS {
                    return Err("NBT LongArray 长度无效".into());
                }
                let count = len as usize;
                let raw = self.read_exact(count * 8)?;
                let items = raw
                    .chunks_exact(8)
                    .map(|c| i64::from_be_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]))
                    .collect();
                Ok(NbtValue::LongArray(items))
            }
            other => Err(format!("未知 NBT 标签类型：{other}")),
        }
    }
}

fn write_string_bytes(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), String> {
    let len = u16::try_from(bytes.len()).map_err(|_| "NBT 字符串过长".to_owned())?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

fn write_payload(out: &mut Vec<u8>, value: &NbtValue, depth: usize) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err("NBT 序列化嵌套深度超出限制".into());
    }
    match value {
        NbtValue::Byte(v) => out.push(*v as u8),
        NbtValue::Short(v) => out.extend_from_slice(&v.to_be_bytes()),
        NbtValue::Int(v) => out.extend_from_slice(&v.to_be_bytes()),
        NbtValue::Long(v) => out.extend_from_slice(&v.to_be_bytes()),
        NbtValue::Float(v) => out.extend_from_slice(&v.to_be_bytes()),
        NbtValue::Double(v) => out.extend_from_slice(&v.to_be_bytes()),
        NbtValue::ByteArray(items) => {
            let len = i32::try_from(items.len()).map_err(|_| "ByteArray 过长")?;
            out.extend_from_slice(&len.to_be_bytes());
            out.extend(items.iter().map(|&v| v as u8));
        }
        NbtValue::String(bytes) => write_string_bytes(out, bytes)?,
        NbtValue::List { tag, items } => {
            let elem_tag = if items.is_empty() {
                *tag
            } else {
                items[0].tag()
            };
            out.push(elem_tag);
            let len = i32::try_from(items.len()).map_err(|_| "List 过长")?;
            out.extend_from_slice(&len.to_be_bytes());
            for item in items {
                if item.tag() != elem_tag {
                    return Err("NBT List 元素类型不一致".into());
                }
                write_payload(out, item, depth + 1)?;
            }
        }
        NbtValue::Compound(entries) => {
            for (k, v) in entries {
                out.push(v.tag());
                write_string_bytes(out, k)?;
                write_payload(out, v, depth + 1)?;
            }
            out.push(TAG_END);
        }
        NbtValue::IntArray(items) => {
            let len = i32::try_from(items.len()).map_err(|_| "IntArray 过长")?;
            out.extend_from_slice(&len.to_be_bytes());
            for &v in items {
                out.extend_from_slice(&v.to_be_bytes());
            }
        }
        NbtValue::LongArray(items) => {
            let len = i32::try_from(items.len()).map_err(|_| "LongArray 过长")?;
            out.extend_from_slice(&len.to_be_bytes());
            for &v in items {
                out.extend_from_slice(&v.to_be_bytes());
            }
        }
    }
    Ok(())
}
