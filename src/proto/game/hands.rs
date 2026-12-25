//! Mouse buttons: single clicks, and holding one down to dig blocks or to keep using an item.

use super::{Action, Game, REACH};
use crate::proto::buf::Writer;
use crate::proto::data::Class;
use crate::proto::items;
use crate::proto::physics::{Vec3, look};
use crate::proto::world::{Hit, Pos, pack_pos};

/// How far a block can be clicked in survival.
const BLOCK_REACH: f64 = 4.5;
/// Pause of the game between two blocks that took time to break.
const DIG_PAUSE: u32 = 5;
/// The game repeats a held right click this often.
const USE_TICKS: u32 = 4;

const START: i32 = 0;
const ABORT: i32 = 1;
const STOP: i32 = 2;
const RELEASE: i32 = 5;

/// Which buttons are down and what they are busy with.
#[derive(Default)]
pub(super) struct Hands {
    left: bool,
    right: bool,
    dig: Option<Dig>,
    /// Ticks until the next block may be started.
    pause: u32,
    /// Ticks until the right button clicks again.
    next_use: u32,
    /// Levels of haste and mining fatigue.
    pub effects: [Option<i32>; 2],
    /// Mining efficiency and block break speed, since 1.21.
    pub attributes: [f64; 2],
}

struct Dig {
    pos: Pos,
    face: u8,
    /// Hotbar position and item the block was started with.
    tool: (usize, Option<i32>),
    /// The block is gone at 1.
    progress: f32,
}

impl Hands {
    pub fn new() -> Self {
        Self { attributes: [0.0, 1.0], ..Self::default() }
    }
}

impl Game {
    /// One twentieth of a second of whatever is being held down.
    pub(super) fn tick_hands(&mut self) {
        let held = |action: Action| self.tasks.iter().any(|(t, _)| t.on && t.action == action);
        // Like in the game, the buttons belong to the menu while one is open.
        let free = self.inventory.open.is_none();
        let (left, right) = (free && held(Action::HoldLeft), free && held(Action::HoldRight));
        if left {
            self.hold_left();
        } else {
            self.stop_digging();
        }
        self.hands.left = left;
        if right {
            self.hold_right();
        } else if self.hands.right {
            // Shoots the bow, lowers the shield.
            self.dig_packet(RELEASE, [0; 3], 0, false);
        }
        self.hands.right = right;
    }

    fn hold_left(&mut self) {
        if !self.hands.left && self.target(REACH).is_some() {
            return self.act(&Action::Hit);
        }
        if self.hands.pause > 0 {
            self.hands.pause -= 1;
            return;
        }
        let Some((hit, speed)) = self.diggable() else { return self.stop_digging() };
        let tool = (self.inventory.selected, self.inventory.held().map(|i| i.id));
        match &mut self.hands.dig {
            Some(dig) if (dig.pos, dig.tool) == (hit.pos, tool) => {
                dig.progress += speed;
                if dig.progress >= 1.0 {
                    let face = dig.face;
                    self.hands.dig = None;
                    self.hands.pause = DIG_PAUSE;
                    self.dig_packet(STOP, hit.pos, face, true);
                    self.world.set_state(hit.pos, 0);
                }
            }
            _ => {
                self.stop_digging();
                self.dig_packet(START, hit.pos, hit.face, true);
                if speed >= 1.0 {
                    self.world.set_state(hit.pos, 0);
                } else {
                    self.hands.dig = Some(Dig { pos: hit.pos, face: hit.face, tool, progress: 0.0 });
                }
            }
        }
        self.swing();
    }

    fn stop_digging(&mut self) {
        if let Some(dig) = self.hands.dig.take() {
            self.dig_packet(ABORT, dig.pos, 0, false);
        }
    }

    /// The block under the crosshair and how much of it one tick breaks.
    fn diggable(&self) -> Option<(Hit, f32)> {
        if self.target(REACH).is_some() {
            return None;
        }
        let hit = self.block_in_sight()?;
        let block = self.world.block(hit.pos)?;
        (block.hardness >= 0.0).then(|| (hit, self.dig_speed(block)))
    }

