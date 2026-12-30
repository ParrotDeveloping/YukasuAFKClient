//! The player in the world: keeps track of what surrounds them, moves them like the game would,
//! and turns the user's wishes (walk, hit, throw) into packets. Knows nothing about sockets, so
//! every packet it wants to send is collected in `out`.

use super::buf::{Reader, Res, Writer};
use super::data::{ATTRIBUTES, Data};
use super::entities::Entities;
use super::items::{self, Inventory, Item};
use super::map::{self, Map};
use super::nbt;
use super::people::People;
use super::physics::{Body, Input, Vec3, look};
use super::text::Text;
use super::versions::Version;
use super::world::World;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::Arc;

mod hands;

const TICKS_PER_SECOND: u32 = 20;
/// How far a player can hit.
const REACH: f64 = 3.0;
/// How far the panel names what the crosshair points at.
const SIGHT: f64 = 6.0;
/// After this long without our own chunk we stop waiting for it (some lobbies send none).
const CHUNK_WAIT: u32 = 5 * TICKS_PER_SECOND;
/// Ticks between two looks at where the others went.
const FOLLOW_TICKS: u32 = 5;
/// A jump of this many blocks takes us to other people.
const ELSEWHERE: f64 = 16.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Action {
    /// Left click: hits whatever the crosshair points at, or the air.
    Hit,
    /// Right click with the item in hand.
    Use,
    Jump,
    /// A short step forward and back.
    Step,
    /// Throws away the stack in hand.
    Throw,
    Say(String),
    /// Keeps the left button down: digs whatever block is ahead, one after the other.
    HoldLeft,
    /// Keeps the right button down: eats, fishes, places blocks...
    HoldRight,
}

impl Action {
    /// Runs all the time instead of once in a while.
    pub fn is_held(&self) -> bool {
        matches!(self, Self::HoldLeft | Self::HoldRight)
    }
}

/// Something to repeat.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub action: Action,
    /// Seconds between two runs; means nothing for buttons held down.
    pub every: u32,
    pub on: bool,
}

/// What the control panel shows a few times a second.
#[derive(Debug)]
pub struct Status {
    pub pos: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub on_ground: bool,
    pub riding: bool,
    pub flying: bool,
    /// Blocks around us are unknown, so walking and knockback are off.
    pub blind: bool,
    /// Name, distance and whether it can be hit from here.
    pub target: Option<(String, f64, bool)>,
    /// Title of a menu the server opened.
    pub menu: Option<String>,
    pub map: Map,
}

#[derive(Debug)]
pub struct ItemView {
    pub slot: usize,
    pub count: i32,
    pub kind: String,
    /// Differs from `kind` when the server or an anvil renamed the item.
    pub name: Text,
    pub lore: Vec<Text>,
    /// Uses left and in total, when known.
    pub wear: Option<(i32, i32)>,
}

#[derive(Debug)]
pub struct InventoryView {
    pub selected: usize,
    pub unreadable: bool,
    pub items: Vec<ItemView>,
}

struct Dimension {
    name: String,
    min_y: i32,
    height: i32,
}

/// The parts of our state the server already knows.
#[derive(Default)]
struct Sent {
    pos: Vec3,
    rot: [f32; 2],
    on_ground: bool,
    blocked: bool,
    input: Input,
    /// Ticks since the last position.
    idle: u32,
}

pub struct Game {
    v: &'static Version,
    data: Arc<Data>,
    pub world: World,
    pub body: Body,
    entities: Entities,
    pub people: People,
    pub inventory: Inventory,
    pub out: Vec<Writer>,
    /// Messages repeated tasks want to send.
    pub say: Vec<String>,
    dimensions: Vec<Dimension>,
    me: i32,
    riding: Option<i32>,
    flying: bool,
    alive: bool,
    /// Why we died, which the server tells just before it takes the last heart.
    last_words: String,
    /// The first position arrived.
    placed: bool,
    /// The surroundings arrived and the player started to move.
    ready: bool,
    waited: u32,
    blind: bool,
    menu: Option<String>,
    sent: Sent,
    sequence: i32,
    clock: u32,
    pub anti_afk: bool,
    held: Input,
    script: VecDeque<(Input, u32)>,
    tasks: Vec<(Task, u32)>,
    hands: hands::Hands,
}

