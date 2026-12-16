//! ZIP directory bounds checked before the ZIP library allocates its member table.

use std::io::{Read, Seek};

const MAX_DIRECTORY_BYTES: u64 = 16 << 20;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    Members,
    DirectorySize,
    Unreadable,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Members => "The ZIP member count exceeds the reader limit. Choose a smaller archive or export it again.",
            Self::DirectorySize => "The ZIP directory exceeds the 16 MiB size limit. Choose a smaller archive or export it again.",
            Self::Unreadable => "The ZIP directory could not be read within its limits. Export the archive again.",
        })
    }
}

pub(crate) fn open<R: Read + Seek>(
    mut file: R,
    max_members: usize,
) -> Result<zip::ZipArchive<R>, Refusal> {
    let (members, bytes, offset, length) =
        archive_directory(&mut file).ok_or(Refusal::Unreadable)?;
    if members > max_members as u64 {
        return Err(Refusal::Members);
    }
    if bytes > MAX_DIRECTORY_BYTES {
        return Err(Refusal::DirectorySize);
    }
    if offset.checked_add(bytes).is_none_or(|end| end > length) {
        return Err(Refusal::Unreadable);
    }
    let archive = zip::ZipArchive::new(file).map_err(|_| Refusal::Unreadable)?;
    if archive.len() > max_members {
        return Err(Refusal::Members);
    }
    Ok(archive)
}

fn archive_directory<R: Read + std::io::Seek>(file: &mut R) -> Option<(u64, u64, u64, u64)> {
    use std::io::SeekFrom;
    let length = file.seek(SeekFrom::End(0)).ok()?;
    // Bound directory allocation, including ZIP64's extensible record, before zip reads it.
    let tail_len = length.min(65_633);
    file.seek(SeekFrom::End(-i64::try_from(tail_len).ok()?))
        .ok()?;
    let mut tail = vec![0; usize::try_from(tail_len).ok()?];
    file.read_exact(&mut tail).ok()?;
    let start = tail.windows(4).rposition(|w| w == b"PK\x05\x06")?;
    let end = tail.get(start..)?;
    let word = |offset: usize| -> Option<u16> {
        Some(u16::from_le_bytes(
            end.get(offset..offset + 2)?.try_into().ok()?,
        ))
    };
    let dword = |offset: usize| -> Option<u32> {
        Some(u32::from_le_bytes(
            end.get(offset..offset + 4)?.try_into().ok()?,
        ))
    };
    if end.len() != 22 + usize::from(word(20)?) || word(4)? != 0 || word(6)? != 0 {
        return None;
    }
    let locator = start
        .checked_sub(20)
        .and_then(|offset| tail.get(offset..start));
    let (members, directory_bytes, directory_offset) =
        if let Some(locator) = locator.filter(|l| l.starts_with(b"PK\x06\x07")) {
            let disk = u32::from_le_bytes(locator.get(4..8)?.try_into().ok()?);
            let offset = u64::from_le_bytes(locator.get(8..16)?.try_into().ok()?);
            let disks = u32::from_le_bytes(locator.get(16..20)?.try_into().ok()?);
            if disk != 0 || disks != 1 || offset.checked_add(56)? > length {
                return None;
            }
            file.seek(SeekFrom::Start(offset)).ok()?;
            let mut record = [0; 56];
            file.read_exact(&mut record).ok()?;
            if !record.starts_with(b"PK\x06\x06") {
                return None;
            }
            let value = |at: usize| -> Option<u64> {
                Some(u64::from_le_bytes(record.get(at..at + 8)?.try_into().ok()?))
            };
            let size = value(4)?;
            if size > MAX_DIRECTORY_BYTES {
                return Some((0, size, 0, length));
            }
            if size < 44
                || offset.checked_add(12)?.checked_add(size)? > length
                || record.get(16..24)? != [0; 8]
                || value(24)? != value(32)?
            {
                return None;
            }
            (value(32)?, value(40)?, value(48)?)
        } else {
            if word(8)? != word(10)? {
                return None;
            }
            (
                u64::from(word(10)?),
                u64::from(dword(12)?),
                u64::from(dword(16)?),
            )
        };
    Some((members, directory_bytes, directory_offset, length))
}

#[cfg(test)]
pub(crate) fn declared_directory(members: u16, size: u32) -> Vec<u8> {
    // Synthetic EOCD only: no member table or payload exists to allocate or read.
    let mut bytes = b"PK\x05\x06\0\0\0\0".to_vec();
    bytes.extend_from_slice(&members.to_le_bytes());
    bytes.extend_from_slice(&members.to_le_bytes());
    bytes.extend_from_slice(&size.to_le_bytes());
    bytes.extend_from_slice(&[0; 6]);
    bytes
}
