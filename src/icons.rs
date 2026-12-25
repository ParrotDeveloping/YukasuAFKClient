//! Pictures of items, drawn from the textures of the Minecraft installed on this computer. The
//! game's files are not ours to pass on, so without an installed game there are no pictures.
//!
//! Follows the game's own item definitions: flat items are layered textures, blocks are turned
//! and drawn from their model, chests and the like from the few shapes listed in `special`.

use flate2::{Decompress, FlushDecompress};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Side of a picture in pixels.
pub const SIZE: usize = 32;
/// Blocks are drawn larger and then averaged down.
const SCALE: usize = 4;
const BIG: usize = SIZE * SCALE;
const ROOT: &str = "assets/minecraft/";
/// Far above any file we read; protects against broken archives.
const MAX_FILE: u32 = 16 << 20;

pub type Rgba = [u8; 4];
/// `SIZE` x `SIZE` pixels, row by row.
pub type Icon = Vec<Rgba>;

// ------------------------------------------------------------------ the game's archive

struct Entry {
    at: u32,
    packed: u32,
    size: u32,
    deflated: bool,
}

/// The parts of a zip file we need: items, models, textures and English names.
struct Jar<R> {
    file: R,
    entries: HashMap<Box<str>, Entry>,
}

fn bad() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn number(b: &[u8], at: usize, len: usize) -> io::Result<u32> {
    let bytes = b.get(at..at + len).ok_or_else(bad)?;
    Ok(bytes.iter().rev().fold(0, |n, b| n << 8 | *b as u32))
}

impl<R: Read + Seek> Jar<R> {
    fn open(mut file: R) -> io::Result<Self> {
        let size = file.seek(SeekFrom::End(0))?;
        let tail = size.min(66_000);
        file.seek(SeekFrom::End(-(tail as i64)))?;
        let mut end = Vec::new();
        file.read_to_end(&mut end)?;
        let at = end.windows(4).rposition(|w| w == b"PK\x05\x06").ok_or_else(bad)?;
        let (count, len, start) = (number(&end, at + 10, 2)?, number(&end, at + 12, 4)?, number(&end, at + 16, 4)?);
        if len as u64 > size {
            return Err(bad());
        }
        let mut list = vec![0; len as usize];
        file.seek(SeekFrom::Start(start as u64))?;
        file.read_exact(&mut list)?;

        let mut entries = HashMap::new();
        let mut at = 0;
        for _ in 0..count {
            if number(&list, at, 4)? != 0x0201_4b50 {
                return Err(bad());
            }
            let field = |offset, len| number(&list, at + offset, len);
            let name_len = field(28, 2)? as usize;
            let name = list.get(at + 46..at + 46 + name_len).and_then(|n| std::str::from_utf8(n).ok()).unwrap_or("");
            let useful = |name: &&str| {
                ["items/", "models/", "textures/item/", "textures/block/", "textures/entity/", "lang/en_us.json"]
                    .iter()
                    .any(|p| name.starts_with(p))
            };
            if let Some(name) = name.strip_prefix(ROOT).filter(useful) {
                let entry =
                    Entry { at: field(42, 4)?, packed: field(20, 4)?, size: field(24, 4)?, deflated: field(10, 2)? == 8 };
                entries.insert(name.into(), entry);
            }
            at += 46 + name_len + field(30, 2)? as usize + field(32, 2)? as usize;
        }
        Ok(Self { file, entries })
    }

    fn read(&mut self, name: &str) -> Option<Vec<u8>> {
        let entry = self.entries.get(name).filter(|e| e.size <= MAX_FILE && e.packed <= MAX_FILE)?;
        let mut head = [0; 30];
        self.file.seek(SeekFrom::Start(entry.at as u64)).ok()?;
        self.file.read_exact(&mut head).ok()?;
        let skip = number(&head, 26, 2).ok()? + number(&head, 28, 2).ok()?;
        self.file.seek(SeekFrom::Current(skip as i64)).ok()?;
        let mut packed = vec![0; entry.packed as usize];
        self.file.read_exact(&mut packed).ok()?;
        if !entry.deflated {
            return Some(packed);
        }
        let mut raw = Vec::with_capacity(entry.size as usize);
        Decompress::new(false).decompress_vec(&packed, &mut raw, FlushDecompress::Finish).ok()?;
        Some(raw)
    }

