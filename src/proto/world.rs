//! The blocks around the player, reduced to what movement needs. Every block state is replaced by
//! its movement class, so whole sections of stone collapse to a single number and the chunks in
//! view take a few hundred kilobytes.

use super::buf::{Reader, Res, Short};
use super::data::{Class, Data, flag};
use super::nbt;
use std::collections::HashMap;
use std::sync::Arc;

/// Far more than our view distance asks for. Beyond this the farthest chunks are dropped.
const MAX_CHUNKS: usize = 121;
const BLOCKS: usize = 4096;

pub type Pos = [i32; 3];

/// What a ray runs into.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub pos: Pos,
    /// Side of the block: down, up, north, south, west, east.
    pub face: u8,
    pub distance: f64,
}

pub struct World {
    pub data: Arc<Data>,
    protocol: i32,
    min_y: i32,
    height: i32,
    /// Up to 1.13 only the overworld sends sky light, inside the block data.
    sky_light: bool,
    /// 26.2 sections start with a second counter. For 26.1 the data itself tells.
    fluid_count: bool,
    chunks: HashMap<(i32, i32), Box<[Section]>>,
}

enum Section {
    Uniform(u16),
    Mixed { classes: Vec<u16>, bits: u32, cells: Box<[u64]> },
}

impl Section {
    fn pack(cells: &[u16; BLOCKS]) -> Self {
        let mut classes: Vec<u16> = Vec::new();
        let mut last = (u16::MAX, 0);
        let mut slots = [0u16; BLOCKS];
        for (slot, class) in slots.iter_mut().zip(cells) {
            if *class != last.0 || classes.is_empty() {
                let at = classes.iter().position(|c| c == class).unwrap_or_else(|| {
                    classes.push(*class);
                    classes.len() - 1
                });
                last = (*class, at as u16);
            }
            *slot = last.1;
        }
        if classes.len() == 1 {
            return Self::Uniform(classes[0]);
        }
        // One, two, four... bits each, so that no block crosses a word.
        let bits = (usize::BITS - (classes.len() - 1).leading_zeros()).next_power_of_two();
        let mut words = vec![0u64; BLOCKS * bits as usize / 64].into_boxed_slice();
        for (i, slot) in slots.iter().enumerate() {
            let bit = i * bits as usize;
            words[bit / 64] |= (*slot as u64) << (bit % 64);
        }
        Self::Mixed { classes, bits, cells: words }
    }

    fn get(&self, i: usize) -> u16 {
        match self {
            Self::Uniform(class) => *class,
            Self::Mixed { classes, bits, cells } => {
                let bit = i * *bits as usize;
                classes[(cells[bit / 64] >> (bit % 64)) as usize & ((1 << bits) - 1)]
            }
        }
    }

    fn set(&mut self, i: usize, class: u16) {
        if self.get(i) == class {
            return;
        }
        if let Self::Mixed { classes, bits, cells } = self
            && let Some(slot) = classes.iter().position(|c| *c == class)
        {
            let bit = i * *bits as usize;
            let mask = ((1u64 << *bits) - 1) << (bit % 64);
            cells[bit / 64] = cells[bit / 64] & !mask | (slot as u64) << (bit % 64);
            return;
        }
        let mut all = std::array::from_fn(|n| self.get(n));
        all[i] = class;
        *self = Self::pack(&all);
    }
}

impl World {
    pub fn new(protocol: i32, data: Arc<Data>) -> Self {
        Self {
            data, protocol, min_y: 0, height: 256, sky_light: true, fluid_count: protocol >= 776, chunks: HashMap::new(),
        }
    }

    /// Forgets everything; the server sends the new world's chunks next.
    pub fn enter(&mut self, min_y: i32, height: i32, sky_light: bool) {
        self.chunks = HashMap::new();
        self.min_y = min_y;
        self.height = height.clamp(16, 4096);
        self.sky_light = sky_light;
    }

    pub fn is_loaded(&self, x: i32, z: i32) -> bool {
        self.chunks.contains_key(&(x >> 4, z >> 4))
    }

    fn class_at(&self, [x, y, z]: Pos) -> Option<u16> {
        let chunk = self.chunks.get(&(x >> 4, z >> 4))?;
        let y = y - self.min_y;
        if !(0..self.height).contains(&y) {
            return Some(0);
        }
        Some(chunk.get(y as usize >> 4).map_or(0, |s| s.get(index(x, y, z))))
    }

