//! Windows: gives podlink.exe its icon (the one drawn in src/art.rs), as a
//! compiled resource file handed to the linker. No resource compiler needed.

#[allow(dead_code)]
#[path = "src/art.rs"]
mod art;

fn main() {
    println!("cargo::rerun-if-changed=src/art.rs");
    let windows_msvc = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if !windows_msvc {
        return;
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("podlink.res");
    std::fs::write(&out, icon_res(&[16, 24, 32, 48, 64, 256])).unwrap();
    println!("cargo::rustc-link-arg-bins={}", out.display());
}

/// One 32-bit icon image: BITMAPINFOHEADER, BGRA rows bottom-up, empty AND mask.
fn dib(size: u32) -> Vec<u8> {
    let rgba = art::app_icon(size);
    let mask_row = size.div_ceil(32) * 4;
    let mut d = Vec::new();
    for v in [40u32, size, size * 2] {
        d.extend(v.to_le_bytes());
    }
    d.extend(1u16.to_le_bytes()); // planes
    d.extend(32u16.to_le_bytes()); // bits per pixel
    d.extend([0u8; 24]); // BI_RGB, then sizes and colors left at zero
    for row in rgba.chunks(size as usize * 4).rev() {
        for px in row.chunks(4) {
            d.extend([px[2], px[1], px[0], px[3]]);
        }
    }
    d.extend(vec![0u8; (mask_row * size) as usize]);
    d
}

/// A .res entry with numeric type and name, padded to 4 bytes.
fn entry(res: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    res.extend((data.len() as u32).to_le_bytes());
    res.extend(32u32.to_le_bytes()); // header size
    for v in [0xffff, kind, 0xffff, id] {
        res.extend(u16::to_le_bytes(v));
    }
    res.extend(0u32.to_le_bytes()); // data version
    res.extend(0x1010u16.to_le_bytes()); // moveable, discardable
    res.extend(0u16.to_le_bytes()); // language neutral
    res.extend([0u8; 8]); // version, characteristics
    res.extend(data);
    res.resize(res.len().next_multiple_of(4), 0);
}

fn icon_res(sizes: &[u32]) -> Vec<u8> {
    const RT_ICON: u16 = 3;
    const RT_GROUP_ICON: u16 = 14;
    let mut res = Vec::new();
    entry(&mut res, 0, 0, &[]); // every .res file starts with an empty entry
    let mut group = vec![0, 0, 1, 0];
    group.extend((sizes.len() as u16).to_le_bytes());
    for (i, &size) in sizes.iter().enumerate() {
        let id = i as u16 + 1;
        let image = dib(size);
        entry(&mut res, RT_ICON, id, &image);
        let side = if size >= 256 { 0 } else { size as u8 };
        group.extend([side, side, 0, 0]);
        group.extend(1u16.to_le_bytes());
        group.extend(32u16.to_le_bytes());
        group.extend((image.len() as u32).to_le_bytes());
        group.extend(id.to_le_bytes());
    }
    entry(&mut res, RT_GROUP_ICON, 1, &group);
    res
}