    fn dig_speed(&self, block: &Class) -> f32 {
        let item = self.inventory.held();
        let tool = item.and_then(|i| Tool::from_name(self.data.item_name(i.id, i.damage)));
        let fits = tool.filter(|t| t.kind == block.tool);
        let mut speed = fits.map_or(1.0, |t| t.speed);
        if speed > 1.0 {
            let level = item.map_or(0, |i| i.efficiency);
            let enchanted = if level > 0 { (level * level + 1) as f32 } else { 0.0 };
            speed += enchanted + self.hands.attributes[0] as f32;
        }
        let [haste, fatigue] = self.hands.effects;
        if let Some(level) = haste {
            speed *= 1.0 + (level + 1) as f32 * 0.2;
        }
        if let Some(level) = fatigue {
            speed *= 0.3f32.powi((level + 1).clamp(1, 4));
        }
        speed *= self.hands.attributes[1] as f32;
        let eyes = self.body.eyes().map(|v| v.floor() as i32);
        let fluid = self.world.block(eyes).map_or(0, |b| b.fluid);
        if fluid & 15 != 0 && fluid & 128 == 0 {
            speed /= 5.0;
        }
        if !self.body.on_ground {
            speed /= 5.0;
        }
        if block.hardness == 0.0 {
            return f32::INFINITY;
        }
        let enough = block.need == 0 || fits.is_some_and(|t| t.level >= block.need);
        speed / block.hardness / if enough { 30.0 } else { 100.0 }
    }

    fn hold_right(&mut self) {
        // The game does not place or use anything while a block is being broken.
        if self.hands.dig.is_some() {
            return;
        }
        if !self.hands.right {
            self.hands.next_use = 0;
        }
        if self.hands.next_use == 0 {
            self.hands.next_use = USE_TICKS;
            self.click_right();
        }
        self.hands.next_use -= 1;
    }

    /// Right click: on the creature or block under the crosshair, then with the item itself. The
    /// game skips the second part when the first one did something, which only the server knows;
    /// it ignores a use that makes no sense.
    pub(super) fn click_right(&mut self) {
        let from = self.body.eyes();
        let dir = look(self.body.yaw, self.body.pitch);
        let at = |distance: f64| -> Vec3 { std::array::from_fn(|a| from[a] + dir[a] * distance) };
        let touched = if let Some((id, distance)) = self.target(REACH) {
            self.interact(id, at(distance));
            true
        } else if let Some(hit) = self.block_in_sight() {
            self.use_on(hit.pos, hit.face, at(hit.distance));
            true
        } else {
            false
        };
        if !touched || self.inventory.held().is_some() {
            self.use_item();
        }
    }

    fn interact(&mut self, id: i32, at: Vec3) {
        let p = self.v.protocol;
        let origin = self.entities.get(id).map_or(at, |e| e.pos);
        let place: Vec3 = std::array::from_fn(|a| at[a] - origin[a]);
        let new = || Writer::packet(self.v.play_out.interact);
        if p >= 775 {
            let mut w = new();
            w.varint(id).varint(0).packed_vec(place).bool(false);
            return self.out.push(w);
        }
        // First "at this point", then in general: some servers only listen to one of them.
        let end = |w: &mut Writer| {
            if p >= 107 {
                w.varint(0);
            }
            if p >= 735 {
                w.bool(false);
            }
        };
        let mut exact = new();
        exact.varint(id).varint(2).f32(place[0] as f32).f32(place[1] as f32).f32(place[2] as f32);
        end(&mut exact);
        let mut general = new();
        general.varint(id).varint(0);
        end(&mut general);
        self.out.extend([exact, general]);
    }

    fn use_on(&mut self, pos: Pos, face: u8, at: Vec3) {
        let p = self.v.protocol;
        let cursor: [f32; 3] = std::array::from_fn(|a| (at[a] - pos[a] as f64).clamp(0.0, 1.0) as f32);
        let mut w = Writer::packet(self.v.play_out.block_place);
        if p >= 477 {
            w.varint(0);
        }
        w.i64(pack_pos(p, pos));
        if p < 107 {
            w.u8(face);
            // The server uses the stack it knows we hold.
            items::write_nothing(p, &mut w);
        } else {
            w.varint(face as i32);
            if p < 477 {
                w.varint(0);
            }
        }
        for c in cursor {
            if p < 315 { w.u8((c * 16.0).round() as u8) } else { w.f32(c) };
        }
        if p >= 477 {
            w.bool(false);
        }
        if p >= 768 {
            w.bool(false);
        }
        if p >= 759 {
            w.varint(self.next_sequence());
        }
        self.out.push(w);
    }

    fn use_item(&mut self) {
        let p = self.v.protocol;
        let mut w;
        if p < 107 {
            // "Placing" at no position.
            w = Writer::packet(self.v.play_out.block_place);
            w.i64(-1).u8(255);
            items::write_nothing(p, &mut w);
            w.raw(&[0; 3]);
        } else {
            w = Writer::packet(self.v.play_out.use_item);
            w.varint(0);
            if p >= 759 {
                w.varint(self.next_sequence());
            }
            if p >= 767 {
                w.f32(self.body.yaw).f32(self.body.pitch);
            }
        }
        self.out.push(w);
    }