impl Game {
    pub fn new(v: &'static Version, data: Arc<Data>) -> Self {
        Self {
            v,
            world: World::new(v.protocol, data.clone()),
            body: Body::new(v.protocol),
            data,
            entities: Entities::default(),
            people: People::default(),
            inventory: Inventory::default(),
            out: Vec::new(),
            say: Vec::new(),
            dimensions: Vec::new(),
            me: 0,
            riding: None,
            flying: false,
            alive: true,
            last_words: String::new(),
            placed: false,
            ready: false,
            waited: 0,
            blind: false,
            menu: None,
            sent: Sent::default(),
            sequence: 0,
            clock: 0,
            anti_afk: false,
            held: Input::default(),
            script: VecDeque::new(),
            tasks: Vec::new(),
            hands: hands::Hands::new(),
        }
    }

    /// Whether a packet of the play phase is one of ours.
    pub fn wants(v: &Version, id: i32) -> bool {
        let i = &v.play_in;
        [
            i.chunk, i.chunk_bulk, i.unload_chunk, i.block_update, i.blocks_update, i.explosion, i.velocity,
            i.respawn, i.abilities, i.rotation, i.held_slot, i.window_items, i.set_slot, i.player_slot,
            i.open_window, i.close_window, i.spawn, i.spawn_living, i.spawn_player, i.entity_move,
            i.entity_move_look, i.entity_teleport, i.entity_sync, i.remove_entities, i.attributes, i.effect,
            i.effect_end, i.passengers, i.attach, i.player_info, i.player_remove, i.entity_event, i.death,
        ]
        .contains(&id)
    }

    pub fn is_blind(&self) -> bool {
        self.blind
    }

    /// Ticks since the connection began.
    pub fn clock(&self) -> u32 {
        self.clock
    }

    // ------------------------------------------------------------- packets

