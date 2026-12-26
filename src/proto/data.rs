//! What the game knows about blocks, items and entities, for one protocol version at a time.
//! Unpacked from `assets/data.bin`, which `tools/gen_data.js` produces.

use super::buf::{Reader, Res};
use flate2::{Decompress, FlushDecompress};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};

static PACKED: &[u8] = include_bytes!("../../assets/data.bin");
/// From `tools/gen_mining.js`.
static MINING: &[u8] = include_bytes!("../../assets/mining.bin");

/// Block properties that matter to a player's movement. The generator uses the same numbers.
pub mod flag {
    pub const CLIMB: u16 = 1;
    pub const WEB: u16 = 2;
    pub const BERRY: u16 = 4;
    pub const POWDER: u16 = 8;
    /// Soul sand and honey slow down walking.
    pub const SLOW: u16 = 16;
    pub const HONEY: u16 = 32;
    pub const SLIME: u16 = 64;
    pub const BED: u16 = 128;
    pub const BUBBLE_UP: u16 = 256;
    pub const BUBBLE_DOWN: u16 = 512;
    /// Fences, walls and gates: collision reaches above the block.
    pub const TALL: u16 = 1024;
    pub const AIR: u16 = 2048;
    /// Plain ice, which water does not treat as a wall.
    pub const ICE: u16 = 4096;
}

/// A collision box in block coordinates: min x, y, z, max x, y, z.
pub type Shape = Box<[[f32; 6]]>;

/// All block states that behave the same for movement and digging share one class.
#[derive(Clone, Copy, Debug)]
pub struct Class {
    pub shape: u16,
    pub friction: f32,
    pub flags: u16,
    /// 0 none; low bits hold the amount (8 is full), 64 marks falling, 128 lava.
    pub fluid: u8,
    /// Negative cannot be broken.
    pub hardness: f32,
    /// Kind of tool that helps: 1 pickaxe, 2 axe, 3 shovel, 4 hoe.
    pub tool: u8,
    /// What it has to be made of for full speed: 0 anything, 1 wood, 2 stone, 3 iron, 4 diamond.
    pub need: u8,
}

#[derive(Debug)]
pub struct EntityKind {
    pub id: u16,
    pub name: String,
    pub width: f32,
    pub height: f32,
    /// Whether the crosshair stops on it.
    pub pickable: bool,
}

/// One step of an item component's layout. Numbers point to other nodes.
#[derive(Debug)]
enum Node {
    Nothing,
    Varint,
    Bytes(usize),
    Text,
    Nbt,
    Optional(usize),
    List(usize),
    Sequence(Box<[usize]>),
    /// Chooses by the value read just before it.
    Choice(usize, Box<[(i32, usize)]>),
    /// A registry id plus one, or zero followed by the value itself.
    Holder(usize),
    HolderSet,
    Slot,
    Template,
    Component,
}

pub struct Data {
    pub shapes: Vec<Shape>,
    pub classes: Vec<Class>,
    states: Vec<u16>,
    item_names: Vec<Box<str>>,
    /// Names that depend on the damage value, up to 1.12: (item, damage, name).
    variants: Vec<(i32, i32, Box<str>)>,
    pub entities: Vec<EntityKind>,
    /// Ids of jump boost, levitation and slow falling.
    pub effects: [i32; 3],
    /// Numeric ids of `ATTRIBUTES`; -1 where the version sends names or lacks the attribute.
    pub attributes: [i32; 9],
    /// Ids of mining efficiency and block break speed.
    pub dig_attributes: [i32; 2],
    nodes: Vec<Node>,
    components: Vec<usize>,
    pub known: KnownComponents,
}

pub const ATTRIBUTES: [&str; 9] = [
    "movement_speed", "gravity", "jump_strength", "step_height", "movement_efficiency", "water_movement_efficiency",
    "friction_modifier", "air_drag_modifier", "bounciness",
];

/// Ids of the components shown in the inventory.
#[derive(Clone, Copy, Debug, Default)]
pub struct KnownComponents {
    pub custom_name: i32,
    pub item_name: i32,
    pub lore: i32,
    pub damage: i32,
    pub max_damage: i32,
}

impl Data {
    /// Like `load`, but accounts playing the same version share one copy.
    pub fn shared(protocol: i32) -> Option<Arc<Self>> {
        static LOADED: Mutex<Vec<(i32, Weak<Data>)>> = Mutex::new(Vec::new());
        let mut loaded = LOADED.lock().unwrap_or_else(PoisonError::into_inner);
        loaded.retain(|(_, data)| data.strong_count() > 0);
        if let Some(data) = loaded.iter().find(|(p, _)| *p == protocol).and_then(|(_, data)| data.upgrade()) {
            return Some(data);
        }
        let data = Arc::new(Self::load(protocol)?);
        loaded.push((protocol, Arc::downgrade(&data)));
        Some(data)
    }

