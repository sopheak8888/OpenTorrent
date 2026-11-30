//! Windows: put the OpenTorrent logo into the program as its icon.
//! Without it, the taskbar, the Start menu and File Explorer show a default program icon.

#[path = "src/logo.rs"]
mod logo;

fn main() {
    println!("cargo:rerun-if-changed=src/logo.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ico = out.join("opentorrent.ico");
    std::fs::write(&ico, make_ico(&[16, 20, 24, 32, 40, 48, 64, 128, 256])).expect("write icon");
    let rc = out.join("opentorrent.rc");
    // Icon ID 1 is the icon that Windows shows for the program.
    let path = ico.display().to_string().replace('\\', "\\\\");
    std::fs::write(&rc, format!("1 ICON \"{path}\"\n")).expect("write resource script");
    embed_resource::compile(&rc, embed_resource::NONE).manifest_required().expect("compile the icon resource");
}

/// An .ico file with one 32-bit image for each size. Each image is a bottom-up BGRA bitmap
/// with an AND mask, as the ICO format needs.
fn make_ico(sizes: &[usize]) -> Vec<u8> {
    let images: Vec<Vec<u8>> = sizes.iter().map(|&s| bitmap(s)).collect();
    let mut f = Vec::new();
    f.extend_from_slice(&0u16.to_le_bytes()); // reserved
    f.extend_from_slice(&1u16.to_le_bytes()); // type: icon
    f.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len();
    for (&s, img) in sizes.iter().zip(&images) {
        let dim = if s >= 256 { 0 } else { s as u8 }; // 0 means 256
        f.extend_from_slice(&[dim, dim, 0, 0]);
        f.extend_from_slice(&1u16.to_le_bytes()); // color planes
        f.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        f.extend_from_slice(&(img.len() as u32).to_le_bytes());
        f.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += img.len();
    }
    for img in images {
        f.extend_from_slice(&img);
    }
    f
}

fn bitmap(s: usize) -> Vec<u8> {
    let rgba = logo::logo_rgba(s);
    let mask_row = s.div_ceil(32) * 4;
    let mut b = Vec::new();
    // BITMAPINFOHEADER. The height counts the color image and the mask, so it is 2 * s.
    b.extend_from_slice(&40u32.to_le_bytes());
    b.extend_from_slice(&(s as i32).to_le_bytes());
    b.extend_from_slice(&(2 * s as i32).to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&32u16.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes()); // no compression
    b.extend_from_slice(&((s * s * 4 + mask_row * s) as u32).to_le_bytes());
    b.extend_from_slice(&[0u8; 16]); // resolution and palette: not used
    for y in (0..s).rev() {
        for x in 0..s {
            let i = (y * s + x) * 4;
            b.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
        }
    }
    // The alpha channel does the work. A zero AND mask keeps every pixel.
    b.extend(std::iter::repeat_n(0u8, mask_row * s));
    b
}
