//! Icon images stored in a Portable Executable's resource directory.
//!
//! Editor CLIs on Windows are often `.cmd` shims. The picture lives in the
//! real executable those shims launch (`Code.exe`, `Cursor.exe`, `zed.exe`).
//! Reading that resource is portable, so the same bytes can be checked on
//! any host.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const MAX_SECTION: usize = 8 * 1024 * 1024;
const MAX_IMAGE: usize = 2 * 1024 * 1024;

/// PNG bytes for the best icon in the PE at `path`, or `None` when the file
/// is not a PE or has no icon resource.
pub(super) fn png_from_pe_path(path: &Path) -> Option<Vec<u8>> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut magic = [0u8; 2];
    file.read_exact(&mut magic).ok()?;
    if &magic != b"MZ" {
        return None;
    }
    file.seek(SeekFrom::Start(0)).ok()?;
    png_from_pe_reader(&mut file)
}

#[cfg(test)]
pub(super) fn png_from_pe(bytes: &[u8]) -> Option<Vec<u8>> {
    png_from_pe_reader(&mut std::io::Cursor::new(bytes))
}

fn png_from_pe_reader(reader: &mut impl ReadSeek) -> Option<Vec<u8>> {
    let dos = read_at(reader, 0, 0x40)?;
    if &dos[0..2] != b"MZ" {
        return None;
    }
    let e_lfanew = u32::from_le_bytes(dos[0x3C..0x40].try_into().ok()?) as u64;
    if e_lfanew > 1_000_000 {
        return None;
    }
    let pe = read_at(reader, e_lfanew, 24)?;
    if &pe[0..4] != b"PE\0\0" {
        return None;
    }
    let sections = u16::from_le_bytes(pe[6..8].try_into().ok()?) as usize;
    let optional_size = u16::from_le_bytes(pe[20..22].try_into().ok()?) as u64;
    if sections == 0 || sections > 96 || optional_size < 96 {
        return None;
    }
    let optional = read_at(reader, e_lfanew + 24, optional_size as usize)?;
    let magic = u16::from_le_bytes(optional[0..2].try_into().ok()?);
    let (dir_at, dir_count_at) = match magic {
        0x10B => (96usize, 92usize),
        0x20B => (112usize, 108usize),
        _ => return None,
    };
    if optional.len() < dir_at + 24 {
        return None;
    }
    let dir_count = u32::from_le_bytes(optional[dir_count_at..dir_count_at + 4].try_into().ok()?);
    if dir_count < 3 {
        return None;
    }
    let res_rva = u32::from_le_bytes(optional[dir_at + 16..dir_at + 20].try_into().ok()?);
    let res_size = u32::from_le_bytes(optional[dir_at + 20..dir_at + 24].try_into().ok()?);
    if res_rva == 0 {
        return None;
    }

    let section_table = e_lfanew + 24 + optional_size;
    let mut container: Option<Section> = None;
    for index in 0..sections {
        let raw = read_at(reader, section_table + index as u64 * 40, 40)?;
        let section = Section {
            virtual_size: u32::from_le_bytes(raw[8..12].try_into().ok()?),
            virtual_address: u32::from_le_bytes(raw[12..16].try_into().ok()?),
            raw_size: u32::from_le_bytes(raw[16..20].try_into().ok()?),
            raw_ptr: u32::from_le_bytes(raw[20..24].try_into().ok()?),
        };
        let span = section.virtual_size.max(section.raw_size);
        if res_rva >= section.virtual_address
            && res_rva < section.virtual_address.saturating_add(span)
        {
            container = Some(section);
            break;
        }
    }
    let section = container?;
    let base = (res_rva - section.virtual_address) as usize;
    // Icon bytes sit in the same section as the directory. The directory's
    // declared size and the section's raw size can disagree; read whichever
    // span is larger, capped so a hostile header cannot pull in the file.
    let declared = base.saturating_add(res_size as usize);
    let len = (section.raw_size as usize).max(declared).min(MAX_SECTION);
    if len <= base {
        return None;
    }
    let section_bytes = read_at(reader, section.raw_ptr as u64, len)?;
    let icons = icons_in_resources(&section_bytes, base, section.virtual_address)?;
    best_png(icons)
}