    /// `None` where the server has not sent the chunk.
    pub fn block(&self, pos: Pos) -> Option<&Class> {
        self.class_at(pos).map(|c| &self.data.classes[c as usize])
    }

    pub fn flags(&self, pos: Pos) -> u16 {
        self.block(pos).map_or(flag::AIR, |c| c.flags)
    }

    pub fn shape(&self, pos: Pos) -> &[[f32; 6]] {
        // Missing chunks are walls: the game does not let anyone walk into them either.
        const WALL: &[[f32; 6]] = &[[0.0, 0.0, 0.0, 1.0, 1.0, 1.0]];
        self.block(pos).map_or(WALL, |c| &self.data.shapes[c.shape as usize])
    }

    pub fn set_state(&mut self, [x, y, z]: Pos, state: i32) {
        let class = self.data.class_of(state);
        let y = y - self.min_y;
        if y < 0 {
            return;
        }
        if let Some(section) = self.chunks.get_mut(&(x >> 4, z >> 4)).and_then(|c| c.get_mut(y as usize >> 4)) {
            section.set(index(x, y, z), class);
        }
    }

    /// A chunk without any block.
    pub fn load_empty(&mut self, x: i32, z: i32) {
        self.chunks.insert((x, z), (0..self.height >> 4).map(|_| Section::Uniform(0)).collect());
    }

    pub fn unload(&mut self, x: i32, z: i32) {
        self.chunks.remove(&(x, z));
    }

    /// Keeps memory bounded on servers that ignore the requested view distance.
    pub fn trim(&mut self, center: [f64; 3]) {
        while self.chunks.len() > MAX_CHUNKS {
            let (x, z) = (center[0] as i32 >> 4, center[2] as i32 >> 4);
            let far = self.chunks.keys().max_by_key(|(cx, cz)| (cx - x).abs().max((cz - z).abs()));
            let Some(far) = far.copied() else { return };
            self.chunks.remove(&far);
        }
    }

    // ------------------------------------------------------------- packets

    pub fn read_chunk(&mut self, r: &mut Reader) -> Res<()> {
        let p = self.protocol;
        let at = (r.i32()?, r.i32()?);
        if p >= 757 {
            if p >= 770 {
                for _ in 0..r.len()? {
                    r.varint()?;
                    let longs = r.len()?;
                    r.bytes(longs.saturating_mul(8))?;
                }
            } else if p >= 764 {
                nbt::skip_unnamed(r)?;
            } else {
                nbt::skip_named(r)?;
            }
            let body = r.byte_array()?;
            let mut read = self.modern_sections(body, self.fluid_count);
            if p == 775 && !matches!(read, Ok((_, 0))) {
                // Nothing left over means that the other layout is the right one.
                if let Ok((sections, 0)) = self.modern_sections(body, !self.fluid_count) {
                    self.fluid_count = !self.fluid_count;
                    read = Ok((sections, 0));
                }
            }
            // Servers may send more sections than the world is high; the game ignores the rest.
            self.chunks.insert(at, read?.0);
            return Ok(());
        }
        let full = p >= 755 || r.bool()?;
        if p == 736 {
            r.bool()?;
        }
        let mask = match p {
            ..107 => r.u16()? as u64,
            107..755 => r.varint()? as u32 as u64,
            _ => {
                let longs = r.len()?;
                let words = r.bytes(longs.saturating_mul(8))?;
                Reader::new(words).i64().unwrap_or(0) as u64
            }
        };
        if p < 107 && full && mask == 0 {
            self.unload(at.0, at.1);
            return Ok(());
        }
        if p >= 477 {
            nbt::skip_named(r)?;
        }
        if p >= 573 && full {
            if p >= 751 {
                for _ in 0..r.len()? {
                    r.varint()?;
                }
            } else {
                r.bytes(1024 * 4)?;
            }
        }
        let body = r.byte_array()?;
        self.old_sections(at, full, mask, body)
    }

    /// 1.8 sends the first chunks of a world together in one packet.
    pub fn read_bulk(&mut self, r: &mut Reader) -> Res<()> {
        let sky = r.bool()?;
        let mut heads = Vec::new();
        for _ in 0..r.len()? {
            heads.push(((r.i32()?, r.i32()?), r.u16()? as u64));
        }
        for (at, mask) in heads {
            let light = if sky { 4096 } else { 2048 };
            let body = r.bytes(mask.count_ones() as usize * (BLOCKS * 2 + light) + 256)?;
            self.old_sections(at, true, mask, body)?;
        }
        Ok(())
    }

