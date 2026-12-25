//! The player's inventory: reading item stacks in every version's format and throwing them away.

use super::buf::{Reader, Res, Writer};
use super::data::Data;
use super::nbt;
use super::text::Text;
use super::versions::Version;
use serde_json::Value;

/// Slots of the player's own window: 5-8 armor, 9-35 main part, 36-44 hotbar, 45 second hand.
pub const SLOTS: usize = 46;
pub const HOTBAR: usize = 36;
const MAX_LORE: usize = 24;

#[derive(Clone, Debug, Default)]
pub struct Item {
    pub id: i32,
    pub count: i32,
    pub damage: i32,
    pub max_damage: i32,
    /// Level of the efficiency enchantment, up to 1.20.4. Since 1.21 it is a player attribute.
    pub efficiency: i32,
    /// Set by the server or an anvil; otherwise the item's usual name applies.
    pub name: Option<Text>,
    pub lore: Vec<Text>,
}

pub struct Inventory {
    pub slots: [Option<Box<Item>>; SLOTS],
    /// Hotbar position in hand, 0-8.
    pub selected: usize,
    /// Changed since it was last shown.
    pub dirty: bool,
    /// An item came in a form we cannot read, so the ones after it are missing.
    pub unreadable: bool,
    /// Counter the server uses to notice clicks based on outdated content.
    state: i32,
    /// Another window (chest, menu) the server opened: its id and number of slots.
    pub open: Option<(i32, usize)>,
    action: i16,
}

impl Default for Inventory {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|_| None),
            selected: 0,
            dirty: true,
            unreadable: false,
            state: 0,
            open: None,
            action: 0,
        }
    }
}

impl Inventory {
    pub fn held(&self) -> Option<&Item> {
        self.slots[HOTBAR + self.selected].as_deref()
    }

    /// All items of a window at once.
    pub fn read_all(&mut self, v: &Version, data: &Data, r: &mut Reader) -> Res<()> {
        let window = window_id(v, r)?;
        let count = if v.protocol >= 756 {
            self.state = r.varint()?;
            r.len()?
        } else {
            r.i16()?.max(0) as usize
        };
        if window != 0 {
            self.open = Some((window, count));
        }
        self.unreadable = false;
        for slot in 0..count {
            match read_item(v.protocol, data, r) {
                Ok(item) => self.put(window, slot as i32, item),
                Err(_) => {
                    self.unreadable = true;
                    break;
                }
            }
        }
        self.dirty = true;
        Ok(())
    }

    pub fn read_slot(&mut self, v: &Version, data: &Data, r: &mut Reader) -> Res<()> {
        let window = window_id(v, r)?;
        if v.protocol >= 756 {
            self.state = r.varint()?;
        }
        let slot = r.i16()? as i32;
        let item = read_item(v.protocol, data, r)?;
        match window as i8 {
            // The mouse cursor, which we never use.
            -1 => {}
            -2 => self.put_player(slot, item),
            _ => self.put(window, slot, item),
        }
        Ok(())
    }

    /// Since 1.21.2: a slot of the player, independent of the open window.
    pub fn read_player_slot(&mut self, v: &Version, data: &Data, r: &mut Reader) -> Res<()> {
        let slot = r.varint()?;
        let item = read_item(v.protocol, data, r)?;
        self.put_player(slot, item);
        Ok(())
    }

    fn put(&mut self, window: i32, slot: i32, item: Option<Item>) {
        let slot = match self.open {
            _ if window == 0 => slot,
            // Every other window ends with the main part and the hotbar.
            Some((id, size)) if id == window => slot - size as i32 + 36 + 9,
            _ => return,
        };
        if window != 0 && slot < 9 {
            return;
        }
        if let Some(place) = usize::try_from(slot).ok().and_then(|s| self.slots.get_mut(s)) {
            *place = item.map(Box::new);
            self.dirty = true;
        }
    }

    /// The player's storage counts from the hotbar: 0-8, main 9-35, armor 36-39 from the feet up.
    fn put_player(&mut self, slot: i32, item: Option<Item>) {
        let slot = match slot {
            0..=8 => slot + 36,
            9..=35 => slot,
            36..=39 => 44 - slot,
            40 => 45,
            _ => return,
        };
        self.put(0, slot, item);
    }

    /// Throws one item or the whole stack out of a slot, like pressing Q over it.
    pub fn throw(&mut self, v: &Version, slot: usize, all: bool) -> Option<Writer> {
        let item = self.slots.get_mut(slot)?;
        let left = item.as_ref()?.count - 1;
        let emptied = all || left <= 0;
        if emptied {
            *item = None;
        } else {
            item.as_mut()?.count = left;
        }
        self.dirty = true;
        let p = v.protocol;
        let mut w = Writer::packet(v.play_out.click);
        // Window 0, our own; its id takes one byte in every version.
        w.u8(0);
        if p >= 756 {
            w.varint(self.state);
        }
        w.i16(slot as i16).u8(all as u8);
        if p < 755 {
            self.action = self.action.wrapping_add(1).max(1);
            w.i16(self.action);
        }
        const THROW: u8 = 4;
        w.u8(THROW);
        if p >= 755 {
            // The slots we expect to change. The server corrects us where only the count changes.
            if emptied {
                w.varint(1).i16(slot as i16);
                write_nothing(p, &mut w);
            } else {
                w.varint(0);
            }
        }
        write_nothing(p, &mut w);
        Some(w)
    }