struct Section {
    virtual_size: u32,
    virtual_address: u32,
    raw_size: u32,
    raw_ptr: u32,
}

struct IconImage {
    width: u8,
    height: u8,
    planes: u16,
    bit_count: u16,
    bytes: Vec<u8>,
}

fn icons_in_resources(section: &[u8], base: usize, section_va: u32) -> Option<Vec<IconImage>> {
    let mut images = std::collections::HashMap::<u16, Vec<u8>>::new();
    let type_icon = find_child(section, base, RT_ICON)?;
    if let Some(dir) = child_dir(type_icon, base) {
        for name in entries(section, dir)? {
            if name.named {
                continue;
            }
            let Some((rva, size)) = leaf_data(section, name, base) else {
                continue;
            };
            let Some(bytes) = image_bytes(section, section_va, rva, size) else {
                continue;
            };
            images.insert((name.id_or_name & 0xFFFF) as u16, bytes);
        }
    }

    let mut described = Vec::new();
    if let Some(group_type) = find_child(section, base, RT_GROUP_ICON)
        && let Some(dir) = child_dir(group_type, base)
        && let Some(group) = entries(section, dir)?
            .into_iter()
            .find(|entry| !entry.named)
        && let Some((rva, size)) = leaf_data(section, group, base)
        && let Some(bytes) = image_bytes(section, section_va, rva, size)
    {
        described = group_entries(&bytes);
    }

    if described.is_empty() {
        return Some(
            images
                .into_values()
                .map(|bytes| IconImage {
                    width: 0,
                    height: 0,
                    planes: 1,
                    bit_count: 32,
                    bytes,
                })
                .collect(),
        );
    }
    Some(
        described
            .into_iter()
            .filter_map(|entry| {
                let bytes = images.get(&entry.id)?.clone();
                Some(IconImage {
                    width: entry.width,
                    height: entry.height,
                    planes: entry.planes,
                    bit_count: entry.bit_count,
                    bytes,
                })
            })
            .collect(),
    )
}

struct GroupEntry {
    width: u8,
    height: u8,
    planes: u16,
    bit_count: u16,
    id: u16,
}

fn group_entries(bytes: &[u8]) -> Vec<GroupEntry> {
    if bytes.len() < 6 {
        return Vec::new();
    }
    let count = u16::from_le_bytes(bytes[4..6].try_into().unwrap_or([0, 0])) as usize;
    let mut entries = Vec::new();
    for index in 0..count.min(64) {
        let at = 6 + index * 14;
        let Some(entry) = bytes.get(at..at + 14) else {
            break;
        };
        entries.push(GroupEntry {
            width: entry[0],
            height: entry[1],
            planes: u16::from_le_bytes(entry[4..6].try_into().unwrap_or([1, 0])),
            bit_count: u16::from_le_bytes(entry[6..8].try_into().unwrap_or([32, 0])),
            id: u16::from_le_bytes(entry[12..14].try_into().unwrap_or([0, 0])),
        });
    }
    entries
}

#[derive(Clone, Copy)]
struct DirEntry {
    id_or_name: u32,
    offset: u32,
    named: bool,
}

fn entries(section: &[u8], dir: usize) -> Option<Vec<DirEntry>> {
    let named = u16::from_le_bytes(section.get(dir + 12..dir + 14)?.try_into().ok()?) as usize;
    let ids = u16::from_le_bytes(section.get(dir + 14..dir + 16)?.try_into().ok()?) as usize;
    let count = named + ids;
    if count > 64 || dir + 16 + count * 8 > section.len() {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        let at = dir + 16 + index * 8;
        out.push(DirEntry {
            id_or_name: u32::from_le_bytes(section[at..at + 4].try_into().ok()?),
            offset: u32::from_le_bytes(section[at + 4..at + 8].try_into().ok()?),
            named: index < named,
        });
    }
    Some(out)
}

fn find_child(section: &[u8], dir: usize, id: u16) -> Option<DirEntry> {
    entries(section, dir)?
        .into_iter()
        .find(|entry| !entry.named && (entry.id_or_name & 0xFFFF) as u16 == id)
}