    /// Up to 1.17: only the sections named in `mask` are present.
    fn old_sections(&mut self, at: (i32, i32), full: bool, mask: u64, body: &[u8]) -> Res<()> {
        let count = (self.height >> 4) as usize;
        let mut chunk = match self.chunks.remove(&at) {
            Some(old) if !full => old,
            _ => (0..count).map(|_| Section::Uniform(0)).collect(),
        };
        let mut r = Reader::new(body);
        for i in 0..64 {
            if mask >> i & 1 == 0 {
                continue;
            }
            let section = if self.protocol < 107 {
                let raw = r.bytes(BLOCKS * 2)?;
                let class = |n: usize| self.data.class_of(u16::from_le_bytes([raw[n * 2], raw[n * 2 + 1]]) as i32);
                Section::pack(&std::array::from_fn(class))
            } else {
                if self.protocol >= 477 {
                    r.i16()?;
                }
                let section = self.container(&mut r)?;
                if self.protocol < 477 {
                    r.bytes(if self.sky_light { 4096 } else { 2048 })?;
                }
                section
            };
            if let Some(slot) = chunk.get_mut(i) {
                *slot = section;
            }
        }
        self.chunks.insert(at, chunk);
        Ok(())
    }

    /// Returns the sections and the number of bytes behind them.
    fn modern_sections(&self, body: &[u8], fluid_count: bool) -> Res<(Box<[Section]>, usize)> {
        let mut r = Reader::new(body);
        let mut sections = Vec::with_capacity(self.height as usize >> 4);
        for _ in 0..self.height >> 4 {
            r.i16()?;
            if fluid_count {
                r.i16()?;
            }
            sections.push(self.container(&mut r)?);
            self.skip_biomes(&mut r)?;
        }
        Ok((sections.into(), r.rest().len()))
    }

    /// A palette and packed block numbers, translated to classes on the way in.
    fn container(&self, r: &mut Reader) -> Res<Section> {
        let p = self.protocol;
        let mut bits = r.u8()? as usize;
        if p >= 757 {
            if bits == 0 {
                let class = self.data.class_of(r.varint()?);
                if p < 770 {
                    r.varint()?;
                }
                return Ok(Section::Uniform(class));
            }
            bits = bits.max(4);
        }
        if bits == 0 || bits > 32 {
            return Err(Short);
        }
        let direct = bits > 8;
        // Before 1.13 the palette's length is present even when there is no palette.
        let palette: Option<Vec<u16>> = if direct && p >= 393 {
            None
        } else {
            let listed = (0..r.len()?).map(|_| Ok(self.data.class_of(r.varint()?))).collect::<Res<Vec<_>>>()?;
            (!direct).then_some(listed)
        };
        let spanning = p < 735;
        let per_word = 64 / bits;
        let words = if p >= 770 { BLOCKS.div_ceil(per_word) } else { r.len()? };
        let raw = r.bytes(words.saturating_mul(8))?;
        if let Some(classes) = &palette
            && !classes.is_empty()
            && classes.iter().all(|c| *c == classes[0])
        {
            return Ok(Section::Uniform(classes[0]));
        }
        let word = |i: usize| raw.get(i * 8..i * 8 + 8).map_or(0, |b| u64::from_be_bytes(b.try_into().unwrap()));
        let mask = (1u64 << bits) - 1;
        Ok(Section::pack(&std::array::from_fn(|i| {
            let value = if spanning {
                let bit = i * bits;
                let (at, shift) = (bit / 64, bit % 64);
                let low = word(at) >> shift;
                let high = if shift + bits > 64 { word(at + 1) << (64 - shift) } else { 0 };
                (low | high) & mask
            } else {
                word(i / per_word) >> (i % per_word * bits) & mask
            };
            match &palette {
                Some(classes) => classes.get(value as usize).copied().unwrap_or(0),
                None => self.data.class_of(value as i32),
            }
        })))
    }

    fn skip_biomes(&self, r: &mut Reader) -> Res<()> {
        let bits = r.u8()? as usize;
        match bits {
            0 => drop(r.varint()?),
            1..=3 => {
                for _ in 0..r.len()? {
                    r.varint()?;
                }
            }
            _ => {}
        }
        let words = match (self.protocol >= 770, bits) {
            (false, _) => r.len()?,
            (true, 0) => 0,
            (true, 1..=32) => 64usize.div_ceil(64 / bits),
            _ => return Err(Short),
        };
        r.bytes(words.saturating_mul(8)).map(drop)
    }