    pub fn packet(&mut self, id: i32, r: &mut Reader) -> Res<()> {
        let v = self.v;
        let (i, p) = (&v.play_in, v.protocol);
        if id == i.chunk || id == i.chunk_bulk {
            let read = if id == i.chunk { self.world.read_chunk(r) } else { self.world.read_bulk(r) };
            // Standing still is better than falling through a floor we could not read.
            self.blind |= read.is_err();
            self.world.trim(self.body.pos);
            return read;
        } else if id == i.unload_chunk {
            let (a, b) = (r.i32()?, r.i32()?);
            let (x, z) = if p >= 764 { (b, a) } else { (a, b) };
            self.world.unload(x, z);
        } else if id == i.block_update {
            self.world.read_block_update(r)?;
        } else if id == i.blocks_update {
            self.world.read_block_updates(r)?;
        } else if id == i.entity_move || id == i.entity_move_look {
            self.entities.moved(p, r)?;
        } else if id == i.entity_teleport {
            self.entities.teleported(p, r)?;
        } else if id == i.entity_sync {
            self.entities.synced(p, r)?;
        } else if id == i.spawn || id == i.spawn_living || id == i.spawn_player {
            if let Some((id, uuid)) = self.entities.spawn(v, &self.data, id, r)?
                && let Some(e) = self.entities.get(id)
            {
                self.people.came(id, uuid, e.pos, self.body.pos, self.clock);
            }
        } else if id == i.remove_entities {
            let removed = self.entities.removed(p, r)?;
            removed.iter().for_each(|id| self.people.left(*id, self.clock));
            if self.riding.is_some_and(|vehicle| removed.contains(&vehicle)) {
                self.riding = None;
            }
        } else if id == i.velocity {
            if r.varint()? == self.me {
                self.body.vel = if p >= 773 {
                    r.packed_velocity()?
                } else {
                    [r.i16()?, r.i16()?, r.i16()?].map(|v| v as f64 / 8000.0)
                };
            }
        } else if id == i.explosion {
            self.explosion(r)?;
        } else if id == i.passengers {
            let vehicle = r.varint()?;
            let aboard = (0..r.len()?).map(|_| r.varint()).collect::<Res<Vec<_>>>()?.contains(&self.me);
            if aboard {
                self.riding = Some(vehicle);
            } else if self.riding == Some(vehicle) {
                self.riding = None;
            }
        } else if id == i.attach {
            let (entity, vehicle, leash) = (r.i32()?, r.i32()?, r.bool()?);
            if entity == self.me && !leash {
                self.riding = (vehicle >= 0).then_some(vehicle);
            }
        } else if id == i.attributes {
            self.attributes(r)?;
        } else if id == i.effect || id == i.effect_end {
            if r.varint()? == self.me {
                let effect = if p >= 758 { r.varint()? } else { r.u8()? as i32 };
                let level = match id == i.effect {
                    true if p >= 766 => Some(r.varint()?),
                    true => Some(r.u8()? as i8 as i32),
                    false => None,
                };
                if let Some(at) = self.data.effects.iter().position(|e| *e == effect) {
                    self.body.traits.effects[at] = level;
                }
                // Haste and mining fatigue are always listed just before jump boost.
                let jump = self.data.effects[0];
                if let Some(at) = [jump - 5, jump - 4].iter().position(|e| *e == effect) {
                    self.hands.effects[at] = level;
                }
            }
        } else if id == i.abilities {
            self.flying = r.u8()? & 2 != 0;
        } else if id == i.rotation {
            let yaw = r.f32()?;
            let add_yaw = p >= 773 && r.bool()?;
            let pitch = r.f32()?;
            let add_pitch = p >= 773 && r.bool()?;
            self.body.yaw = if add_yaw { self.body.yaw + yaw } else { yaw };
            self.body.pitch = (if add_pitch { self.body.pitch + pitch } else { pitch }).clamp(-90.0, 90.0);
            self.send_move(false, true, 0);
        } else if id == i.window_items {
            self.inventory.read_all(v, &self.data, r)?;
        } else if id == i.set_slot {
            self.inventory.read_slot(v, &self.data, r)?;
        } else if id == i.player_slot {
            self.inventory.read_player_slot(v, &self.data, r)?;
        } else if id == i.held_slot {
            self.inventory.selected = (r.u8()? as usize).min(8);
            self.inventory.dirty = true;
        } else if id == i.open_window {
            let window = if p >= 477 { r.varint()? } else { r.u8()? as i32 };
            if p >= 477 {
                r.varint()?;
            } else {
                r.string()?;
            }
            let title = if p >= 765 { Text::from_component(&nbt::read_unnamed(r)?) } else { Text::from_json(r.string()?) };
            self.inventory.open = Some((window, 0));
            self.menu = Some(title.plain());
        } else if id == i.close_window {
            self.inventory.open = None;
            self.menu = None;
        } else if id == i.respawn {
            self.respawn(r)?;
        } else if id == i.player_info {
            self.people.listed(p, r)?;
        } else if id == i.player_remove {
            self.people.unlisted(r)?;
        } else if id == i.entity_event {
            const DEATH: u8 = 3;
            let (entity, event) = (r.i32()?, r.u8()?);
            if event == DEATH {
                self.people.died(entity, self.body.pos);
            }
        } else if id == i.death {
            // Until 1.16 the same packet also told when a fight began and ended.
            if p < 755 && r.varint()? != 2 {
                return Ok(());
            }
            r.varint()?;
            if p < 763 {
                r.i32()?;
            }
            let text = if p >= 765 { Text::from_component(&nbt::read_unnamed(r)?) } else { Text::from_json(r.string()?) };
            self.last_words = text.plain();
        }
        Ok(())
    }

    /// Reads the packet that opens the play phase. Returns the registries older versions put there.
    pub fn login(&mut self, r: &mut Reader) -> Res<Value> {
        let p = self.v.protocol;
        self.me = r.i32()?;
        // Networks send this again when they move the player to another of their servers.
        self.start_over();
        self.placed = false;
        if p < 735 {
            r.u8()?;
            let dimension = if p < 108 { r.u8()? as i8 as i32 } else { r.i32()? };
            self.enter(0, 256, dimension == 0);
            return Ok(Value::Null);
        }
        let mut registries = Value::Null;
        if p >= 751 {
            r.bool()?;
        }
        if p < 764 {
            r.u16()?;
        }
        for _ in 0..r.len()? {
            r.string()?;
        }
        if p >= 764 {
            for _ in 0..3 {
                r.varint()?;
            }
            r.bytes(3)?;
        } else {
            registries = nbt::read_named(r)?;
            self.add_dimensions(&registries);
        }
        self.enter_dimension(r)?;
        Ok(registries)
    }