    /// Digging, dropping and releasing share a packet. `action` counts as before 26.3, which
    /// added "changed direction" in second place.
    pub(super) fn dig_packet(&mut self, action: i32, pos: Pos, face: u8, predicted: bool) {
        let p = self.v.protocol;
        let sequence = if predicted && p >= 759 { self.next_sequence() } else { 0 };
        let mut w = Writer::packet(self.v.play_out.dig);
        w.varint(if p >= 777 && action > START { action + 1 } else { action }).i64(pack_pos(p, pos)).u8(face);
        if p >= 759 {
            w.varint(sequence);
        }
        self.out.push(w);
    }

    fn next_sequence(&mut self) -> i32 {
        self.sequence += 1;
        self.sequence
    }

    fn block_in_sight(&self) -> Option<Hit> {
        self.world.hit(self.body.eyes(), look(self.body.yaw, self.body.pitch), BLOCK_REACH)
    }
}

#[derive(Clone, Copy)]
struct Tool {
    /// As in `Class::tool`.
    kind: u8,
    /// As in `Class::need`.
    level: u8,
    speed: f32,
}

impl Tool {
    /// From the item's usual English name. "Wood Pickaxe" and "Gold Axe" are from before 1.13.
    fn from_name(name: &str) -> Option<Self> {
        let (material, kind) = name.rsplit_once(' ')?;
        let kind = 1 + ["Pickaxe", "Axe", "Shovel", "Hoe"].iter().position(|k| *k == kind)? as u8;
        let (level, speed) = match material {
            "Wooden" | "Wood" => (1, 2.0),
            "Golden" | "Gold" => (1, 12.0),
            "Stone" => (2, 4.0),
            "Copper" => (2, 5.0),
            "Iron" => (3, 6.0),
            "Diamond" => (4, 8.0),
            "Netherite" => (4, 9.0),
            _ => return None,
        };
        Some(Self { kind, level, speed })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{game, ids};
    use super::super::Task;
    use super::*;
    use crate::proto::buf::Reader;
    use crate::proto::items::Item;

    fn hold(game: &mut Game, action: Action, on: bool) {
        game.set_tasks(&[Task { action, every: 0, on }]);
    }

    fn give(game: &mut Game, name: &str) {
        let id = (0..3000).find(|id| game.data.item_name(*id, 0) == name).unwrap();
        game.inventory.slots[items::HOTBAR] = Some(Box::new(Item { id, count: 1, ..Item::default() }));
    }

    /// The bodies of all packets with this id, with nothing else left over.
    fn bodies(game: &mut Game, id: i32) -> Vec<Vec<u8>> {
        let sent = std::mem::take(&mut game.out);
        sent.into_iter().filter(|w| w.data[0] as i32 == id).map(|w| w.data[1..].to_vec()).collect()
    }

    /// Stone at eye height three blocks away, along +x.
    fn at_a_wall(protocol: i32) -> Game {
        let mut game = game(protocol);
        game.body.yaw = -90.0;
        game.tick();
        game.world.set_state([3, 65, 0], if protocol < 393 { 16 } else { 1 });
        game.out.clear();
        game
    }

    /// Ticks from the first to the last dig packet.
    fn ticks_to_break(game: &mut Game) -> usize {
        hold(game, Action::HoldLeft, true);
        let dig = game.v.play_out.dig;
        let mut started = None;
        for tick in 0..1000 {
            game.tick();
            let n = bodies(game, dig).len();
            if n > 0 {
                match started {
                    _ if n > 1 => panic!("two actions in one tick"),
                    None => started = Some(tick),
                    Some(at) => return tick - at,
                }
            }
        }
        panic!("never broke");
    }

    #[test]
    fn digging_takes_as_long_as_in_the_game() {
        // The times the wiki lists for stone: 7.5 s, 1.15 s, 0.4 s, 0.3 s.
        for (tool, ticks) in [("", 150), ("Wooden Pickaxe", 23), ("Iron Pickaxe", 8), ("Diamond Pickaxe", 6), ("Diamond Shovel", 150)] {
            for protocol in [393 + 11, 763, 777] {
                let mut game = at_a_wall(protocol);
                if !tool.is_empty() {
                    give(&mut game, tool);
                }
                // Adding up small fractions may take one tick more, in the game as well.
                let took = ticks_to_break(&mut game);
                assert!(took == ticks || took == ticks + 1, "{tool} {protocol}: {took}");
                assert!(game.world.shape([3, 65, 0]).is_empty());
            }
        }
        // Efficiency V, as an enchantment and as the attribute it became. 8 + 26 over 45.
        let mut game = at_a_wall(763);
        give(&mut game, "Diamond Pickaxe");
        game.inventory.slots[items::HOTBAR].as_mut().unwrap().efficiency = 5;
        assert_eq!(ticks_to_break(&mut game), 2);
        let mut game = at_a_wall(777);
        give(&mut game, "Diamond Pickaxe");
        let mut w = Writer { data: Vec::new() };
        w.varint(0).varint(1).varint(24).f64(0.0).varint(1).string("a").f64(26.0).u8(0);
        let id = game.v.play_in.attributes;
        game.packet(id, &mut Reader::new(&w.data)).unwrap();
        assert_eq!(ticks_to_break(&mut game), 2);
    }

    #[test]
    fn dig_packets_match_the_game() {
        // Written by 26.2 and 26.3 themselves for the same block.
        for (protocol, stop, release) in [(776, 2, 5), (777, 3, 6)] {
            let mut game = at_a_wall(protocol);
            give(&mut game, "Diamond Pickaxe");
            hold(&mut game, Action::HoldLeft, true);
            for _ in 0..7 {
                game.tick();
            }
            let dig = game.v.play_out.dig;
            let place = [0, 0, 0, 192, 0, 0, 0, 65, 4];
            assert_eq!(bodies(&mut game, dig), [[&[0][..], &place, &[1]].concat(), [&[stop][..], &place, &[2]].concat()]);
            hold(&mut game, Action::HoldRight, true);
            game.tick();
            hold(&mut game, Action::HoldRight, false);
            game.tick();
            assert_eq!(bodies(&mut game, dig), [[&[release][..], &[0; 10]].concat()]);
        }
    }

    #[test]
    fn letting_go_or_looking_away_stops_digging() {
        for look_away in [true, false] {
            let mut game = at_a_wall(765);
            hold(&mut game, Action::HoldLeft, true);
            game.tick();
            if look_away {
                game.turn(90.0, 0.0);
            } else {
                hold(&mut game, Action::HoldLeft, false);
            }
            game.tick();
            game.tick();
            let dig = game.v.play_out.dig;
            let sent: Vec<u8> = bodies(&mut game, dig).iter().map(|b| b[0]).collect();
            assert_eq!(sent, [START as u8, ABORT as u8]);
        }
    }

    #[test]
    fn unbreakable_blocks_are_left_alone() {
        let mut game = at_a_wall(777);
        game.world.set_state([3, 65, 0], 88);
        hold(&mut game, Action::HoldLeft, true);
        for _ in 0..50 {
            game.tick();
        }
        let dig = game.v.play_out.dig;
        assert!(bodies(&mut game, dig).is_empty());
    }

    #[test]
    fn right_button_repeats_and_uses_the_block() {
        let mut game = at_a_wall(777);
        hold(&mut game, Action::HoldRight, true);
        for _ in 0..20 {
            game.tick();
        }
        let o = &game.v.play_out;
        let (on, item) = (o.block_place, o.use_item);
        let sent = std::mem::take(&mut game.out);
        let count = |id: i32| sent.iter().filter(|w| w.data[0] as i32 == id).count();
        // Five clicks a second, and nothing in hand to use.
        assert_eq!((count(on), count(item)), (5, 0));
        let first = &sent.iter().find(|w| w.data[0] as i32 == on).unwrap().data[1..];
        // From the game: hand, block, side, cursor 0 / 0.62 / 0.5, two flags, sequence.
        assert_eq!(first[..14], [0, 0, 0, 0, 192, 0, 0, 0, 65, 4, 0, 0, 0, 0]);
        assert!((f32::from_be_bytes(first[14..18].try_into().unwrap()) - 0.62).abs() < 1e-6);
        assert_eq!(first[18..], [63, 0, 0, 0, 0, 0, 1]);

        // A menu takes the mouse away.
        game.inventory.open = Some((3, 63));
        for _ in 0..20 {
            game.tick();
        }
        assert!(!ids(&mut game).contains(&(on as u8)));
        assert!(game.inventory.open.is_some());
    }

    #[test]
    fn locations_pack_like_the_game() {
        let mut w = Writer { data: Vec::new() };
        w.packed_vec([0.0, 1.62, -0.3]);
        assert_eq!(w.data, [250, 255, 108, 205, 207, 85]);
        for v in [[0.0; 3], [5.5, -300.25, 0.125]] {
            let mut w = Writer { data: Vec::new() };
            w.packed_vec(v);
            let back = Reader::new(&w.data).packed_velocity().unwrap();
            assert!((0..3).all(|a| (back[a] - v[a]).abs() < 0.02), "{v:?} {back:?}");
        }
    }
}