    pub fn close(&mut self, v: &Version) -> Option<Writer> {
        let (id, _) = self.open.take()?;
        Some(close_window(v, id))
    }
}

pub fn close_window(v: &Version, id: i32) -> Writer {
    let mut w = Writer::packet(v.play_out.close_window);
    if v.protocol >= 768 {
        w.varint(id);
    } else {
        w.u8(id as u8);
    }
    w
}

pub fn window_id(v: &Version, r: &mut Reader) -> Res<i32> {
    if v.protocol >= 768 { r.varint() } else { Ok(r.u8()? as i32) }
}

/// An empty item stack.
pub fn write_nothing(protocol: i32, w: &mut Writer) {
    if protocol < 393 {
        w.i16(-1);
    } else {
        // "not present", or a count of zero: the same byte.
        w.u8(0);
    }
}

pub fn read_item(p: i32, data: &Data, r: &mut Reader) -> Res<Option<Item>> {
    let mut item = Item::default();
    if p >= 766 {
        item.count = r.varint()?;
        if item.count <= 0 {
            return Ok(None);
        }
        item.id = r.varint()?;
        read_components(data, r, &mut item)?;
        return Ok(Some(item));
    }
    if p < 393 {
        item.id = r.i16()? as i32;
        if item.id < 0 {
            return Ok(None);
        }
        item.count = r.u8()? as i8 as i32;
        item.damage = r.i16()? as i32;
    } else {
        if !r.bool()? {
            return Ok(None);
        }
        item.id = r.varint()?;
        item.count = r.u8()? as i8 as i32;
    }
    let tag = if p >= 764 { nbt::read_unnamed(r)? } else { nbt::read_named(r)? };
    let display = &tag["display"];
    let text = |v: &Value, json: bool| v.as_str().map(|s| if json { Text::from_json(s) } else { Text::legacy(s) });
    item.name = text(&display["Name"], p >= 393);
    if let Some(lines) = display["Lore"].as_array() {
        item.lore = lines.iter().take(MAX_LORE).filter_map(|l| text(l, p >= 477)).collect();
    }
    if let Some(damage) = tag["Damage"].as_i64() {
        item.damage = damage as i32;
    }
    let enchantments = tag[if p < 393 { "ench" } else { "Enchantments" }].as_array();
    // Number 32 before 1.13.
    let efficiency = |e: &&Value| match e["id"].as_str() {
        Some(id) => id.trim_start_matches("minecraft:") == "efficiency",
        None => e["id"] == 32,
    };
    let level = enchantments.and_then(|list| list.iter().find(efficiency)?["lvl"].as_i64());
    item.efficiency = level.unwrap_or(0).clamp(0, 255) as i32;
    Ok(Some(item))
}

fn read_components(data: &Data, r: &mut Reader, item: &mut Item) -> Res<()> {
    let known = &data.known;
    let (added, removed) = (r.len()?, r.len()?);
    for _ in 0..added {
        let id = r.varint()?;
        if id == known.custom_name {
            item.name = Some(Text::from_component(&nbt::read_unnamed(r)?));
        } else if id == known.item_name {
            let name = Text::from_component(&nbt::read_unnamed(r)?);
            item.name.get_or_insert(name);
        } else if id == known.lore {
            for _ in 0..r.len()? {
                let line = Text::from_component(&nbt::read_unnamed(r)?);
                if item.lore.len() < MAX_LORE {
                    item.lore.push(line);
                }
            }
        } else if id == known.damage {
            item.damage = r.varint()?;
        } else if id == known.max_damage {
            item.max_damage = r.varint()?;
        } else {
            data.skip_component(r, id)?;
        }
    }
    (0..removed).try_for_each(|_| r.varint().map(drop))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::by_protocol;

    #[test]
    fn slots_of_other_windows_map_to_the_inventory() {
        let v = by_protocol(777).unwrap();
        let data = Data::load(777).unwrap();
        let mut inventory = Inventory::default();
        // A chest of 27 slots plus our 36; the last one is the ninth hotbar slot.
        let mut w = Writer { data: Vec::new() };
        w.varint(3).varint(9).varint(63);
        for _ in 0..62 {
            w.varint(0);
        }
        w.varint(5).varint(1).varint(0).varint(0);
        inventory.read_all(v, &data, &mut Reader::new(&w.data)).unwrap();
        assert_eq!(inventory.slots[44].as_ref().map(|i| (i.id, i.count)), Some((1, 5)));
        assert_eq!(inventory.slots.iter().flatten().count(), 1);
        assert_eq!(inventory.open, Some((3, 63)));
    }

    #[test]
    fn throwing_updates_the_count() {
        let mut inventory = Inventory::default();
        inventory.slots[36] = Some(Box::new(Item { id: 1, count: 2, ..Item::default() }));
        for v in [47, 754, 755, 765, 769, 777].map(|p| by_protocol(p).unwrap()) {
            assert!(inventory.throw(v, 10, true).is_none());
        }
        let v = by_protocol(777).unwrap();
        assert_eq!(inventory.throw(v, 36, false).unwrap().data, [18, 0, 0, 0, 36, 0, 4, 0, 0]);
        assert_eq!(inventory.throw(v, 36, false).unwrap().data, [18, 0, 0, 0, 36, 0, 4, 1, 0, 36, 0, 0]);
        assert!(inventory.slots[36].is_none() && inventory.held().is_none());
    }
}