    pub fn read_block_update(&mut self, r: &mut Reader) -> Res<()> {
        let pos = block_pos(self.protocol, r.i64()?);
        let state = r.varint()?;
        self.set_state(pos, state);
        Ok(())
    }

    pub fn read_block_updates(&mut self, r: &mut Reader) -> Res<()> {
        let p = self.protocol;
        if p < 751 {
            let (x, z) = (r.i32()?, r.i32()?);
            for _ in 0..r.len()? {
                let (horizontal, y) = (r.u8()? as i32, r.u8()? as i32);
                let state = r.varint()?;
                self.set_state([x * 16 + (horizontal >> 4), y, z * 16 + (horizontal & 15)], state);
            }
            return Ok(());
        }
        let section = r.i64()?;
        let base = [(section >> 42) as i32, (section << 44 >> 44) as i32, (section << 22 >> 42) as i32].map(|v| v << 4);
        if p < 763 {
            r.bool()?;
        }
        for _ in 0..r.len()? {
            let record = r.varlong()?;
            let at = |shift: i32| (record >> shift & 15) as i32;
            self.set_state([base[0] + at(8), base[1] + at(0), base[2] + at(4)], (record >> 12) as i32);
        }
        Ok(())
    }

    // ------------------------------------------------------------- queries

    /// Distance along a ray to the first solid block, or `None` within `reach`.
    pub fn ray(&self, from: [f64; 3], dir: [f64; 3], reach: f64) -> Option<f64> {
        self.hit(from, dir, reach).map(|h| h.distance)
    }

    /// The first solid block along a ray.
    pub fn hit(&self, from: [f64; 3], dir: [f64; 3], reach: f64) -> Option<Hit> {
        let mut cell = from.map(|v| v.floor() as i32);
        // Distance along the ray to the next cell border on each axis, and between borders.
        let step = dir.map(|d| if d > 0.0 { 1 } else { -1 });
        let gap = dir.map(|d| if d == 0.0 { f64::INFINITY } else { (1.0 / d).abs() });
        let mut next: [f64; 3] = std::array::from_fn(|a| {
            let inside = from[a] - cell[a] as f64;
            if dir[a] == 0.0 { f64::INFINITY } else { gap[a] * if dir[a] > 0.0 { 1.0 - inside } else { inside } }
        });
        loop {
            let origin = cell.map(f64::from);
            let hit = self.shape(cell).iter().filter_map(|b| {
                let min = std::array::from_fn(|a| origin[a] + b[a] as f64);
                let max = std::array::from_fn(|a| origin[a] + b[a + 3] as f64);
                ray_box(from, dir, min, max).map(|d| (d, side(from, dir, min, max)))
            });
            if let Some((distance, face)) = hit.min_by(|a, b| a.0.total_cmp(&b.0)).filter(|h| h.0 <= reach) {
                return Some(Hit { pos: cell, face, distance });
            }
            let axis = (0..3).min_by(|a, b| next[*a].total_cmp(&next[*b])).unwrap();
            if next[axis] > reach {
                return None;
            }
            cell[axis] += step[axis];
            next[axis] += gap[axis];
        }
    }
}

/// Where a ray enters a box; 0 when it starts inside.
pub fn ray_box(from: [f64; 3], dir: [f64; 3], min: [f64; 3], max: [f64; 3]) -> Option<f64> {
    let (mut near, mut far) = (0.0f64, f64::INFINITY);
    for a in 0..3 {
        if dir[a] == 0.0 {
            if from[a] < min[a] || from[a] > max[a] {
                return None;
            }
            continue;
        }
        let (t0, t1) = ((min[a] - from[a]) / dir[a], (max[a] - from[a]) / dir[a]);
        near = near.max(t0.min(t1));
        far = far.min(t0.max(t1));
    }
    (near <= far).then_some(near)
}

/// The side through which a ray enters a box: the last border it crosses on the way in.
fn side(from: [f64; 3], dir: [f64; 3], min: [f64; 3], max: [f64; 3]) -> u8 {
    let enter = |a: usize| match dir[a] {
        0.0 => f64::NEG_INFINITY,
        d => ((if d > 0.0 { min[a] } else { max[a] }) - from[a]) / d,
    };
    let axis = (0..3).max_by(|a, b| enter(*a).total_cmp(&enter(*b))).unwrap();
    [4, 0, 2][axis] + (dir[axis] < 0.0) as u8
}

fn index(x: i32, y: i32, z: i32) -> usize {
    ((y & 15) << 8 | (z & 15) << 4 | (x & 15)) as usize
}

