//! The capital height of an installed font, read from the font file.

use std::path::{Path, PathBuf};

const MAX_DEPTH: usize = 6;
const MAX_FILES: usize = 20_000;
const MAX_BYTES: u64 = 64 << 20;

/// The folders the system and the user keep fonts in.
pub(super) fn system_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = [
        "/usr/share/fonts",
        "/usr/local/share/fonts",
        "/Library/Fonts",
        "/System/Library/Fonts",
    ]
    .iter()
    .map(PathBuf::from)
    .collect();
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        for below in [".fonts", ".local/share/fonts", "Library/Fonts"] {
            dirs.push(home.join(below));
        }
    }
    if let Some(windows) = std::env::var_os("WINDIR") {
        dirs.push(PathBuf::from(windows).join("Fonts"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join("Microsoft/Windows/Fonts"));
    }
    dirs
}

/// Capital height over units per em of the font family `family` found under `dirs`, its bold
/// face for `bold` where it has one.
pub(super) fn capital_ratio(dirs: &[PathBuf], family: &str, bold: bool) -> Option<f64> {
    let wanted = plain(family);
    if wanted.is_empty() {
        return None;
    }
    let mut files = Vec::new();
    for dir in dirs {
        list(dir, 0, &mut files);
    }
    // Files are usually named after their family: those are read first.
    let start: String = wanted.chars().take(4).collect();
    files.sort_by_key(|file| {
        let named = file
            .file_stem()
            .is_some_and(|stem| plain(&stem.to_string_lossy()).starts_with(&start));
        (!named, file.clone())
    });
    let mut other_face = None;
    for file in files {
        if std::fs::metadata(&file).map_or(true, |data| data.len() > MAX_BYTES) {
            continue;
        }
        let Ok(bytes) = std::fs::read(&file) else {
            continue;
        };
        for index in 0..ttf_parser::fonts_in_collection(&bytes).unwrap_or(1) {
            let Ok(face) = ttf_parser::Face::parse(&bytes, index) else {
                continue;
            };
            if !names_family(&face, &wanted) {
                continue;
            }
            let Some(ratio) = ratio(&face) else {
                continue;
            };
            if face.is_bold() == bold && !face.is_italic() {
                return Some(ratio);
            }
            other_face.get_or_insert(ratio);
        }
    }
    other_face
}

/// The `OS/2` capital height, else the top of the letter H, over the units per em.
fn ratio(face: &ttf_parser::Face<'_>) -> Option<f64> {
    let cap = face
        .capital_height()
        .filter(|cap| *cap > 0)
        .or_else(|| {
            let glyph = face.glyph_index('H')?;
            Some(face.glyph_bounding_box(glyph)?.y_max)
        })
        .filter(|cap| *cap > 0)?;
    Some(f64::from(cap) / f64::from(face.units_per_em()))
}

fn names_family(face: &ttf_parser::Face<'_>, wanted: &str) -> bool {
    face.names().into_iter().any(|name| {
        matches!(
            name.name_id,
            ttf_parser::name_id::FAMILY
                | ttf_parser::name_id::TYPOGRAPHIC_FAMILY
                | ttf_parser::name_id::FULL_NAME
        ) && name.to_string().is_some_and(|name| plain(&name) == wanted)
    })
}

/// A name without case, spaces and punctuation.
fn plain(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn list(dir: &Path, depth: usize, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if files.len() >= MAX_FILES {
            return;
        }
        let path = entry.path();
        if path.is_dir() {
            if depth < MAX_DEPTH {
                list(&path, depth + 1, files);
            }
        } else if path.extension().is_some_and(|extension| {
            ["ttf", "otf", "ttc"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        }) {
            files.push(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A font with a family name, units per em and capital height, and no glyphs.
    fn font(family: &str, units: u16, cap: i16) -> Vec<u8> {
        let mut head = vec![0; 54];
        head[..4].copy_from_slice(&[0, 1, 0, 0]);
        head[18..20].copy_from_slice(&units.to_be_bytes());
        let mut hhea = vec![0; 36];
        hhea[..4].copy_from_slice(&[0, 1, 0, 0]);
        let maxp = vec![0, 0, 0x50, 0, 0, 1];
        let mut os2 = vec![0; 96];
        os2[..2].copy_from_slice(&2u16.to_be_bytes());
        os2[88..90].copy_from_slice(&cap.to_be_bytes());
        let utf16: Vec<u8> = family.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let mut name = Vec::new();
        for value in [0, 1, 18, 3, 1, 0x409, 1, utf16.len() as u16, 0] {
            name.extend(u16::to_be_bytes(value));
        }
        name.extend(utf16);
        let tables: [(&[u8; 4], Vec<u8>); 5] = [
            (b"OS/2", os2),
            (b"head", head),
            (b"hhea", hhea),
            (b"maxp", maxp),
            (b"name", name),
        ];
        let mut out = vec![0, 1, 0, 0, 0, 5, 0, 0, 0, 0, 0, 0];
        let mut at = out.len() + 16 * tables.len();
        for (tag, table) in &tables {
            out.extend(*tag);
            out.extend([0; 4]);
            out.extend((at as u32).to_be_bytes());
            out.extend((table.len() as u32).to_be_bytes());
            at += table.len();
        }
        for (_, table) in tables {
            out.extend(table);
        }
        out
    }

    #[test]
    fn the_capital_height_is_read_from_the_named_family() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.ttf"), font("Test Sans", 1000, 700)).unwrap();
        std::fs::write(dir.path().join("b.ttf"), font("Other", 2000, 1200)).unwrap();
        std::fs::write(dir.path().join("broken.ttf"), b"not a font").unwrap();
        let dirs = [dir.path().to_path_buf()];
        assert_eq!(capital_ratio(&dirs, "test sans", true), Some(0.7));
        assert_eq!(capital_ratio(&dirs, "Other", false), Some(0.6));
        assert_eq!(capital_ratio(&dirs, "Absent", false), None);
    }
}