    pub fn load(protocol: i32) -> Option<Self> {
        let mut data = Self::parse(&mut Reader::new(&unpack(PACKED, protocol)?)).ok()?;
        data.add_mining(&mut Reader::new(&unpack(MINING, protocol)?)).ok()?;
        Some(data)
    }

    /// Splits the movement classes by how their blocks are dug.
    fn add_mining(&mut self, r: &mut Reader) -> Res<()> {
        let kinds = list(r, |r| Ok((r.f32()?, r.u8()?, r.u8()?)))?;
        let mut known: HashMap<(u16, usize), u16> = HashMap::new();
        let mut taken = vec![false; self.classes.len()];
        let mut at = 0;
        for (count, kind) in list(r, |r| Ok((r.len()?, r.len()?)))? {
            let (hardness, tool, need) = *kinds.get(kind).ok_or(super::buf::Short)?;
            for state in self.states.iter_mut().skip(at).take(count) {
                let old = *state;
                *state = *known.entry((old, kind)).or_insert_with(|| {
                    let class = Class { hardness, tool, need, ..self.classes[old as usize] };
                    if !std::mem::replace(&mut taken[old as usize], true) {
                        self.classes[old as usize] = class;
                        return old;
                    }
                    self.classes.push(class);
                    self.classes.len() as u16 - 1
                });
            }
            at += count;
        }
        self.dig_attributes = ids(r)?;
        Ok(())
    }

    fn parse(r: &mut Reader) -> Res<Self> {
        let shapes = list(r, |r| {
            list(r, |r| {
                let mut b = [0.0; 6];
                for v in &mut b {
                    *v = r.i16()? as f32 / 1024.0;
                }
                Ok(b)
            })
            .map(Vec::into_boxed_slice)
        })?;
        let classes = list(r, |r| {
            Ok(Class {
                shape: r.varint()? as u16,
                friction: [0.6, 0.98, 0.989, 0.8][r.u8()? as usize & 3],
                flags: r.varint()? as u16,
                fluid: r.u8()?,
                hardness: 0.0,
                tool: 0,
                need: 0,
            })
        })?;
        let mut states = Vec::new();
        for (count, class) in list(r, |r| Ok((r.len()?, r.varint()? as u16)))? {
            states.extend(std::iter::repeat_n(class, count));
        }
        states.shrink_to_fit();
        let item_names = list(r, |r| Ok(r.string()?.into()))?;
        let variants = list(r, |r| Ok((r.varint()?, r.varint()?, r.string()?.into())))?;
        let entities = list(r, |r| {
            Ok(EntityKind {
                id: r.varint()? as u16,
                name: r.string()?.to_owned(),
                width: r.varint()? as f32 / 1024.0,
                height: r.varint()? as f32 / 1024.0,
                pickable: r.bool()?,
            })
        })?;
        let effects = ids(r)?;
        let attributes = ids(r)?;
        let mut data = Self {
            shapes, classes, states, item_names, variants, entities, effects, attributes, dig_attributes: [-1; 2],
            nodes: Vec::new(), components: Vec::new(), known: KnownComponents::default(),
        };
        if !r.rest().is_empty() {
            data.nodes = list(r, |r| {
                Ok(match r.u8()? {
                    0 => Node::Nothing,
                    1 => Node::Varint,
                    2 => Node::Bytes(r.len()?),
                    3 => Node::Text,
                    4 => Node::Nbt,
                    5 => Node::Optional(r.len()?),
                    6 => Node::List(r.len()?),
                    7 => Node::Sequence(list(r, Reader::len)?.into()),
                    8 => Node::Choice(r.len()?, list(r, |r| Ok((r.varint()?, r.len()?)))?.into()),
                    9 => Node::Holder(r.len()?),
                    10 => Node::HolderSet,
                    11 => Node::Slot,
                    12 => Node::Template,
                    _ => Node::Component,
                })
            })?;
            data.components = list(r, Reader::len)?;
            let [custom_name, item_name, lore, damage, max_damage] = ids(r)?;
            data.known = KnownComponents { custom_name, item_name, lore, damage, max_damage };
        }
        Ok(data)
    }

    pub fn class_of(&self, state: i32) -> u16 {
        // State 0 is air in every version, and so is class 0.
        self.states.get(state as usize).copied().unwrap_or(0)
    }

    pub fn state_count(&self) -> usize {
        self.states.len()
    }

    pub fn item_name(&self, id: i32, damage: i32) -> &str {
        let variant = self.variants.iter().find(|(i, d, _)| (*i, *d) == (id, damage));
        let name = variant.map(|(_, _, name)| name).or_else(|| self.item_names.get(id as usize));
        name.map_or("Bilinmeyen eşya", |n| n)
    }

    /// Steps over the value of one item component.
    pub fn skip_component(&self, r: &mut Reader, id: i32) -> Res<()> {
        let node = *self.components.get(id as usize).ok_or(super::buf::Short)?;
        self.skip(r, node, 0, 0).map(drop)
    }