    fn respawn(&mut self, r: &mut Reader) -> Res<()> {
        if self.v.protocol < 735 {
            let dimension = r.i32()?;
            self.enter(0, 256, dimension == 0);
        } else {
            self.enter_dimension(r)?;
        }
        self.start_over();
        Ok(())
    }

    fn start_over(&mut self) {
        self.body.respawn();
        self.hands = hands::Hands::new();
        self.alive = true;
        self.riding = None;
        self.inventory.open = None;
        self.menu = None;
        self.script.clear();
    }

    fn enter_dimension(&mut self, r: &mut Reader) -> Res<()> {
        let p = self.v.protocol;
        let range = |v: &Value| Some((v["min_y"].as_i64()? as i32, v["height"].as_i64()? as i32));
        let found = match p {
            766.. => self.dimensions.get(r.len()?).map(|d| (d.min_y, d.height)),
            751..759 => range(&nbt::read_named(r)?),
            _ => {
                let name = r.string()?;
                self.dimensions.iter().find(|d| d.name == name).map(|d| (d.min_y, d.height))
            }
        };
        let (min_y, height) = found.unwrap_or((0, 256));
        self.enter(min_y, height, true);
        Ok(())
    }

    fn enter(&mut self, min_y: i32, height: i32, sky_light: bool) {
        self.world.enter(min_y, height, sky_light);
        self.entities.clear();
        self.people.left_all(self.clock);
        self.people.moved_us(self.clock);
        self.blind = false;
        self.leave_ready();
    }

    /// The next place has to load before the player may move again.
    pub fn leave_ready(&mut self) {
        self.ready = false;
        self.waited = 0;
    }

    /// Learns the height of each kind of world from the all-in-one registry blob (1.16 - 1.20.4).
    pub fn add_dimensions(&mut self, registries: &Value) {
        let Some(entries) = registries["minecraft:dimension_type"]["value"].as_array() else { return };
        self.dimensions.clear();
        for entry in entries {
            self.add_dimension(entry["name"].as_str().unwrap_or(""), &entry["element"]);
        }
    }

    pub fn clear_dimensions(&mut self) {
        self.dimensions.clear();
    }

    pub fn add_dimension(&mut self, name: &str, data: &Value) {
        let number = |key: &str, default: i64| data[key].as_i64().unwrap_or(default) as i32;
        self.dimensions.push(Dimension { name: name.to_owned(), min_y: number("min_y", 0), height: number("height", 256) });
    }

    fn explosion(&mut self, r: &mut Reader) -> Res<()> {
        let p = self.v.protocol;
        if p >= 768 {
            r.bytes(24)?;
            if p >= 773 {
                r.bytes(8)?;
            }
            if r.bool()? {
                let push: Vec3 = r.f64s()?;
                self.body.vel = std::array::from_fn(|a| self.body.vel[a] + push[a]);
            }
            return Ok(());
        }
        let center: Vec3 = if p >= 761 { r.f64s()? } else { [r.f32()?, r.f32()?, r.f32()?].map(f64::from) };
        r.f32()?;
        let count = if p >= 755 { r.len()? } else { r.i32()?.max(0) as usize };
        for _ in 0..count {
            let offset = [r.u8()?, r.u8()?, r.u8()?].map(|v| v as i8 as i32);
            self.world.set_state(std::array::from_fn(|a| center[a].floor() as i32 + offset[a]), 0);
        }
        for v in &mut self.body.vel {
            *v += r.f32()? as f64;
        }
        Ok(())
    }

    fn attributes(&mut self, r: &mut Reader) -> Res<()> {
        let p = self.v.protocol;
        if r.varint()? != self.me {
            return Ok(());
        }
        let count = if p >= 755 { r.len()? } else { r.i32()?.max(0) as usize };
        for _ in 0..count {
            let mut dig = None;
            let at = if p >= 766 {
                let id = r.varint()?;
                dig = self.data.dig_attributes.iter().position(|a| *a == id);
                self.data.attributes.iter().position(|a| *a == id)
            } else {
                let name = r.string()?;
                // "generic.movementSpeed" until 1.15, "minecraft:generic.movement_speed" after.
                let name = name.rsplit('.').next().unwrap_or(name);
                ATTRIBUTES.iter().position(|a| a.replace('_', "").eq_ignore_ascii_case(&name.replace('_', "")))
            };
            let base = r.f64()?;
            let (mut added, mut scaled, mut multiplied) = (base, 1.0, 1.0);
            for _ in 0..r.len()? {
                if p >= 767 {
                    r.string()?;
                } else {
                    r.uuid()?;
                }
                let amount = r.f64()?;
                match r.u8()? {
                    0 => added += amount,
                    1 => scaled += amount,
                    _ => multiplied *= 1.0 + amount,
                }
            }
            let value = added * scaled * multiplied;
            if let Some(at) = at
                && value.is_finite()
            {
                self.body.traits.attributes[at] = value;
            }
            if let Some(at) = dig
                && value.is_finite()
            {
                self.hands.attributes[at] = value;
            }
        }
        Ok(())
    }