    fn json(&mut self, name: &str) -> Option<Value> {
        serde_json::from_slice(&self.read(name)?).ok()
    }
}

/// Installed games, newest first.
fn installed() -> Vec<PathBuf> {
    let folder = |var: &str, rest: &str| std::env::var_os(var).map(|base| Path::new(&base).join(rest));
    let folders = [
        folder("APPDATA", ".minecraft/versions"),
        folder("APPDATA", ".parrotmodl/versions"),
        folder("APPDATA", "ModrinthApp/meta/versions"),
        folder("APPDATA", "PrismLauncher/libraries/com/mojang/minecraft"),
        folder("USERPROFILE", "curseforge/minecraft/Install/versions"),
    ];
    let mut found = Vec::new();
    for version in folders.iter().flatten().filter_map(|f| std::fs::read_dir(f).ok()).flatten().flatten() {
        let name = version.file_name().to_string_lossy().into_owned();
        // Only releases: "1.21.11", "26.3". Modded copies have no textures of their own.
        let Some(number) = name.split('.').map(|n| n.parse::<u32>().ok()).collect::<Option<Vec<_>>>() else { continue };
        for file in [format!("{name}.jar"), format!("minecraft-{name}-client.jar")] {
            let path = version.path().join(file);
            if path.is_file() {
                found.push((number.clone(), path));
            }
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().map(|(_, path)| path).collect()
}

/// Draws items by their usual English name. The result says for each whether it worked; it is
/// `None` when there is no usable game on this computer.
pub fn draw_all(names: &[String]) -> Option<Vec<Option<Icon>>> {
    installed().iter().find_map(|path| {
        let mut artist = Artist::new(Jar::open(io::BufReader::new(File::open(path).ok()?)).ok()?)?;
        Some(names.iter().map(|n| artist.item(n)).collect())
    })
}

// ------------------------------------------------------------------ pictures

struct Texture {
    width: usize,
    height: usize,
    pixels: Vec<Rgba>,
}

impl Texture {
    fn decode(png: &[u8]) -> Option<Self> {
        let mut decoder = png::Decoder::new(io::Cursor::new(png));
        decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
        let mut reader = decoder.read_info().ok()?;
        let mut data = vec![0; reader.output_buffer_size().filter(|n| *n <= MAX_FILE as usize)?];
        let info = reader.next_frame(&mut data).ok()?;
        let pixels = match info.color_type {
            png::ColorType::Rgba => data.as_chunks::<4>().0.to_vec(),
            png::ColorType::GrayscaleAlpha => data.as_chunks::<2>().0.iter().map(|[g, a]| [*g, *g, *g, *a]).collect(),
            _ => return None,
        };
        let (width, height) = (info.width as usize, info.height as usize);
        (width > 0 && height > 0 && pixels.len() == width * height).then_some(Self { width, height, pixels })
    }

    /// `u` and `v` run from 0 to 1 over the picture.
    fn at(&self, u: f32, v: f32) -> Rgba {
        let pick = |f: f32, n: usize| ((f * n as f32) as usize).min(n - 1);
        self.pixels[pick(v, self.height) * self.width + pick(u, self.width)]
    }
}

fn tinted([r, g, b, a]: Rgba, tint: u32, light: f32) -> Rgba {
    let mix = |c: u8, shift: u32| (c as f32 * (tint >> shift & 255) as f32 / 255.0 * light) as u8;
    [mix(r, 16), mix(g, 8), mix(b, 0), a]
}

/// Puts `top` over `under`.
fn over(under: Rgba, top: Rgba) -> Rgba {
    let (a, b) = (top[3] as f32 / 255.0, under[3] as f32 / 255.0);
    let alpha = a + b * (1.0 - a);
    if alpha == 0.0 {
        return [0; 4];
    }
    let mix = |i: usize| ((top[i] as f32 * a + under[i] as f32 * b * (1.0 - a)) / alpha).round() as u8;
    [mix(0), mix(1), mix(2), (alpha * 255.0).round() as u8]
}

type Vec3 = [f32; 3];

fn rotate(v: Vec3, axis: usize, degrees: f32) -> Vec3 {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
    let mut out = v;
    out[a] = v[a] * cos - v[b] * sin;
    out[b] = v[a] * sin + v[b] * cos;
    out
}

/// Four corners in the order of the texture's: top left, bottom left, bottom right, top right.
struct Face {
    corners: [Vec3; 4],
    uv: [[f32; 2]; 4],
    texture: Rc<Texture>,
    tint: u32,
    light: f32,
}

struct Scene {
    faces: Vec<Face>,
}

impl Scene {
    fn draw(mut self) -> Option<Icon> {
        if self.faces.is_empty() {
            return None;
        }
        // Far to near, so that glass shows what is behind it.
        let depth = |f: &Face| f.corners.iter().map(|c| c[2]).sum::<f32>();
        self.faces.sort_by(|a, b| depth(a).total_cmp(&depth(b)));
        let mut color = vec![[0u8; 4]; BIG * BIG];
        let mut near = vec![f32::NEG_INFINITY; BIG * BIG];
        for face in &self.faces {
            face.draw(&mut color, &mut near);
        }
        let average = |i: usize| {
            let (x, y) = (i % SIZE * SCALE, i / SIZE * SCALE);
            let mut sum = [0u32; 4];
            for n in 0..SCALE * SCALE {
                let [r, g, b, a] = color[(y + n / SCALE) * BIG + x + n % SCALE].map(u32::from);
                sum = [sum[0] + r * a, sum[1] + g * a, sum[2] + b * a, sum[3] + a];
            }
            let a = sum[3].max(1);
            [(sum[0] / a) as u8, (sum[1] / a) as u8, (sum[2] / a) as u8, (sum[3] / (SCALE * SCALE) as u32) as u8]
        };
        let icon: Icon = (0..SIZE * SIZE).map(average).collect();
        icon.iter().any(|p| p[3] > 0).then_some(icon)
    }
}

impl Face {
    /// Corners are in blocks around the middle of the picture, x to the right and y up.
    fn draw(&self, color: &mut [Rgba], near: &mut [f32]) {
        let screen = |[x, y, z]: Vec3| [(0.5 + x) * BIG as f32, (0.5 - y) * BIG as f32, z];
        let [origin, down, _, right] = self.corners.map(screen);
        let (r, d): (Vec3, Vec3) =
            (std::array::from_fn(|a| right[a] - origin[a]), std::array::from_fn(|a| down[a] - origin[a]));
        // Negative for sides that face away.
        let area = r[0] * d[1] - r[1] * d[0];
        if area < 1e-3 {
            return;
        }
        let all = self.corners.map(screen);
        let range = |a: usize| {
            let (min, max) = all.iter().fold((f32::MAX, f32::MIN), |(lo, hi), c| (lo.min(c[a]), hi.max(c[a])));
            min.clamp(0.0, BIG as f32) as usize..max.ceil().clamp(0.0, BIG as f32) as usize
        };
        for y in range(1) {
            for x in range(0) {
                let (px, py) = (x as f32 + 0.5 - origin[0], y as f32 + 0.5 - origin[1]);
                let (s, t) = ((px * d[1] - py * d[0]) / area, (r[0] * py - r[1] * px) / area);
                if !(0.0..1.0).contains(&s) || !(0.0..1.0).contains(&t) {
                    continue;
                }
                let at = y * BIG + x;
                let z = origin[2] + r[2] * s + d[2] * t;
                if z < near[at] {
                    continue;
                }
                let [a, b, _, c] = self.uv;
                let uv = |i: usize| a[i] + (c[i] - a[i]) * s + (b[i] - a[i]) * t;
                let pixel = self.texture.at(uv(0), uv(1));
                if pixel[3] < 26 {
                    continue;
                }
                color[at] = over(color[at], tinted(pixel, self.tint, self.light));
                near[at] = z;
            }
        }
    }
}

// ------------------------------------------------------------------ models

/// Where an item's model sits in its slot.
struct Pose {
    rotation: Vec3,
    translation: Vec3,
    scale: Vec3,
    /// Flat items are lit evenly, blocks from above.
    flat_light: bool,
}

impl Pose {
    /// From model units (16 to a block) to the picture.
    fn place(&self, p: Vec3) -> Vec3 {
        let mut v: Vec3 = std::array::from_fn(|a| (p[a] / 16.0 - 0.5) * self.scale[a]);
        for axis in [2, 1, 0] {
            v = rotate(v, axis, self.rotation[axis]);
        }
        std::array::from_fn(|a| v[a] + self.translation[a] / 16.0)
    }
}

/// A model with everything it takes from its parents.
#[derive(Default)]
struct Model {
    textures: HashMap<String, String>,
    elements: Option<Value>,
    gui: Option<Value>,
    light: Option<String>,
    flat: bool,
}

impl Model {
    /// Follows "#name" to a file.
    fn texture<'a>(&'a self, name: &'a str) -> Option<&'a str> {
        let mut name = name;
        for _ in 0..16 {
            match name.strip_prefix('#') {
                Some(key) => name = self.textures.get(key)?,
                // Some old models leave the "#" out.
                None => return self.textures.get(name).map_or(Some(name), |n| (!n.starts_with('#')).then_some(n)),
            }
        }
        None
    }

    fn pose(&self) -> Pose {
        let gui = self.gui.as_ref();
        let read = |key: &str, default: f32| gui.and_then(|g| vector(&g[key])).unwrap_or([default; 3]);
        Pose {
            rotation: read("rotation", 0.0),
            translation: read("translation", 0.0),
            scale: read("scale", 1.0),
            flat_light: self.light.as_deref() == Some("front"),
        }
    }
}

fn vector(v: &Value) -> Option<Vec3> {
    let at = |i: usize| v.get(i)?.as_f64().map(|n| n as f32);
    Some([at(0)?, at(1)?, at(2)?])
}

/// "minecraft:item/stick" without the namespace.
fn path(name: &str) -> &str {
    name.strip_prefix("minecraft:").unwrap_or(name)
}

const SIDES: [&str; 6] = ["down", "up", "north", "south", "west", "east"];
const SHADE: [f32; 6] = [0.5, 1.0, 0.8, 0.8, 0.6, 0.6];

/// The corners of one side of a box, as seen from outside with the texture upright.
fn corners(side: usize, [x0, y0, z0]: Vec3, [x1, y1, z1]: Vec3) -> [Vec3; 4] {
    match side {
        0 => [[x0, y0, z1], [x0, y0, z0], [x1, y0, z0], [x1, y0, z1]],
        1 => [[x0, y1, z0], [x0, y1, z1], [x1, y1, z1], [x1, y1, z0]],
        2 => [[x1, y1, z0], [x1, y0, z0], [x0, y0, z0], [x0, y1, z0]],
        3 => [[x0, y1, z1], [x0, y0, z1], [x1, y0, z1], [x1, y1, z1]],
        4 => [[x0, y1, z0], [x0, y0, z0], [x0, y0, z1], [x0, y1, z1]],
        _ => [[x1, y1, z1], [x1, y0, z1], [x1, y0, z0], [x1, y1, z0]],
    }
}

/// The part of the texture a side shows when the model does not say.
fn default_uv(side: usize, [x0, y0, z0]: Vec3, [x1, y1, z1]: Vec3) -> [f32; 4] {
    match side {
        0 => [x0, 16.0 - z1, x1, 16.0 - z0],
        1 => [x0, z0, x1, z1],
        2 => [16.0 - x1, 16.0 - y1, 16.0 - x0, 16.0 - y0],
        3 => [x0, 16.0 - y1, x1, 16.0 - y0],
        4 => [z0, 16.0 - y1, z1, 16.0 - y0],
        _ => [16.0 - z1, 16.0 - y1, 16.0 - z0, 16.0 - y0],
    }
}

struct Artist<R> {
    jar: Jar<R>,
    /// English name to id.
    ids: HashMap<String, String>,
    textures: RefCell<HashMap<String, Option<Rc<Texture>>>>,
}

impl<R: Read + Seek> Artist<R> {
    fn new(mut jar: Jar<R>) -> Option<Self> {
        let names: HashMap<String, Value> = serde_json::from_slice(&jar.read("lang/en_us.json")?).ok()?;
        let mut ids: HashMap<String, String> = HashMap::new();
        for (key, name) in names {
            let id = key.strip_prefix("item.minecraft.").or_else(|| key.strip_prefix("block.minecraft."));
            let (Some(id), Value::String(name)) = (id, name) else { continue };
            // "potion.effect.swiftness" and the like are variants of one item.
            let id = id.split('.').next().unwrap_or(id);
            let known = ["items", "models/item"].iter().any(|f| jar.entries.contains_key(format!("{f}/{id}.json").as_str()));
            // A few names stand for many items (music discs); always take the same one.
            if known && ids.get(&name).is_none_or(|old| id < old.as_str()) {
                ids.insert(name, id.to_owned());
            }
        }
        (!ids.is_empty()).then(|| Self { jar, ids, textures: RefCell::default() })
    }

    fn item(&mut self, name: &str) -> Option<Icon> {
        let id = self.ids.get(name).or_else(|| self.ids.get(&renamed(name)?))?.clone();
        let mut scene = Scene { faces: Vec::new() };
        match self.jar.json(&format!("items/{id}.json")) {
            Some(item) => self.definition(&item["model"], &mut scene, 0),
            // Before 1.21.4 the model itself was all there is.
            None => self.model(&format!("item/{id}"), &[], [0.0; 3], &mut scene),
        }
        scene.draw()
    }

    /// Picks what an item in the inventory looks like when nothing special is going on.
    fn definition(&mut self, v: &Value, scene: &mut Scene, depth: u32) {
        if depth > 16 {
            return;
        }
        match path(v["type"].as_str().unwrap_or("")) {
            "model" => {
                let tints: Vec<u32> = v["tints"].as_array().into_iter().flatten().map(tint).collect();
                let shift = vector(&v["transformation"]["translation"]).unwrap_or([0.0; 3]).map(|s| s * 16.0);
                self.model(v["model"].as_str().unwrap_or(""), &tints, shift, scene);
            }
            "composite" => {
                for part in v["models"].as_array().into_iter().flatten() {
                    self.definition(part, scene, depth + 1);
                }
            }
            "condition" => self.definition(&v["on_false"], scene, depth + 1),
            "select" => {
                let in_slot = |case: &&Value| {
                    let when = &case["when"];
                    when == "gui" || when.as_array().is_some_and(|w| w.iter().any(|w| w == "gui"))
                };
                let case = v["cases"].as_array().and_then(|c| c.iter().find(in_slot)).map(|c| &c["model"]);
                self.definition(case.unwrap_or(&v["fallback"]), scene, depth + 1);
            }
            "range_dispatch" => {
                let first = v["entries"].get(0).map(|e| &e["model"]);
                let model = Some(&v["fallback"]).filter(|f| f.is_object()).or(first);
                self.definition(model.unwrap_or(&Value::Null), scene, depth + 1);
            }
            "special" => self.special(v["base"].as_str().unwrap_or(""), &v["model"], scene),
            _ => {}
        }
    }

    fn texture(&mut self, name: &str) -> Option<Rc<Texture>> {
        if let Some(known) = self.textures.borrow().get(name) {
            return known.clone();
        }
        let load = |jar: &mut Jar<R>| {
            let mut texture = Texture::decode(&jar.read(&format!("textures/{}.png", path(name)))?)?;
            // Animations are stacked below each other; the first picture is enough.
            if texture.height > texture.width && texture.height % texture.width == 0 && !name.contains("entity/") {
                texture.height = texture.width;
                texture.pixels.truncate(texture.width * texture.width);
            }
            Some(Rc::new(texture))
        };
        let texture = load(&mut self.jar);
        self.textures.borrow_mut().insert(name.to_owned(), texture.clone());
        texture
    }

    /// Reads a model and its parents.
    fn load(&mut self, name: &str) -> Model {
        let mut model = Model::default();
        let mut next = Some(name.to_owned());
        for _ in 0..16 {
            let Some(name) = next.take() else { break };
            if path(&name).starts_with("builtin/") {
                model.flat = path(&name) == "builtin/generated";
                break;
            }
            let Some(mut v) = self.jar.json(&format!("models/{}.json", path(&name))) else { break };
            for (key, value) in v["textures"].as_object().into_iter().flatten() {
                // Since 26.1 a texture may come with options.
                if let Some(file) = value.as_str().or_else(|| value["sprite"].as_str()) {
                    model.textures.entry(key.clone()).or_insert_with(|| file.to_owned());
                }
            }
            let take = |v: &mut Value| Some(v.take()).filter(|v| !v.is_null());
            if model.elements.is_none() {
                model.elements = take(&mut v["elements"]);
            }
            if model.gui.is_none() {
                model.gui = take(&mut v["display"]["gui"]);
            }
            if model.light.is_none() {
                model.light = v["gui_light"].as_str().map(str::to_owned);
            }
            next = v["parent"].as_str().map(str::to_owned);
        }
        model
    }

    fn model(&mut self, name: &str, tints: &[u32], shift: Vec3, scene: &mut Scene) {
        let model = self.load(name);
        let pose = model.pose();
        let tint = |i: usize| tints.get(i).copied().unwrap_or(0xffffff);
        if let Some(elements) = &model.elements {
            for element in elements.as_array().into_iter().flatten() {
                self.element(&model, &pose, element, &tint, shift, scene);
            }
        } else if model.flat {
            for layer in 0..8 {
                let name = format!("#layer{layer}");
                let Some(file) = model.texture(&name) else { break };
                let Some(texture) = self.texture(file) else { continue };
                // Slightly in front of the layer before.
                let z = 8.0 + layer as f32 * 0.01;
                let corners = [[0.0, 16.0, z], [0.0, 0.0, z], [16.0, 0.0, z], [16.0, 16.0, z]].map(|c| pose.place(c));
                let uv = [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];
                scene.faces.push(Face { corners, uv, texture, tint: tint(layer), light: 1.0 });
            }
        }
    }

    fn element(
        &mut self, model: &Model, pose: &Pose, e: &Value, tint: &dyn Fn(usize) -> u32, shift: Vec3, scene: &mut Scene,
    ) {
        let (Some(from), Some(to)) = (vector(&e["from"]), vector(&e["to"])) else { return };
        let turn = &e["rotation"];
        let origin = vector(&turn["origin"]).unwrap_or([8.0; 3]);
        let angle = |key: &str| turn[key].as_f64().unwrap_or(0.0) as f32;
        let turns: [f32; 3] = match turn["axis"].as_str() {
            Some(axis) => ["x", "y", "z"].map(|a| if a == axis { angle("angle") } else { 0.0 }),
            None => [angle("x"), angle("y"), angle("z")],
        };
        // Diagonal planes are stretched to reach the corners of the block.
        let stretch = |axis: usize| match turn["rescale"] == true {
            true => turns.iter().enumerate().filter(|(a, _)| *a != axis).map(|(_, d)| 1.0 / d.to_radians().cos()).product(),
            false => 1.0f32,
        };
        let place = |p: Vec3| {
            let mut v: Vec3 = std::array::from_fn(|a| (p[a] - origin[a]) * stretch(a));
            for (axis, degrees) in turns.iter().enumerate() {
                v = rotate(v, axis, *degrees);
            }
            pose.place(std::array::from_fn(|a| v[a] + origin[a] + shift[a]))
        };
        for (side, name) in SIDES.iter().enumerate() {
            let face = &e["faces"][name];
            let Some(texture) = face["texture"].as_str().and_then(|t| model.texture(t)) else { continue };
            let Some(texture) = self.texture(texture) else { continue };
            let given: Option<Vec<f32>> =
                face["uv"].as_array().map(|uv| uv.iter().filter_map(|n| Some(n.as_f64()? as f32)).collect());
            let [u0, v0, u1, v1] =
                given.and_then(|uv| uv.try_into().ok()).unwrap_or_else(|| default_uv(side, from, to)).map(|n: f32| n / 16.0);
            let mut uv = [[u0, v0], [u0, v1], [u1, v1], [u1, v0]];
            uv.rotate_left(face["rotation"].as_u64().unwrap_or(0) as usize / 90 % 4);
            scene.faces.push(Face {
                corners: corners(side, from, to).map(place),
                uv,
                texture,
                tint: face["tintindex"].as_u64().map_or(0xffffff, |i| tint(i as usize)),
                light: if pose.flat_light { 1.0 } else { SHADE[side] },
            });
        }
    }

    /// Things the game draws with code instead of a model.
    fn special(&mut self, base: &str, v: &Value, scene: &mut Scene) {
        let name = |key: &str| path(v[key].as_str().unwrap_or("")).to_owned();
        let kind = path(v["type"].as_str().unwrap_or("")).to_owned();
        let pose = self.load(base).pose();
        // A box of an entity texture: corner, size and place on the picture.
        type Part = (Vec3, Vec3, [f32; 2]);
        let (texture, parts): (String, Vec<Part>) = match kind.as_str() {
            "chest" => (
                format!("chest/{}", name("texture")),
                vec![
                    ([1.0, 0.0, 1.0], [14.0, 10.0, 14.0], [0.0, 19.0]),
                    ([1.0, 9.0, 1.0], [14.0, 5.0, 14.0], [0.0, 0.0]),
                    ([7.0, 7.0, 15.0], [2.0, 4.0, 1.0], [0.0, 0.0]),
                ],
            ),
            "shulker_box" => (
                format!("shulker/{}", name("texture")),
                vec![([0.0, 0.0, 0.0], [16.0, 8.0, 16.0], [0.0, 28.0]), ([0.0, 4.0, 0.0], [16.0, 12.0, 16.0], [0.0, 0.0])],
            ),
            "head" | "player_head" => {
                let file = match name("kind").as_str() {
                    "skeleton" => "skeleton/skeleton",
                    "wither_skeleton" => "skeleton/wither_skeleton",
                    "zombie" => "zombie/zombie",
                    "creeper" => "creeper/creeper",
                    "" | "player" => "player/wide/steve",
                    _ => return,
                };
                (file.into(), vec![([4.0, 0.0, 4.0], [8.0; 3], [0.0, 0.0])])
            }
            "shield" => return self.cutout("entity/shield_base_nopattern", "entity/shield/shield_base_nopattern", 0xffffff, [1.0, 1.0, 12.0, 22.0], scene),
            "banner" => {
                let color = DYES.iter().find(|(n, _)| *n == name("color")).map_or(0xffffff, |(_, c)| *c);
                return self.cutout("entity/banner/base", "entity/banner_base", color, [1.0, 1.0, 20.0, 40.0], scene);
            }
            _ => return,
        };
        let Some(texture) = self.texture(&format!("entity/{texture}")) else { return };
        // Drawn upside down and mirrored in the game, so the front is the side the player sees.
        for (from, [w, h, d], [u, v]) in parts {
            let to = [from[0] + w, from[1] + h, from[2] + d];
            let areas = [
                (if kind == "chest" { 0 } else { 1 }, [u + d, v, w, d]),
                (if kind == "chest" { 1 } else { 0 }, [u + d + w, v, w, d]),
                (4, [u, v + d, d, h]),
                (3, [u + d, v + d, w, h]),
                (5, [u + d + w, v + d, d, h]),
                (2, [u + d + w + d, v + d, w, h]),
            ];
            for (side, [x, y, w, h]) in areas {
                // These textures are 64 wide, whatever their real resolution is.
                let unit = 64.0;
                let tall = unit * texture.height as f32 / texture.width as f32;
                let (u0, v0, u1, v1) = (x / unit, y / tall, (x + w) / unit, (y + h) / tall);
                // Chest textures are stored bottom up.
                let uv = if kind == "chest" {
                    [[u1, v1], [u1, v0], [u0, v0], [u0, v1]]
                } else {
                    [[u0, v0], [u0, v1], [u1, v1], [u1, v0]]
                };
                scene.faces.push(Face {
                    corners: corners(side, from, to).map(|c| pose.place(c)),
                    uv,
                    texture: texture.clone(),
                    tint: 0xffffff,
                    light: if pose.flat_light { 1.0 } else { SHADE[side] },
                });
            }
        }
    }

    /// Shows a rectangle of an entity texture upright in the middle of the slot.
    fn cutout(&mut self, file: &str, older: &str, tint: u32, [x, y, w, h]: [f32; 4], scene: &mut Scene) {
        let Some(texture) = self.texture(file).or_else(|| self.texture(older)) else { return };
        let (tall, wide) = (0.46, 0.46 * w / h);
        let corners = [[-wide, tall, 0.0], [-wide, -tall, 0.0], [wide, -tall, 0.0], [wide, tall, 0.0]];
        let [u0, v0, u1, v1] = [x, y, x + w, y + h].map(|n| n / 64.0);
        let uv = [[u0, v0], [u0, v1], [u1, v1], [u1, v0]];
        scene.faces.push(Face { corners, uv, texture, tint, light: 1.0 });
    }
}

/// What an item from an older version is called today.
fn renamed(name: &str) -> Option<String> {
    const NAMES: [(&str, &str); 32] = [
        ("Banner", "White Banner"), ("Bed", "Red Bed"), ("Boat", "Oak Boat"), ("Carpet", "White Carpet"),
        ("Chain", "Iron Chain"), ("Chain Boots", "Chainmail Boots"), ("Chain Chestplate", "Chainmail Chestplate"),
        ("Chain Helmet", "Chainmail Helmet"), ("Chain Leggings", "Chainmail Leggings"), ("Cocoa", "Cocoa Beans"),
        ("Cooked Fish", "Cooked Cod"), ("Enchantment Table", "Enchanting Table"),
        ("Glistering Melon", "Glistering Melon Slice"), ("Gold Horse Armor", "Golden Horse Armor"),
        ("Grass Path", "Dirt Path"), ("Hardened Clay", "Terracotta"), ("Lapis Lazuli Block", "Block of Lapis Lazuli"),
        ("Leaves", "Oak Leaves"), ("Milk", "Milk Bucket"), ("Mob head", "Skeleton Skull"),
        ("Moss Stone", "Mossy Cobblestone"), ("Oak Wood Planks", "Oak Planks"), ("Oak Wood Slab", "Oak Slab"),
        ("Raw Fish", "Raw Cod"), ("Red Nether Brick", "Red Nether Bricks"), ("Redstone", "Redstone Dust"),
        ("Scute", "Turtle Scute"), ("Seeds", "Wheat Seeds"), ("Sign", "Oak Sign"),
        ("Smooth Quartz", "Smooth Quartz Block"), ("Spawner", "Monster Spawner"),
        ("Zombie Pigman Spawn Egg", "Zombified Piglin Spawn Egg"),
    ];
    if let Some((_, new)) = NAMES.iter().find(|(old, _)| *old == name) {
        return Some((*new).into());
    }
    if name.ends_with(" Disc") {
        return Some("Music Disc".into());
    }
    name.contains(" Wood Stairs").then(|| name.replace(" Wood Stairs", " Stairs"))
}

fn tint(v: &Value) -> u32 {
    let number = v["value"].as_i64().or_else(|| v["default"].as_i64());
    match (number, path(v["type"].as_str().unwrap_or(""))) {
        (Some(n), _) => n as u32 & 0xffffff,
        // Grass in a plains-like climate.
        (None, "grass") => 0x7cbd6b,
        _ => 0xffffff,
    }
}

const DYES: [(&str, u32); 16] = [
    ("white", 0xf9fffe), ("orange", 0xf9801d), ("magenta", 0xc74ebd), ("light_blue", 0x3ab3da),
    ("yellow", 0xfed83d), ("lime", 0x80c71f), ("pink", 0xf38baa), ("gray", 0x474f52),
    ("light_gray", 0x9d9d97), ("cyan", 0x169c9c), ("purple", 0x8932b8), ("blue", 0x3c44aa),
    ("brown", 0x835432), ("green", 0x5e7c16), ("red", 0xb02e26), ("black", 0x1d1d21),
];
