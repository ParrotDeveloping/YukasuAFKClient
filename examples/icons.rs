//! Draws every item of the installed game onto one sheet, to check the pictures by eye:
//! `cargo run --example icons -- <çıktı.png> [isim ...]`

use yukasu_afk::icons::{SIZE, draw_all};
use yukasu_afk::proto::data::Data;

fn main() {
    let mut args = std::env::args().skip(1);
    let out = args.next().expect("çıktı dosyası gerekli");
    let mut names: Vec<String> = args.collect();
    if names.is_empty() {
        let data = Data::load(777).unwrap();
        names = (1..).map(|id| data.item_name(id, 0).to_owned()).take_while(|n| n != "Bilinmeyen eşya").collect();
        names.sort();
        names.dedup();
    }
    let start = std::time::Instant::now();
    let icons = draw_all(&names).expect("kurulu oyun bulunamadı");
    println!("{} eşya, {:?}", names.len(), start.elapsed());
    let missing: Vec<&str> = names.iter().zip(&icons).filter(|(_, i)| i.is_none()).map(|(n, _)| n.as_str()).collect();
    println!("resmi olmayan {}: {}", missing.len(), missing.join(", "));
    let columns = (icons.len() as f32).sqrt().ceil() as usize;
    let cell = SIZE + 4;
    let (width, height) = (columns * cell, icons.len().div_ceil(columns) * cell);
    let mut sheet = vec![[0x8b, 0x8b, 0x8b, 0xff]; width * height];
    for (i, icon) in icons.iter().enumerate().filter_map(|(i, icon)| Some((i, icon.as_ref()?))) {
        for (n, [r, g, b, a]) in icon.iter().enumerate() {
            let at = (i / columns * cell + 2 + n / SIZE) * width + i % columns * cell + 2 + n % SIZE;
            let mix = |c: u8| ((c as u32 * *a as u32 + 0x8b * (255 - *a as u32)) / 255) as u8;
            sheet[at] = [mix(*r), mix(*g), mix(*b), 255];
        }
    }
    let mut encoder = png::Encoder::new(std::fs::File::create(out).unwrap(), width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.write_header().unwrap().write_image_data(sheet.as_flattened()).unwrap();
}