    /// The server moved the player. Everything after the packet's id is in `r`.
    pub fn teleported(&mut self, r: &mut Reader) -> Res<()> {
        let p = self.v.protocol;
        let mut teleport = if p >= 768 { r.varint()? } else { 0 };
        let pos: Vec3 = r.f64s()?;
        let vel: Vec3 = if p >= 768 { r.f64s()? } else { [0.0; 3] };
        let rot = [r.f32()?, r.f32()?];
        let flags = if p >= 768 { r.i32()? } else { r.u8()? as i32 };
        let before = self.body.pos;
        if (107..768).contains(&p) {
            teleport = r.varint()?;
        }
        let body = &mut self.body;
        for a in 0..3 {
            let relative = flags & (1 << a) != 0;
            body.pos[a] = if relative { body.pos[a] + pos[a] } else { pos[a] };
            let keep = if p >= 768 { flags & (32 << a) != 0 } else { relative };
            body.vel[a] = if keep { body.vel[a] + vel[a] } else { vel[a] };
        }
        if (0..3).any(|a| (body.pos[a] - before[a]).abs() > ELSEWHERE) {
            self.people.moved_us(self.clock);
        }
        body.yaw = if flags & 8 != 0 { body.yaw + rot[0] } else { rot[0] };
        body.pitch = (if flags & 16 != 0 { body.pitch + rot[1] } else { rot[1] }).clamp(-90.0, 90.0);
        if self.v.play_out.teleport_confirm >= 0 {
            let mut w = Writer::packet(self.v.play_out.teleport_confirm);
            w.varint(teleport);
            if p >= 777 {
                // Since 26.3 the confirmation itself carries where we ended up.
                w.f64(body.pos[0]).f64(body.pos[1]).f64(body.pos[2]).f32(body.yaw).f32(body.pitch);
            }
            self.out.push(w);
        }
        if p < 777 {
            self.send_move(true, true, 0);
        }
        self.placed = true;
        Ok(())
    }

    pub fn health(&mut self, health: f32) {
        let was_alive = std::mem::replace(&mut self.alive, health > 0.0);
        if was_alive && !self.alive {
            self.people.we_died(self.body.pos, std::mem::take(&mut self.last_words));
        }
    }

    // --------------------------------------------------------------- wishes

    pub fn walk(&mut self, input: Input) {
        self.held = input;
    }

    pub fn turn(&mut self, yaw: f32, pitch: f32) {
        self.body.yaw += yaw;
        self.body.pitch = (self.body.pitch + pitch).clamp(-90.0, 90.0);
    }

    pub fn select(&mut self, slot: usize) {
        if slot < 9 && slot != self.inventory.selected {
            self.inventory.selected = slot;
            self.inventory.dirty = true;
            let mut w = Writer::packet(self.v.play_out.held_slot);
            w.i16(slot as i16);
            self.out.push(w);
        }
    }

    pub fn throw(&mut self, slot: usize, all: bool) {
        self.close_menu();
        if let Some(click) = self.inventory.throw(self.v, slot, all) {
            // Clicking means having the inventory open, so we close it again.
            self.out.push(click);
            self.out.push(items::close_window(self.v, 0));
        }
    }

    pub fn close_menu(&mut self) {
        self.menu = None;
        self.out.extend(self.inventory.close(self.v));
    }

