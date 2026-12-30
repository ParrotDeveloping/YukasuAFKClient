//! Players and creatures nearby: just enough to know what the crosshair points at.

use super::buf::{Reader, Res};
use super::data::Data;
use super::physics::Vec3;
use super::versions::Version;
use super::world::ray_box;
use std::collections::HashMap;

const MAX_ENTITIES: usize = 4000;
const PLAYER: u16 = u16::MAX;

#[derive(Clone, Copy, Debug)]
pub struct Entity {
    /// Position in `Data::entities`, or `PLAYER`.
    kind: u16,
    pub pos: Vec3,
}

impl Entity {
    pub fn is_player(&self) -> bool {
        self.kind == PLAYER
    }

    pub fn name<'a>(&self, data: &'a Data) -> &'a str {
        if self.is_player() { "Oyuncu" } else { &data.entities[self.kind as usize].name }
    }

    fn size(&self, data: &Data) -> (f64, f64) {
        if self.is_player() {
            return (0.6, 1.8);
        }
        let kind = &data.entities[self.kind as usize];
        (kind.width as f64, kind.height as f64)
    }
}

#[derive(Default)]
pub struct Entities {
    known: HashMap<i32, Entity>,
}

impl Entities {
    pub fn clear(&mut self) {
        self.known = HashMap::new();
    }

    pub fn get(&self, id: i32) -> Option<&Entity> {
        self.known.get(&id)
    }

    pub fn all(&self) -> impl Iterator<Item = &Entity> {
        self.known.values()
    }

    /// The entity a ray meets first, and how far away.
    pub fn target(&self, data: &Data, from: Vec3, dir: Vec3, reach: f64) -> Option<(i32, f64)> {
        let hits = self.known.iter().filter_map(|(id, e)| {
            let (width, height) = e.size(data);
            let min = [e.pos[0] - width / 2.0, e.pos[1], e.pos[2] - width / 2.0];
            let max = [e.pos[0] + width / 2.0, e.pos[1] + height, e.pos[2] + width / 2.0];
            ray_box(from, dir, min, max).filter(|d| *d <= reach).map(|d| (*id, d))
        });
        hits.min_by(|a, b| a.1.total_cmp(&b.1))
    }

    #[cfg(test)]
    pub fn put(&mut self, id: i32, pos: Vec3) {
        self.known.insert(id, Entity { kind: PLAYER, pos });
    }

    // ------------------------------------------------------------- packets

    /// Covers all three spawn packets; before 1.19 mobs and before 1.20.2 players had their own.
    /// Returns the id and the account of a player.
    pub fn spawn(&mut self, v: &Version, data: &Data, packet: i32, r: &mut Reader) -> Res<Option<(i32, u128)>> {
        let p = v.protocol;
        let id = r.varint()?;
        let uuid = if p >= 107 || packet == v.play_in.spawn_player { r.uuid()? } else { 0 };
        let kind = if packet == v.play_in.spawn_player {
            Some(PLAYER)
        } else {
            let mob = packet == v.play_in.spawn_living;
            let number = if p >= 477 || (mob && p >= 315) { r.varint()? } else { r.u8()? as i32 };
            let number = number + if p < 477 && !mob { 256 } else { 0 };
            let at = data.entities.iter().position(|k| k.id as i32 == number);
            at.filter(|at| data.entities[*at].pickable).map(|at| {
                if data.entities[at].name == "Player" { PLAYER } else { at as u16 }
            })
        };
        if let Some(kind) = kind
            && self.known.len() < MAX_ENTITIES
        {
            self.known.insert(id, Entity { kind, pos: position(p, r)? });
            return Ok((kind == PLAYER).then_some((id, uuid)));
        }
        Ok(None)
    }

    pub fn moved(&mut self, p: i32, r: &mut Reader) -> Res<()> {
        let id = r.varint()?;
        let Some(entity) = self.known.get_mut(&id) else { return Ok(()) };
        // Since 26.3 a packet may hold several smaller steps.
        let steps = if p >= 777 { r.varint()? as u32 >> 1 } else { 0 };
        for _ in 0..steps.max(1) {
            if steps > 0 {
                r.varint()?;
            }
            for a in &mut entity.pos {
                *a += if p < 107 { r.u8()? as i8 as f64 / 32.0 } else { r.i16()? as f64 / 4096.0 };
            }
        }
        Ok(())
    }

    pub fn teleported(&mut self, p: i32, r: &mut Reader) -> Res<()> {
        let id = r.varint()?;
        let Some(entity) = self.known.get_mut(&id) else { return Ok(()) };
        let pos = position(p, r)?;
        let mut relative = 0;
        if p >= 768 {
            r.bytes(24 + 8)?;
            relative = r.i32()?;
        }
        entity.pos = std::array::from_fn(|a| if relative >> a & 1 != 0 { entity.pos[a] + pos[a] } else { pos[a] });
        Ok(())
    }

    /// Since 1.21.2: the exact position, sent now and then.
    pub fn synced(&mut self, p: i32, r: &mut Reader) -> Res<()> {
        let id = r.varint()?;
        let Some(entity) = self.known.get_mut(&id) else { return Ok(()) };
        if p >= 777 && r.varint()? == 1 {
            for _ in 0..r.len()? {
                entity.pos = r.f64s()?;
                r.varint()?;
            }
            return Ok(());
        }
        entity.pos = r.f64s()?;
        Ok(())
    }

    /// Returns the removed ids.
    pub fn removed(&mut self, p: i32, r: &mut Reader) -> Res<Vec<i32>> {
        // 1.17 alone sent one packet per entity.
        let count = if p == 755 { 1 } else { r.len()? };
        let mut ids = Vec::new();
        for _ in 0..count {
            let id = r.varint()?;
            self.known.remove(&id);
            ids.push(id);
        }
        Ok(ids)
    }
}

fn position(p: i32, r: &mut Reader) -> Res<Vec3> {
    if p >= 107 {
        return r.f64s();
    }
    let mut pos = [0.0; 3];
    for v in &mut pos {
        *v = r.i32()? as f64 / 32.0;
    }
    Ok(pos)
}