fn child_dir(entry: DirEntry, root: usize) -> Option<usize> {
    (entry.offset & 0x8000_0000 != 0).then_some(root + (entry.offset & 0x7FFF_FFFF) as usize)
}

fn leaf_data(section: &[u8], entry: DirEntry, root: usize) -> Option<(u32, u32)> {
    if let Some(dir) = child_dir(entry, root) {
        let lang = entries(section, dir)?.into_iter().next()?;
        if let Some(data) = data_entry(section, lang, root) {
            return Some(data);
        }
        let nested = child_dir(lang, root)?;
        let leaf = entries(section, nested)?.into_iter().next()?;
        return data_entry(section, leaf, root);
    }
    data_entry(section, entry, root)
}

fn data_entry(section: &[u8], entry: DirEntry, root: usize) -> Option<(u32, u32)> {
    if entry.offset & 0x8000_0000 != 0 {
        return None;
    }
    let at = root + entry.offset as usize;
    let rva = u32::from_le_bytes(section.get(at..at + 4)?.try_into().ok()?);
    let size = u32::from_le_bytes(section.get(at + 4..at + 8)?.try_into().ok()?);
    (size > 0 && size as usize <= MAX_IMAGE).then_some((rva, size))
}

fn image_bytes(section: &[u8], section_va: u32, rva: u32, size: u32) -> Option<Vec<u8>> {
    let size = size as usize;
    if rva < section_va {
        return None;
    }
    let index = (rva - section_va) as usize;
    section.get(index..index + size).map(|bytes| bytes.to_vec())
}

fn best_png(icons: Vec<IconImage>) -> Option<Vec<u8>> {
    let mut best: Option<(i32, Vec<u8>)> = None;
    for icon in icons {
        let Some(png) = decode_icon_image(
            &icon.bytes,
            icon.width,
            icon.height,
            icon.planes,
            icon.bit_count,
        ) else {
            continue;
        };
        let side = if icon.width == 0 {
            256
        } else {
            icon.width as i32
        };
        let mut score = 1_000 - (side - 64).abs();
        if icon.bytes.starts_with(b"\x89PNG") {
            score += 100;
        }
        if best.as_ref().is_none_or(|(current, _)| score > *current) {
            best = Some((score, png));
        }
    }
    best.map(|(_, png)| png)
}

fn decode_icon_image(
    data: &[u8],
    width: u8,
    height: u8,
    planes: u16,
    bit_count: u16,
) -> Option<Vec<u8>> {
    if data.starts_with(b"\x89PNG") {
        return raster_png(data);
    }
    if let Some(png) = png_from_32bpp_dib(data) {
        return Some(png);
    }
    let ico = ico_wrap(width, height, planes, bit_count, data);
    raster_png(&ico)
}

/// A 32-bit device-independent bitmap, the form older executables store.
fn png_from_32bpp_dib(dib: &[u8]) -> Option<Vec<u8>> {
    if dib.len() < 40 {
        return None;
    }
    let header = u32::from_le_bytes(dib[0..4].try_into().ok()?) as usize;
    if header < 40 || dib.len() < header {
        return None;
    }
    let width = i32::from_le_bytes(dib[4..8].try_into().ok()?);
    let height_raw = i32::from_le_bytes(dib[8..12].try_into().ok()?);
    let bpp = u16::from_le_bytes(dib[14..16].try_into().ok()?);
    if width <= 0 || width > 1024 || height_raw == 0 || bpp != 32 {
        return None;
    }
    let top_down = height_raw < 0;
    let abs_h = height_raw.unsigned_abs() as usize;
    // Icon DIBs store the XOR bitmap and the AND mask, so the header height
    // is twice the picture. A negative height is already a single top-down image.
    let height = if top_down || abs_h % 2 != 0 {
        abs_h
    } else {
        abs_h / 2
    };
    if height == 0 || height > 1024 {
        return None;
    }
    let width = width as usize;
    let row = width * 4;
    let pixels = header;
    if dib.len() < pixels + row * height {
        return None;
    }
    let mut rgba = vec![0u8; width * height * 4];
    let mut opaque = false;
    for y in 0..height {
        let src_y = if top_down { y } else { height - 1 - y };
        let src = pixels + src_y * row;
        let dst = y * row;
        for x in 0..width {
            let s = src + x * 4;
            let d = dst + x * 4;
            rgba[d] = dib[s + 2];
            rgba[d + 1] = dib[s + 1];
            rgba[d + 2] = dib[s];
            rgba[d + 3] = dib[s + 3];
            opaque |= dib[s + 3] != 0;
        }
    }
    if !opaque {
        for pixel in rgba.chunks_exact_mut(4) {
            if pixel[0] | pixel[1] | pixel[2] != 0 {
                pixel[3] = 255;
            }
        }
    }
    encode_rgba(width as u32, height as u32, &rgba)
}