    /// Replaces the repeated tasks. Unchanged ones keep their rhythm.
    pub fn set_tasks(&mut self, tasks: &[Task]) {
        let old = std::mem::take(&mut self.tasks);
        self.tasks = tasks
            .iter()
            .map(|t| {
                let due = old.iter().find(|(o, _)| o == t).map(|(_, due)| *due);
                (t.clone(), due.unwrap_or(self.clock + t.every.min(5) * TICKS_PER_SECOND))
            })
            .collect();
    }

    pub fn act(&mut self, action: &Action) {
        if !self.ready || !self.alive {
            return;
        }
        match action {
            Action::Say(text) => return self.say.push(text.clone()),
            Action::Jump => return self.script.push_back((Input { jump: true, ..Input::default() }, 2)),
            Action::Step => {
                let ahead = Input { forward: 1, ..Input::default() };
                self.script.push_back((ahead, 5));
                self.script.push_back((Input::default(), 5));
                return self.script.push_back((Input { forward: -1, ..ahead }, 5));
            }
            // Taken care of every tick.
            Action::HoldLeft | Action::HoldRight => return,
            _ => self.close_menu(),
        }
        let p = self.v.protocol;
        let o = &self.v.play_out;
        match action {
            Action::Hit => {
                let target = self.target(REACH);
                // The game swings before the hit in 1.8 and after it since.
                if p < 107 {
                    self.swing();
                }
                if let Some((id, _)) = target {
                    let mut w = Writer::packet(if o.attack >= 0 { o.attack } else { o.interact });
                    w.varint(id);
                    if o.attack < 0 {
                        w.varint(1);
                        if p >= 735 {
                            w.bool(false);
                        }
                    }
                    self.out.push(w);
                }
                if p >= 107 {
                    self.swing();
                }
            }
            Action::Use => self.click_right(),
            Action::Throw => {
                let held = &mut self.inventory.slots[items::HOTBAR + self.inventory.selected];
                if held.take().is_none() {
                    return;
                }
                self.inventory.dirty = true;
                const DROP_ALL: i32 = 3;
                self.dig_packet(DROP_ALL, [0; 3], 0, false);
            }
            _ => {}
        }
    }

    pub fn swing(&mut self) {
        let mut w = Writer::packet(self.v.play_out.swing);
        // 26.3 replaced the swing packet with a bodyless one; 1.8 has no hand field.
        if (107..777).contains(&self.v.protocol) {
            w.varint(0);
        }
        self.out.push(w);
    }

    /// What the crosshair points at, unless a wall is in between.
    fn target(&self, reach: f64) -> Option<(i32, f64)> {
        let (from, dir) = (self.body.eyes(), look(self.body.yaw, self.body.pitch));
        let (id, distance) = self.entities.target(&self.data, from, dir, reach)?;
        self.world.ray(from, dir, distance).is_none().then_some((id, distance))
    }

    // ----------------------------------------------------------------- tick

    /// Everything the game does in a twentieth of a second.
    pub fn tick(&mut self) {
        self.clock += 1;
        if self.placed {
            self.move_on();
        }
        if self.clock % FOLLOW_TICKS == 0 {
            self.people.follow(&self.entities, self.body.pos, self.clock);
        }
        // 26.3 disconnects clients that send a second position without ending the tick first.
        if self.v.play_out.tick_end >= 0 {
            self.out.push(Writer::packet(self.v.play_out.tick_end));
        }
    }

    fn move_on(&mut self) {
        let [x, _, z] = self.body.block_pos();
        let loaded = self.world.is_loaded(x, z);
        if !self.ready {
            self.waited += 1;
            if !loaded && !self.blind && self.waited < CHUNK_WAIT {
                return;
            }
            self.ready = true;
            // Before 1.21.4 the position alone told the server that we are here.
            if self.v.play_out.player_loaded >= 0 {
                self.out.push(Writer::packet(self.v.play_out.player_loaded));
            }
        }
        if !self.alive {
            return;
        }
        self.run_tasks();
        self.tick_hands();

        let mut input = self.held;
        if let Some((step, left)) = self.script.front_mut() {
            input = *step;
            *left -= 1;
            if *left == 0 {
                self.script.pop_front();
            }
        }
        if input != Input::default() && self.inventory.open.is_some() {
            // The game does not walk either while a menu covers the screen.
            self.close_menu();
        }
        if input != self.sent.input && self.v.play_out.player_input >= 0 {
            let bits = [input.forward > 0, input.forward < 0, input.strafe > 0, input.strafe < 0, input.jump];
            let mut w = Writer::packet(self.v.play_out.player_input);
            w.u8(bits.iter().enumerate().map(|(i, on)| (*on as u8) << i).sum());
            self.out.push(w);
        }
        self.sent.input = input;

        if let Some(vehicle) = self.riding {
            if let Some(e) = self.entities.get(vehicle) {
                self.body.pos = e.pos;
            }
            self.body.vel = [0.0; 3];
            self.body.on_ground = false;
            return self.send_move(false, true, 0);
        }
        if self.flying {
            self.body.vel = [0.0; 3];
            self.body.on_ground = false;
        } else if loaded && !self.blind {
            self.body.tick(&self.world, input);
        } else {
            self.body.on_ground = true;
        }
        self.send_position();
    }