    /// Steps over the added and removed components that follow an item id.
    pub fn skip_patch(&self, r: &mut Reader, depth: u32) -> Res<()> {
        let (added, removed) = (r.len()?, r.len()?);
        for _ in 0..added {
            let node = *self.components.get(r.len()?).ok_or(super::buf::Short)?;
            self.skip(r, node, 0, depth + 1)?;
        }
        (0..removed).try_for_each(|_| r.varint().map(drop))
    }

    /// Returns the value when it is a small number, because a `Choice` may follow.
    fn skip(&self, r: &mut Reader, node: usize, previous: i32, depth: u32) -> Res<i32> {
        if depth > 64 {
            return Err(super::buf::Short);
        }
        let next = depth + 1;
        match self.nodes.get(node).ok_or(super::buf::Short)? {
            Node::Nothing => {}
            Node::Varint => return r.varint(),
            Node::Bytes(1) => return Ok(r.u8()? as i32),
            Node::Bytes(n) => drop(r.bytes(*n)?),
            Node::Text => drop(r.byte_array()?),
            Node::Nbt => super::nbt::skip_unnamed(r)?,
            Node::Optional(inner) => {
                if r.bool()? {
                    self.skip(r, *inner, 0, next)?;
                }
            }
            Node::List(inner) => {
                for _ in 0..r.len()? {
                    self.skip(r, *inner, 0, next)?;
                }
            }
            Node::Sequence(items) => {
                let mut last = 0;
                for item in items {
                    last = self.skip(r, *item, last, next)?;
                }
                // A sequence of one is just a name for its content.
                if items.len() == 1 {
                    return Ok(last);
                }
            }
            Node::Choice(default, cases) => {
                let chosen = cases.iter().find(|(v, _)| *v == previous).map_or(*default, |(_, n)| *n);
                self.skip(r, chosen, 0, next)?;
            }
            Node::Holder(inner) => {
                if r.varint()? == 0 {
                    self.skip(r, *inner, 0, next)?;
                }
            }
            Node::HolderSet => match r.len()? {
                0 => drop(r.byte_array()?),
                n => (1..n).try_for_each(|_| r.varint().map(drop))?,
            },
            Node::Slot => {
                if r.varint()? > 0 {
                    r.varint()?;
                    self.skip_patch(r, next)?;
                }
            }
            Node::Template => {
                r.varint()?;
                r.varint()?;
                self.skip_patch(r, next)?;
            }
            Node::Component => {
                let node = *self.components.get(r.len()?).ok_or(super::buf::Short)?;
                self.skip(r, node, 0, next)?;
            }
        }
        Ok(0)
    }
}

/// The block of one protocol version out of a file with all of them.
fn unpack(file: &[u8], protocol: i32) -> Option<Vec<u8>> {
    let mut r = Reader::new(file);
    let index = list(&mut r, |r| Ok((r.varint()?, r.len()?))).ok()?;
    let mut at = 0;
    for (found, len) in index {
        if found == protocol {
            let packed = r.rest().get(at..at + len)?;
            // The largest table is about 100 KB unpacked.
            let mut raw = Vec::with_capacity(128 << 10);
            Decompress::new(true).decompress_vec(packed, &mut raw, FlushDecompress::Finish).ok()?;
            return Some(raw);
        }
        at += len;
    }
    None
}

fn list<'a, T>(r: &mut Reader<'a>, item: impl Fn(&mut Reader<'a>) -> Res<T>) -> Res<Vec<T>> {
    (0..r.len()?).map(|_| item(r)).collect()
}

/// Ids are stored plus one, so that "missing" fits.
fn ids<const N: usize>(r: &mut Reader) -> Res<[i32; N]> {
    let mut out = [-1; N];
    for id in &mut out {
        *id = r.varint()? - 1;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::versions::VERSIONS;

    #[test]
    fn every_version_has_data() {
        for v in VERSIONS {
            let data = Data::load(v.protocol).unwrap_or_else(|| panic!("{}", v.name));
            assert_eq!(data.class_of(0), 0);
            assert_eq!(data.classes[0].flags, flag::AIR);
            // Stone is state 1 since the flattening and 1 << 4 before it.
            let stone = data.classes[data.class_of(if v.protocol < 393 { 16 } else { 1 }) as usize];
            assert_eq!(*data.shapes[stone.shape as usize], [[0.0, 0.0, 0.0, 1.0, 1.0, 1.0]], "{}", v.name);
            assert_eq!((stone.hardness, stone.tool, stone.need), (1.5, 1, 1), "{}", v.name);
            assert_eq!(data.item_name(1, 0), "Stone");
            assert!(data.entities.iter().any(|e| e.name == "Zombie" && e.pickable && e.height > 1.7), "{}", v.name);
            assert_eq!(data.components.is_empty(), v.protocol < 766);
        }
        assert!(Data::load(1).is_none());
    }
}
