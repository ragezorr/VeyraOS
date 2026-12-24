//! Deliberately constrained classic ZIP reader. Paths are data, never filesystem input
//! until validated component-by-component. No shells, external extractors or recursive archives.
use flate2::{Decompress, FlushDecompress, Status};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

pub const INPUT_CAP: usize = 8 * 1024 * 1024;
const OUTPUT_CAP: usize = 32 * 1024 * 1024;
const MEMBER_CAP: usize = 8 * 1024 * 1024;
const NODES: usize = 256;
const DEPTH: usize = 16;
const RATIO: usize = 200;

type Checked<T> = Result<T, ()>;

#[derive(Clone)]
struct Member {
    method: u16,
    bytes: Range<usize>,
    size: usize,
    crc: u32,
}
pub struct Archive {
    data: Vec<u8>,
    nodes: BTreeMap<Vec<String>, Option<Member>>,
    pub total: usize,
}
pub struct Listed {
    pub lines: Vec<String>,
    pub total: usize,
    pub offset: usize,
}

fn sl(b: &[u8], pos: usize, n: usize) -> Checked<&[u8]> {
    b.get(pos..pos.checked_add(n).ok_or(())?).ok_or(())
}
fn u16le(b: &[u8], i: usize) -> Checked<u16> {
    Ok(u16::from_le_bytes(sl(b, i, 2)?.try_into().map_err(|_| ())?))
}
fn u32le(b: &[u8], i: usize) -> Checked<u32> {
    Ok(u32::from_le_bytes(sl(b, i, 4)?.try_into().map_err(|_| ())?))
}
fn name(raw: &[u8]) -> Checked<(Vec<String>, bool)> {
    let text = std::str::from_utf8(raw).map_err(|_| ())?;
    if text.len() > 768 || text.is_empty() {
        return Err(());
    }
    let dir = text.ends_with('/');
    let value = text.strip_suffix('/').unwrap_or(text);
    let mut parts = Vec::new();
    for s in value.split('/') {
        if parts.len() == DEPTH
            || s.is_empty()
            || s == "."
            || s == ".."
            || s.len() > 255
            || s.contains([':', '\\'])
            || s.starts_with(".veyra-")
            || s.chars().any(|c| {
                c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
        {
            return Err(());
        }
        parts.push(s.to_owned());
    }
    Ok((parts, dir))
}
fn extras(mut b: &[u8]) -> Checked<()> {
    // Only benign timestamps and Unix uid/gid metadata; never apply either.
    while !b.is_empty() {
        let tag = u16le(b, 0)?;
        let n = u16le(b, 2)? as usize;
        if !matches!(tag, 0x5455 | 0x7875 | 0x000a) {
            return Err(());
        }
        b = b.get(4 + n..).ok_or(())?;
    }
    Ok(())
}
impl Archive {
    pub fn parse(data: Vec<u8>) -> Checked<Self> {
        if data.len() > INPUT_CAP || data.len() < 22 {
            return Err(());
        }
        // No archive comments, multi-disk, ZIP64 or appended data in this MVP.
        let e = data.len() - 22;
        if sl(&data, e, 4)? != b"PK\x05\x06"
            || u16le(&data, e + 20)? != 0
            || u32le(&data, e + 4)? != 0
        {
            return Err(());
        }
        let count = u16le(&data, e + 10)? as usize;
        if count > NODES || count != u16le(&data, e + 8)? as usize {
            return Err(());
        }
        let start = u32le(&data, e + 16)? as usize;
        if start.checked_add(u32le(&data, e + 12)? as usize) != Some(e) {
            return Err(());
        }
        let central = sl(&data, start, e - start)?;
        let local = &data[..start];
        let mut pos = 0;
        let mut ranges = Vec::new();
        let mut explicit = BTreeSet::new();
        let mut nodes: BTreeMap<Vec<String>, Option<Member>> = BTreeMap::new();
        let mut total = 0usize;
        for _ in 0..count {
            let h = sl(central, pos, 46)?;
            if &h[..4] != b"PK\x01\x02" || u16le(h, 6)? > 20 || u16le(h, 34)? != 0 {
                return Err(());
            }
            let flags = u16le(h, 8)?;
            let method = u16le(h, 10)?;
            let crc = u32le(h, 16)?;
            let packed = u32le(h, 20)? as usize;
            let size = u32le(h, 24)? as usize;
            if !matches!(method, 0 | 8)
                || flags & !(0x800 | if method == 8 { 6 } else { 0 }) != 0
                || size > MEMBER_CAP
                || packed > INPUT_CAP
                || (method == 0 && size != packed)
                || size > 4096usize.max(packed.saturating_mul(RATIO))
            {
                return Err(());
            }
            total = total.checked_add(size).ok_or(())?;
            if total > OUTPUT_CAP {
                return Err(());
            }
            let n = u16le(h, 28)? as usize;
            let x = u16le(h, 30)? as usize;
            let c = u16le(h, 32)? as usize;
            pos += 46;
            let raw = sl(central, pos, n)?;
            let (path, directory) = name(raw)?;
            extras(sl(central, pos + n, x)?)?;
            sl(central, pos + n + x, c)?;
            pos += n + x + c;
            let attrs = u32le(h, 38)?;
            let kind = (attrs >> 16) & 0xf000;
            if !matches!(h[5], 0 | 3 | 10 | 19)
                || !matches!(kind, 0 | 0x4000 | 0x8000)
                || (kind == 0x4000 && !directory)
                || (kind == 0x8000 && directory)
                || attrs & 0x408 != 0
                || (attrs & 0x10 != 0 && !directory)
                || (directory && (size != 0 || packed != 0 || crc != 0 || method != 0))
            {
                return Err(());
            }
            let off = u32le(h, 42)? as usize;
            let lh = sl(local, off, 30)?;
            if &lh[..4] != b"PK\x03\x04" || lh[4..10] != h[6..12] || lh[14..26] != h[16..28] {
                return Err(());
            }
            let ln = u16le(lh, 26)? as usize;
            let lx = u16le(lh, 28)? as usize;
            if sl(local, off + 30, ln)? != raw {
                return Err(());
            }
            extras(sl(local, off + 30 + ln, lx)?)?;
            let first = off + 30 + ln + lx;
            sl(local, first, packed)?;
            ranges.push((off, first + packed));
            if !explicit.insert(path.clone()) {
                return Err(());
            }
            for depth in 1..path.len() {
                if nodes.entry(path[..depth].to_vec()).or_default().is_some() {
                    return Err(());
                }
            }
            if !directory && nodes.contains_key(&path) {
                return Err(());
            }
            nodes.insert(
                path,
                (!directory).then_some(Member {
                    method,
                    bytes: first..first + packed,
                    size,
                    crc,
                }),
            );
            if nodes.len() > NODES {
                return Err(());
            }
        }
        ranges.sort_unstable();
        let mut next = 0;
        for (begin, end) in ranges {
            if begin != next {
                return Err(());
            }
            next = end;
        }
        if pos != central.len() || next != start {
            return Err(());
        }
        Ok(Self { data, nodes, total })
    }
    pub fn listing(&self) -> Listed {
        let lines = self
            .nodes
            .iter()
            .map(|(p, m)| format!("{}{}", p.join("/"), if m.is_none() { "/" } else { "" }))
            .collect();
        Listed {
            lines,
            total: self.total,
            offset: 0,
        }
    }
    pub fn unpack(self) -> Checked<BTreeMap<Vec<String>, Option<Vec<u8>>>> {
        let mut result = BTreeMap::new();
        for (path, member) in self.nodes {
            let bytes = if let Some(m) = member {
                let packed = &self.data[m.bytes];
                let bytes = if m.method == 0 {
                    packed.to_vec()
                } else {
                    let mut out = vec![0; m.size + 1];
                    let mut codec = Decompress::new(false);
                    let status = codec
                        .decompress(packed, &mut out, FlushDecompress::Finish)
                        .map_err(|_| ())?;
                    if status != Status::StreamEnd
                        || codec.total_in() != packed.len() as u64
                        || codec.total_out() != m.size as u64
                    {
                        return Err(());
                    }
                    out.truncate(m.size);
                    out
                };
                if crc32fast::hash(&bytes) != m.crc {
                    return Err(());
                }
                Some(bytes)
            } else {
                None
            };
            result.insert(path, bytes);
        }
        Ok(result)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use flate2::{Compression, write::DeflateEncoder};
    use std::io::Write;

    /// An ordinary single-member fixture; the independent GUI suite writes
    /// its archives with the Python standard library (ZIP_STORED/ZIP_DEFLATED).
    pub(crate) fn sample(method: u16) -> (Vec<u8>, Vec<u8>) {
        let original = b"Veyra archive sample\n".repeat(30);
        let compressed = if method == 8 {
            let mut z = DeflateEncoder::new(Vec::new(), Compression::fast());
            z.write_all(&original).unwrap();
            z.finish().unwrap()
        } else {
            original.clone()
        };
        let path = "Пример/readme.txt".as_bytes();
        let mut b = b"PK\x03\x04".to_vec();
        for x in [20u16, 0x800, method, 0, 0] {
            b.extend(x.to_le_bytes());
        }
        let c = crc32fast::hash(&original);
        for x in [c, compressed.len() as u32, original.len() as u32] {
            b.extend(x.to_le_bytes());
        }
        b.extend((path.len() as u16).to_le_bytes());
        b.extend([0; 2]);
        b.extend(path);
        b.extend(compressed);
        let len = b.len() as u32;
        let mut central = b"PK\x01\x02".to_vec();
        central.extend([20, 3]);
        central.extend(&b[4..30]);
        central.extend([0; 10]);
        central.extend(0u32.to_le_bytes());
        central.extend(path);
        let size = central.len() as u32;
        b.extend(central);
        b.extend(b"PK\x05\x06");
        b.extend([0; 4]);
        b.extend([1, 0, 1, 0]);
        b.extend(size.to_le_bytes());
        b.extend(len.to_le_bytes());
        b.extend([0; 2]);
        (b, original)
    }

    #[test]
    fn zip_stored_and_deflated_roundtrip_and_implicit_parent() {
        for method in [0, 8] {
            let (zip, original) = sample(method);
            let archive = Archive::parse(zip).unwrap();
            let l = archive.listing();
            assert_eq!(l.total, original.len());
            assert_eq!(l.lines, ["Пример/", "Пример/readme.txt"]);
            assert_eq!(
                archive.unpack().unwrap()[&vec!["Пример".into(), "readme.txt".into()]],
                Some(original)
            );
        }
    }

    #[test]
    fn zip_limits_and_component_policy() {
        for name in [
            "/absolute",
            "a/../b",
            "./p",
            "a//b",
            "C:/tmp",
            "a\\b",
            "dir/.veyra-stage",
            "line\nbreak",
            "x/\u{202e}abc",
            "",
        ] {
            assert!(super::name(name.as_bytes()).is_err());
        }
        assert!(super::name("x/Фото 1.png".as_bytes()).is_ok());
        assert!(super::name("q/".repeat(17).as_bytes()).is_err());
        assert!(Archive::parse(vec![0; INPUT_CAP + 1]).is_err());
        assert!(Archive::parse(b"ordinary text".to_vec()).is_err());
    }
    #[test]
    fn zip_truncated_input_or_corrupted_stored_bytes_are_not_extracted() {
        let (mut zip, _) = sample(0);
        assert!(Archive::parse(zip[..zip.len() - 1].to_vec()).is_err());
        let data = 30 + "Пример/readme.txt".len();
        zip[data] ^= 1;
        assert!(Archive::parse(zip).unwrap().unpack().is_err());
    }
}