    fn run_tasks(&mut self) {
        let mut due = Vec::new();
        for (task, at) in &mut self.tasks {
            if task.on && !task.action.is_held() && *at <= self.clock {
                *at = self.clock + task.every.max(1) * TICKS_PER_SECOND;
                due.push(task.action.clone());
            }
        }
        if self.anti_afk {
            // A look to the side and back, so that the crosshair stays where the user put it.
            match self.clock % (30 * TICKS_PER_SECOND) {
                0 => {
                    self.swing();
                    self.turn(15.0, 0.0);
                }
                10 => self.turn(-15.0, 0.0),
                _ => {}
            }
        }
        for action in &due {
            self.act(action);
        }
    }

    /// Tells the server about movement as sparingly as the game does.
    fn send_position(&mut self) {
        let (p, body) = (self.v.protocol, &self.body);
        self.sent.idle += 1;
        let far: f64 = (0..3).map(|a| (body.pos[a] - self.sent.pos[a]).powi(2)).sum();
        let moved = far > if p >= 758 { 4e-8 } else { 9e-4 } || self.sent.idle >= 20;
        let turned = [body.yaw, body.pitch] != self.sent.rot;
        let touch = (body.on_ground, body.blocked && p >= 768);
        if moved || turned || p < 107 || touch != (self.sent.on_ground, self.sent.blocked) {
            self.send_move(moved, turned, touch.0 as u8 | (touch.1 as u8) << 1);
        }
        if moved {
            self.sent.pos = self.body.pos;
            self.sent.idle = 0;
        }
        self.sent.rot = [self.body.yaw, self.body.pitch];
        (self.sent.on_ground, self.sent.blocked) = touch;
    }

    fn send_move(&mut self, moved: bool, turned: bool, flags: u8) {
        let o = &self.v.play_out;
        let mut w = Writer::packet(match (moved, turned) {
            (true, true) => o.position_look,
            (true, false) => o.position,
            (false, true) => o.look,
            (false, false) => o.flying,
        });
        if moved {
            w.f64(self.body.pos[0]).f64(self.body.pos[1]).f64(self.body.pos[2]);
        }
        if turned {
            w.f32(self.body.yaw).f32(self.body.pitch);
        }
        w.u8(flags);
        self.out.push(w);
    }

    // ---------------------------------------------------------------- panel

    pub fn status(&self) -> Status {
        let name = |id| self.entities.get(id).map_or(String::new(), |e| e.name(&self.data).to_owned());
        Status {
            pos: self.body.pos,
            yaw: self.body.yaw,
            pitch: self.body.pitch,
            on_ground: self.body.on_ground,
            riding: self.riding.is_some(),
            flying: self.flying,
            blind: self.blind,
            target: self.target(SIGHT).map(|(id, d)| (name(id), d, d <= REACH)),
            menu: self.menu.clone(),
            map: map::draw(&self.world, &self.body, &self.entities),
        }
    }

