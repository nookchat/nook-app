//! Lists what could be shared, and saves each small picture to a folder, to look at.
fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let started = std::time::Instant::now();
    let all = nook_media::sources::list();
    println!("{} choices in {:?}", all.len(), started.elapsed());
    for (i, c) in all.iter().enumerate() {
        let size = c.thumb.as_ref().map(|p| format!("{}x{}", p.width, p.height)).unwrap_or_else(|| "none".into());
        println!("{i}: {:?} {:?} [{}] thumb {size}", c.target, c.name, c.detail);
        if let Some(p) = &c.thumb {
            // A plain BMP, bottom row first, three bytes a pixel.
            let (w, h) = (p.width as usize, p.height as usize);
            let row = (w * 3 + 3) & !3;
            let mut bmp = Vec::with_capacity(54 + row * h);
            bmp.extend_from_slice(b"BM");
            bmp.extend_from_slice(&((54 + row * h) as u32).to_le_bytes());
            bmp.extend_from_slice(&[0; 4]);
            bmp.extend_from_slice(&54u32.to_le_bytes());
            bmp.extend_from_slice(&40u32.to_le_bytes());
            bmp.extend_from_slice(&(w as i32).to_le_bytes());
            bmp.extend_from_slice(&(h as i32).to_le_bytes());
            bmp.extend_from_slice(&1u16.to_le_bytes());
            bmp.extend_from_slice(&24u16.to_le_bytes());
            bmp.extend_from_slice(&[0; 24]);
            for y in (0..h).rev() {
                let start = bmp.len();
                for x in 0..w {
                    let i = (y * w + x) * 4;
                    bmp.extend_from_slice(&p.bgra[i..i + 3]);
                }
                bmp.resize(start + row, 0);
            }
            let _ = std::fs::write(format!("{out}/thumb{i}.bmp"), bmp);
        }
    }
}