fn ico_wrap(width: u8, height: u8, planes: u16, bit_count: u16, image: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(22 + image.len());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.push(width);
    out.push(height);
    out.push(0);
    out.push(0);
    out.extend_from_slice(&planes.to_le_bytes());
    out.extend_from_slice(&bit_count.to_le_bytes());
    out.extend_from_slice(&(image.len() as u32).to_le_bytes());
    out.extend_from_slice(&22u32.to_le_bytes());
    out.extend_from_slice(image);
    out
}

pub(super) fn raster_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let image = image::load_from_memory(bytes).ok()?;
    let image = if image.width() > 64 || image.height() > 64 {
        image.thumbnail(64, 64)
    } else {
        image
    };
    let mut out = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .ok()?;
    Some(out)
}

pub(super) fn encode_rgba(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let image = image::RgbaImage::from_raw(width, height, rgba.to_vec())?;
    raster_png_image(&image::DynamicImage::ImageRgba8(image))
}

fn raster_png_image(image: &image::DynamicImage) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .ok()?;
    Some(out)
}

trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

fn read_at(reader: &mut impl ReadSeek, offset: u64, len: usize) -> Option<Vec<u8>> {
    if len == 0 || len > MAX_SECTION + 4096 {
        return None;
    }
    reader.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).ok()?;
    Some(buf)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use image::GenericImageView;

    pub(crate) fn solid_png(color: [u8; 4]) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(4, 4, image::Rgba(color));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    pub(crate) fn pe_with_png_icon(png: &[u8]) -> Vec<u8> {
        let resources = resource_directory(png);
        let e_lfanew = 0x80u32;
        let optional_size = 224u32;
        let optional_at = e_lfanew + 24;
        let section_at = optional_at + optional_size;
        let mut file = vec![0u8; 0x200];
        file[0] = b'M';
        file[1] = b'Z';
        file[0x3C..0x40].copy_from_slice(&e_lfanew.to_le_bytes());
        file[e_lfanew as usize..e_lfanew as usize + 4].copy_from_slice(b"PE\0\0");
        file[e_lfanew as usize + 6..e_lfanew as usize + 8].copy_from_slice(&1u16.to_le_bytes());
        file[e_lfanew as usize + 20..e_lfanew as usize + 22]
            .copy_from_slice(&(optional_size as u16).to_le_bytes());
        let opt = optional_at as usize;
        file[opt..opt + 2].copy_from_slice(&0x10B_u16.to_le_bytes());
        file[opt + 92..opt + 96].copy_from_slice(&16u32.to_le_bytes());
        let resource_dir = opt + 96 + 16;
        file[resource_dir..resource_dir + 4].copy_from_slice(&0x1000u32.to_le_bytes());
        file[resource_dir + 4..resource_dir + 8]
            .copy_from_slice(&(resources.len() as u32).to_le_bytes());
        let section = section_at as usize;
        file[section..section + 5].copy_from_slice(b".rsrc");
        file[section + 8..section + 12].copy_from_slice(&(resources.len() as u32).to_le_bytes());
        file[section + 12..section + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        file[section + 16..section + 20].copy_from_slice(&(resources.len() as u32).to_le_bytes());
        file[section + 20..section + 24].copy_from_slice(&0x200u32.to_le_bytes());
        file.extend_from_slice(&resources);
        file
    }

    fn resource_directory(png: &[u8]) -> Vec<u8> {
        fn u16_at(buf: &mut [u8], at: usize, value: u16) {
            buf[at..at + 2].copy_from_slice(&value.to_le_bytes());
        }
        fn u32_at(buf: &mut [u8], at: usize, value: u32) {
            buf[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        fn entry(buf: &mut [u8], at: usize, id: u16, offset: usize, directory: bool) {
            u32_at(buf, at, id as u32);
            let offset = offset as u32 | if directory { 0x8000_0000 } else { 0 };
            u32_at(buf, at + 4, offset);
        }

        let mut buf = vec![0u8; 0xC0];
        u16_at(&mut buf, 14, 2);
        let icon_names = 0x20;
        let icon_lang = 0x38;
        let icon_data = 0x50;
        let group_names = 0x60;
        let group_lang = 0x78;
        let group_data = 0x90;
        let group_bytes = 0xA0;
        entry(&mut buf, 0x10, RT_ICON, icon_names, true);
        entry(&mut buf, 0x18, RT_GROUP_ICON, group_names, true);
        u16_at(&mut buf, icon_names + 14, 1);
        entry(&mut buf, icon_names + 16, 1, icon_lang, true);
        u16_at(&mut buf, icon_lang + 14, 1);
        entry(&mut buf, icon_lang + 16, 0x409, icon_data, false);
        u16_at(&mut buf, group_names + 14, 1);
        entry(&mut buf, group_names + 16, 1, group_lang, true);
        u16_at(&mut buf, group_lang + 14, 1);
        entry(&mut buf, group_lang + 16, 0x409, group_data, false);

        let png_at = group_bytes + 20;
        u32_at(&mut buf, icon_data, 0x1000 + png_at as u32);
        u32_at(&mut buf, icon_data + 4, png.len() as u32);
        u32_at(&mut buf, group_data, 0x1000 + group_bytes as u32);
        u32_at(&mut buf, group_data + 4, 20);

        buf.resize(png_at + png.len(), 0);
        buf[group_bytes + 2..group_bytes + 4].copy_from_slice(&1u16.to_le_bytes());
        buf[group_bytes + 4..group_bytes + 6].copy_from_slice(&1u16.to_le_bytes());
        buf[group_bytes + 6] = 4;
        buf[group_bytes + 7] = 4;
        buf[group_bytes + 10..group_bytes + 12].copy_from_slice(&1u16.to_le_bytes());
        buf[group_bytes + 12..group_bytes + 14].copy_from_slice(&32u16.to_le_bytes());
        buf[group_bytes + 14..group_bytes + 18].copy_from_slice(&(png.len() as u32).to_le_bytes());
        buf[group_bytes + 18..group_bytes + 20].copy_from_slice(&1u16.to_le_bytes());
        buf[png_at..].copy_from_slice(png);
        buf
    }

    #[test]
    fn a_png_icon_resource_round_trips_out_of_a_pe() {
        let png = solid_png([0, 122, 204, 255]);
        let pe = pe_with_png_icon(&png);
        let extracted = png_from_pe(&pe).expect("icon resource");
        let image = image::load_from_memory(&extracted).unwrap();
        let pixel = image.get_pixel(0, 0);
        assert_eq!(pixel.0, [0, 122, 204, 255]);
    }

    #[test]
    fn a_32_bit_dib_icon_becomes_a_png() {
        let mut dib = vec![0u8; 40 + 8];
        dib[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib[4..8].copy_from_slice(&1u32.to_le_bytes());
        dib[8..12].copy_from_slice(&2u32.to_le_bytes());
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&32u16.to_le_bytes());
        dib[40] = 20;
        dib[41] = 40;
        dib[42] = 60;
        dib[43] = 255;
        let png = png_from_32bpp_dib(&dib).expect("dib");
        let image = image::load_from_memory(&png).unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [60, 40, 20, 255]);
    }

    #[test]
    fn a_file_that_is_not_a_pe_has_no_icon() {
        assert!(png_from_pe(b"not a pe").is_none());
        assert!(png_from_pe(&[]).is_none());
    }
}