    pub fn inventory_view(&mut self) -> InventoryView {
        self.inventory.dirty = false;
        let view = |(slot, item): (usize, &Item)| {
            let kind = self.data.item_name(item.id, item.damage).to_owned();
            ItemView {
                slot,
                count: item.count,
                name: item.name.clone().unwrap_or_else(|| Text::legacy(&kind)),
                kind,
                lore: item.lore.clone(),
                wear: (item.max_damage > 0).then_some((item.max_damage - item.damage, item.max_damage)),
            }
        };
        let filled = self.inventory.slots.iter().enumerate().filter_map(|(i, s)| Some((i, s.as_deref()?)));
        InventoryView {
            selected: self.inventory.selected,
            unreadable: self.inventory.unreadable,
            items: filled.map(view).collect(),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::proto::by_protocol;

    pub fn game(protocol: i32) -> Game {
        let mut game = Game::new(by_protocol(protocol).unwrap(), Arc::new(Data::load(protocol).unwrap()));
        game.world = super::super::world::tests::empty(protocol);
        for x in -10..10 {
            for z in -10..10 {
                game.world.set_state([x, 63, z], 1);
            }
        }
        game.body.pos = [0.5, 64.0, 0.5];
        game.placed = true;
        game
    }

    pub fn player_kind(game: &Game) -> i32 {
        game.data.entities.iter().find(|e| e.name == "Player").unwrap().id as i32
    }

    pub fn ids(game: &mut Game) -> Vec<u8> {
        std::mem::take(&mut game.out).iter().map(|w| w.data[0]).collect()
    }

    #[test]
    fn stands_quietly_like_the_game() {
        let mut game = game(777);
        let o = &game.v.play_out;
        let (loaded, end, pos) = (o.player_loaded as u8, o.tick_end as u8, o.position as u8);
        game.tick();
        assert_eq!(ids(&mut game)[0], loaded);
        for _ in 0..5 {
            game.tick();
        }
        ids(&mut game);
        for _ in 0..40 {
            game.tick();
        }
        let sent = ids(&mut game);
        assert_eq!(sent.iter().filter(|i| **i == end).count(), 40);
        assert_eq!(sent.iter().filter(|i| **i == pos).count(), 2);
        assert_eq!(sent.len(), 42);
    }

    #[test]
    fn a_velocity_packet_moves_only_the_player() {
        let mut game = game(765);
        game.me = 7;
        for _ in 0..3 {
            game.tick();
        }
        for (id, moves) in [(8, false), (7, true)] {
            let mut w = Writer { data: Vec::new() };
            w.varint(id).i16(3200).i16(2880).i16(0);
            let velocity = game.v.play_in.velocity;
            game.packet(velocity, &mut Reader::new(&w.data)).unwrap();
            game.tick();
            assert_eq!(game.body.pos[0] > 0.6 && game.body.pos[1] > 64.3, moves);
        }
    }

    #[test]
    fn tasks_repeat_and_hit_what_is_in_front() {
        let mut game = game(775);
        game.set_tasks(&[Task { action: Action::Hit, every: 30, on: true }]);
        // A zombie two blocks along +z, where yaw 0 looks.
        let zombie = game.data.entities.iter().find(|e| e.name == "Zombie").unwrap().id;
        let mut w = Writer { data: Vec::new() };
        w.varint(9).uuid(1).varint(zombie as i32).f64(0.5).f64(64.0).f64(2.5);
        let (spawn, o) = (game.v.play_in.spawn, &game.v.play_out);
        let (attack, swing) = (o.attack as u8, o.swing as u8);
        game.packet(spawn, &mut Reader::new(&w.data)).unwrap();
        assert_eq!(game.status().target.map(|t| (t.0, t.2)), Some(("Zombie".into(), true)));
        for _ in 0..20 * 95 {
            game.tick();
        }
        let sent = ids(&mut game);
        // After 5, 35, 65 and 95 seconds.
        assert_eq!(sent.iter().filter(|i| **i == attack).count(), 4);
        assert_eq!(sent.iter().filter(|i| **i == swing).count(), 4);
        // A wall in between protects it.
        game.world.set_state([0, 65, 1], 1);
        assert!(game.status().target.is_none());
    }

    #[test]
    fn attribute_names_of_all_versions_match() {
        for (protocol, name) in [(47, "generic.movementSpeed"), (763, "minecraft:generic.movement_speed")] {
            let mut game = game(protocol);
            let mut w = Writer { data: Vec::new() };
            w.varint(0);
            if protocol >= 755 { w.varint(1) } else { w.i32(1) };
            w.string(name).f64(0.1).varint(1).uuid(5).f64(0.2).u8(2);
            let id = game.v.play_in.attributes;
            game.packet(id, &mut Reader::new(&w.data)).unwrap();
            assert!((game.body.traits.attributes[0] - 0.12).abs() < 1e-9);
        }
    }
}