/// Unpacks a block position; 1.14 moved the height to the low bits.
pub fn block_pos(protocol: i32, v: i64) -> Pos {
    if protocol < 477 {
        [(v >> 38) as i32, (v << 26 >> 52) as i32, (v << 38 >> 38) as i32]
    } else {
        [(v >> 38) as i32, (v << 52 >> 52) as i32, (v << 26 >> 38) as i32]
    }
}

pub fn pack_pos(protocol: i32, [x, y, z]: Pos) -> i64 {
    let (x, y, z) = (x as i64 & 0x3ffffff, y as i64 & 0xfff, z as i64 & 0x3ffffff);
    if protocol < 477 { x << 38 | y << 26 | z } else { x << 38 | z << 12 | y }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// An empty 26.3 world with loaded chunks around the origin.
    pub fn empty(protocol: i32) -> World {
        let mut world = World::new(protocol, Arc::new(Data::load(protocol).unwrap()));
        for x in -2..2 {
            for z in -2..2 {
                world.load_empty(x, z);
            }
        }
        world
    }

    /// The first state id of a class that satisfies `f`.
    pub fn state_where(world: &World, f: impl Fn(&Class, &[[f32; 6]]) -> bool) -> i32 {
        let data = &world.data;
        (0..data.state_count() as i32)
            .find(|s| {
                let class = &data.classes[data.class_of(*s) as usize];
                f(class, &data.shapes[class.shape as usize])
            })
            .unwrap()
    }

    #[test]
    fn sections_grow_and_keep_their_blocks() {
        let mut section = Section::Uniform(3);
        for i in 0..40 {
            section.set(i * 100, i as u16);
        }
        for i in 0..40 {
            assert_eq!(section.get(i * 100), i as u16);
            assert_eq!(section.get(i * 100 + 1), 3);
        }
    }

    #[test]
    fn extra_sections_are_ignored() {
        // A lobby in the End (16 sections) that sends 28 of them, all air.
        let mut packet = vec![0; 9];
        let body = [0, 0, 0, 0, 0, 0, 0, 1].repeat(28);
        super::super::buf::push_varint(&mut packet, body.len() as i32);
        packet.extend(&body);
        let mut world = World::new(777, Arc::new(Data::load(777).unwrap()));
        world.read_chunk(&mut Reader::new(&packet)).unwrap();
        assert!(world.is_loaded(0, 0) && world.shape([5, 200, 5]).is_empty());
        // The same bytes cut short are an error.
        packet.truncate(60);
        assert!(world.read_chunk(&mut Reader::new(&packet)).is_err());
    }

    #[test]
    fn positions_unpack() {
        let pack = |x: i64, y: i64, z: i64| (x & 0x3ffffff) << 38 | (z & 0x3ffffff) << 12 | y & 0xfff;
        assert_eq!(block_pos(777, pack(-5, -60, 1234567)), [-5, -60, 1234567]);
        let old = |x: i64, y: i64, z: i64| (x & 0x3ffffff) << 38 | (y & 0xfff) << 26 | z & 0x3ffffff;
        assert_eq!(block_pos(47, old(-5, 70, -1234567)), [-5, 70, -1234567]);
        for p in [47, 777] {
            assert_eq!(block_pos(p, pack_pos(p, [-5, 70, -1234567])), [-5, 70, -1234567]);
        }
    }

    #[test]
    fn rays_stop_at_walls() {
        let mut world = empty(777);
        world.set_state([3, 64, 0], 1);
        let hit = world.ray([0.5, 64.5, 0.5], [1.0, 0.0, 0.0], 5.0).unwrap();
        assert!((hit - 2.5).abs() < 1e-9);
        for (from, dir, face) in [([0.5, 64.5, 0.5], [1.0, 0.0, 0.0], 4), ([6.5, 64.5, 0.5], [-1.0, 0.0, 0.0], 5), ([3.5, 67.0, 0.5], [0.0, -1.0, 0.1], 1), ([3.5, 64.5, 3.5], [0.0, 0.0, -1.0], 3)] {
            let hit = world.hit(from, dir, 5.0).unwrap();
            assert_eq!((hit.pos, hit.face), ([3, 64, 0], face));
        }
        assert!(world.ray([0.5, 64.5, 0.5], [1.0, 0.0, 0.0], 2.0).is_none());
        assert!(world.ray([0.5, 64.5, 0.5], [-1.0, 0.0, 0.0], 5.0).is_none());
    }
}
