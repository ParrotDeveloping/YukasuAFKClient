//! The other players: who comes close, where they go and when they die. Collects `notes` for
//! the log. Times are ticks of the game's clock.

use super::buf::{Reader, Res};
use super::entities::Entities;
use super::nbt;
use super::physics::Vec3;
use std::collections::HashMap;

const SECOND: u32 = 20;
/// Whoever shows up this soon after we were moved had been there before us.
const ARRIVAL: u32 = 5 * SECOND;
/// Someone walking around gets a line after this many blocks, and not more often than this.
const STRIDE: f64 = 8.0;
const PAUSE: u32 = 5 * SECOND;
/// Chat lines are for quiet places: with more people around, or for someone who was there just
/// a moment ago, only the log is written.
const CROWD: usize = 5;
const FORGET: u32 = 300 * SECOND;
const MAX_NAMES: usize = 20_000;

/// Something for the log.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    /// Empty when it is about ourselves.
    pub name: String,
    pub at: Vec3,
    /// Blocks between them and us.
    pub distance: f64,
    pub what: What,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    /// Was there when we arrived.
    Here,
    /// `loud` when the chat should mention it too.
    Came { loud: bool },
    Moved,
    Died,
    /// Seconds in sight, the closest they came, and whether it was us who went away.
    Left { stay: u32, nearest: f64, by_us: bool },
    /// We died ourselves; the reason as the server put it.
    OwnDeath(String),
}

struct Visit {
    uuid: u128,
    name: String,
    since: u32,
    pos: Vec3,
    nearest: f64,
    /// The place in the latest line, and when that was.
    noted: Vec3,
    noted_at: u32,
    dead: bool,
}

#[derive(Default)]
pub struct People {
    /// The tab list.
    names: HashMap<u128, String>,
    /// Players in sight, by entity id.
    visits: HashMap<i32, Visit>,
    /// When the server last put us somewhere else.
    moved_at: u32,
    /// Whom the chat mentioned lately.
    told: Vec<(u128, u32)>,
    pub notes: Vec<Note>,
}

impl People {
    /// Reads the tab list, the only place where the server tells names.
    pub fn listed(&mut self, p: i32, r: &mut Reader) -> Res<()> {
        // A set of flags since 1.19.3; before that 0 adds, 4 removes and the rest changes details.
        let flags = if p >= 761 { r.u8()? as i32 } else { r.varint()? };
        let has = |bit: i32| flags >> bit & 1 != 0;
        let removes = p < 761 && flags == 4;
        if !removes && if p >= 761 { !has(0) } else { flags != 0 } {
            return Ok(());
        }
        let display_name = |r: &mut Reader| -> Res<()> {
            if r.bool()? {
                if p >= 765 {
                    nbt::skip_unnamed(r)?;
                } else {
                    r.string()?;
                }
            }
            Ok(())
        };
        for _ in 0..r.len()? {
            let uuid = r.uuid()?;
            if removes {
                self.names.remove(&uuid);
                continue;
            }
            let name = r.string()?;
            if self.names.len() < MAX_NAMES {
                // Ends up in a text file, so nothing may break the line.
                self.names.insert(uuid, name.chars().filter(|c| !c.is_control()).take(40).collect());
            }
            for _ in 0..r.len()? {
                r.string()?;
                r.string()?;
                if r.bool()? {
                    r.string()?;
                }
            }
            if p < 761 {
                r.varint()?;
                r.varint()?;
                display_name(r)?;
                continue;
            }
            if has(1) && r.bool()? {
                r.bytes(16 + 8)?;
                r.byte_array()?;
                r.byte_array()?;
            }
            if has(2) {
                r.varint()?;
            }
            if has(3) {
                r.bool()?;
            }
            if has(4) {
                r.varint()?;
            }
            if has(5) {
                display_name(r)?;
            }
            if has(6) {
                r.varint()?;
            }
            if has(7) {
                r.bool()?;
            }
        }
        Ok(())
    }

    /// Since 1.19.3: players who left the tab list.
    pub fn unlisted(&mut self, r: &mut Reader) -> Res<()> {
        for _ in 0..r.len()? {
            self.names.remove(&r.uuid()?);
        }
        Ok(())
    }

    /// The server starts from scratch and sends the tab list again.
    pub fn forget_names(&mut self) {
        self.names = HashMap::new();
    }

    /// The server put us somewhere else.
    pub fn moved_us(&mut self, clock: u32) {
        self.moved_at = clock;
    }

    fn just_moved(&self, clock: u32) -> bool {
        clock - self.moved_at < ARRIVAL
    }

    pub fn came(&mut self, id: i32, uuid: u128, pos: Vec3, us: Vec3, clock: u32) {
        let name = self.names.get(&uuid).cloned();
        if is_npc(uuid, name.as_deref()) || self.visits.get(&id).is_some_and(|v| v.uuid == uuid) {
            return;
        }
        // The id belongs to someone new, so whoever had it is gone.
        self.left(id, clock);
        let name = name.unwrap_or_else(|| "Adı bilinmeyen oyuncu".to_owned());
        let distance = distance(pos, us);
        let what = if self.just_moved(clock) { What::Here } else { What::Came { loud: self.is_news(uuid, clock) } };
        self.notes.push(Note { name: name.clone(), at: pos, distance, what });
        let visit = Visit { uuid, name, since: clock, pos, nearest: distance, noted: pos, noted_at: clock, dead: false };
        self.visits.insert(id, visit);
    }

    fn is_news(&mut self, uuid: u128, clock: u32) -> bool {
        self.told.retain(|(_, at)| clock - at < FORGET);
        let known = self.told.iter().position(|(who, _)| *who == uuid);
        match known {
            Some(i) => self.told[i].1 = clock,
            None if self.visits.len() < CROWD => self.told.push((uuid, clock)),
            None => return false,
        }
        known.is_none()
    }

    pub fn left(&mut self, id: i32, clock: u32) {
        let by_us = self.just_moved(clock);
        if let Some(visit) = self.visits.remove(&id) {
            self.note_end(&visit, clock, by_us);
        }
    }

    /// We are the ones who leave: another world, or the end of the connection.
    pub fn left_all(&mut self, clock: u32) {
        let mut visits: Vec<Visit> = std::mem::take(&mut self.visits).into_values().collect();
        visits.sort_by_key(|v| v.since);
        for visit in &visits {
            self.note_end(visit, clock, true);
        }
    }

    fn note_end(&mut self, visit: &Visit, clock: u32, by_us: bool) {
        let what = What::Left { stay: (clock - visit.since) / SECOND, nearest: visit.nearest, by_us };
        self.notes.push(Note { name: visit.name.clone(), at: visit.pos, distance: visit.nearest, what });
    }

    pub fn died(&mut self, id: i32, us: Vec3) {
        if let Some(v) = self.visits.get_mut(&id)
            && !v.dead
        {
            v.dead = true;
            self.notes.push(Note { name: v.name.clone(), at: v.pos, distance: distance(v.pos, us), what: What::Died });
        }
    }

    pub fn we_died(&mut self, at: Vec3, how: String) {
        self.notes.push(Note { name: String::new(), at, distance: 0.0, what: What::OwnDeath(how) });
    }

    /// Follows everyone in sight. At most one of them gets a line each second, so that a crowd
    /// cannot fill the disk: the one who went the farthest since the last line about them.
    pub fn follow(&mut self, entities: &Entities, us: Vec3, clock: u32) {
        for (id, visit) in &mut self.visits {
            if let Some(e) = entities.get(*id) {
                visit.pos = e.pos;
                visit.nearest = visit.nearest.min(distance(e.pos, us));
            }
        }
        if clock % SECOND != 0 {
            return;
        }
        let way = |v: &Visit| distance(v.pos, v.noted);
        let due = self.visits.values_mut().filter(|v| !v.dead && clock - v.noted_at >= PAUSE && way(v) >= STRIDE);
        if let Some(v) = due.max_by(|a, b| way(a).total_cmp(&way(b))) {
            v.noted = v.pos;
            v.noted_at = clock;
            self.notes.push(Note { name: v.name.clone(), at: v.pos, distance: distance(v.pos, us), what: What::Moved });
        }
    }
}

fn distance(a: Vec3, b: Vec3) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
}

/// Shopkeepers and the like are players to the game. The usual plugin gives them ids of version
/// 2, which no account has; others use names no account can have.
fn is_npc(uuid: u128, name: Option<&str>) -> bool {
    uuid >> 76 & 15 == 2 || name.is_some_and(|n| n.is_empty() || n.contains(['§', ' ', '[']))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::buf::Writer;
    use crate::proto::by_protocol;
    use crate::proto::game::tests::{game, player_kind};

    fn bare() -> Writer {
        Writer { data: Vec::new() }
    }

    /// The tab list entry of one player, in the layout of `p`.
    fn entry(p: i32, uuid: u128, name: &str) -> Writer {
        let mut w = bare();
        if p >= 761 { w.u8(if p >= 769 { 0xff } else { 0x3f }) } else { w.varint(0) };
        w.varint(1).uuid(uuid).string(name);
        w.varint(1).string("textures").string("abc").bool(true).string("imza");
        if p < 761 {
            w.varint(0).varint(30).bool(true).string("{\"text\":\"VIP\"}");
            return w;
        }
        w.bool(true).uuid(5).i64(9).byte_array(&[1; 40]).byte_array(&[2; 70]);
        w.varint(0).bool(true).varint(30).bool(true);
        if p >= 765 {
            // A bare string as NBT.
            w.u8(8).raw(&[0, 3]).raw(b"VIP");
        } else {
            w.string("\"VIP\"");
        }
        if p >= 769 {
            w.varint(4).bool(true);
        }
        w
    }

    #[test]
    fn names_are_read_in_every_layout() {
        for p in [47, 340, 758, 761, 764, 765, 769, 777] {
            let mut people = People::default();
            let w = entry(p, 7 << 80, "Ahmet");
            let mut r = Reader::new(&w.data);
            people.listed(p, &mut r).unwrap();
            assert!(r.rest().is_empty(), "{p}");
            assert_eq!(people.names[&(7 << 80)], "Ahmet", "{p}");
            let mut gone = bare();
            if p < 761 {
                gone.varint(4);
            }
            gone.varint(1).uuid(7 << 80);
            let mut r = Reader::new(&gone.data);
            if p < 761 { people.listed(p, &mut r) } else { people.unlisted(&mut r) }.unwrap();
            assert!(people.names.is_empty(), "{p}");
        }
    }

    fn known(uuids: &[u128]) -> People {
        let names = uuids.iter().map(|u| (*u, format!("Oyuncu{u}"))).collect();
        People { names, ..People::default() }
    }

    #[test]
    fn a_visit_from_beginning_to_end() {
        let mut people = known(&[1]);
        let mut entities = Entities::default();
        entities.put(50, [20.0, 64.0, 0.0]);
        people.came(50, 1, [20.0, 64.0, 0.0], [0.0, 64.0, 0.0], 200);
        // Walks towards us, one block every quarter of a second, and stops 4 blocks away.
        for step in 1..=60 {
            entities.put(50, [20.0 - (step as f64).min(16.0), 64.0, 0.0]);
            people.follow(&entities, [0.0, 64.0, 0.0], 200 + step * 5);
        }
        people.died(50, [0.0, 64.0, 0.0]);
        people.died(50, [0.0, 64.0, 0.0]);
        people.left(50, 200 + 90 * SECOND);
        let lines: Vec<What> = people.notes.iter().map(|n| n.what.clone()).collect();
        let left = What::Left { stay: 90, nearest: 4.0, by_us: false };
        assert_eq!(lines, [What::Came { loud: true }, What::Moved, What::Died, left]);
        assert_eq!((people.notes[0].distance, people.notes[1].at[0], people.notes[3].at[0]), (20.0, 4.0, 4.0));
        assert!(people.notes.iter().all(|n| n.name == "Oyuncu1"));
    }

    #[test]
    fn those_who_were_there_before_us_did_not_come() {
        let mut people = known(&[1, 2]);
        people.moved_us(1000);
        people.came(50, 1, [0.0; 3], [0.0; 3], 1000 + 20);
        people.came(51, 2, [0.0; 3], [0.0; 3], 1000 + ARRIVAL);
        assert_eq!(people.notes[0].what, What::Here);
        assert_eq!(people.notes[1].what, What::Came { loud: true });
        people.notes.clear();
        people.left_all(1000 + 200);
        assert!(people.notes.iter().all(|n| matches!(n.what, What::Left { by_us: true, .. })));
        assert_eq!(people.notes.len(), 2);
    }

    #[test]
    fn the_chat_is_not_flooded() {
        let all: Vec<u128> = (1..=8).collect();
        let mut people = known(&all);
        for uuid in &all {
            people.came(*uuid as i32, *uuid, [0.0; 3], [0.0; 3], 500);
        }
        let loud = |p: &People| p.notes.iter().filter(|n| n.what == What::Came { loud: true }).count();
        assert_eq!((people.notes.len(), loud(&people)), (8, CROWD));
        // Going in and out of sight is news only once in a while.
        people.left_all(600);
        people.notes.clear();
        people.came(1, 1, [0.0; 3], [0.0; 3], 700);
        people.left(1, 720);
        assert_eq!(loud(&people), 0);
        people.came(1, 1, [0.0; 3], [0.0; 3], 700 + FORGET);
        assert_eq!(loud(&people), 1);
    }

    #[test]
    fn a_crowd_gets_one_line_a_second() {
        let all: Vec<u128> = (1..=100).collect();
        let mut people = known(&all);
        let mut entities = Entities::default();
        all.iter().for_each(|u| people.came(*u as i32, *u, [0.0; 3], [0.0; 3], 500));
        people.notes.clear();
        for clock in 501..=500 + 60 * SECOND {
            all.iter().for_each(|u| entities.put(*u as i32, [clock as f64, 0.0, 0.0]));
            people.follow(&entities, [0.0; 3], clock);
        }
        assert!((50..=60).contains(&people.notes.len()), "{}", people.notes.len());
    }

    #[test]
    fn shopkeepers_are_not_players() {
        let citizen = 0x0a1b2c3d_4e5f_2a6b_8c7d_001122334455;
        let account = 0x0a1b2c3d_4e5f_4a6b_8c7d_001122334455;
        assert!(is_npc(citizen, Some("Satici")) && is_npc(account, Some("§eMarket")) && is_npc(account, Some("")));
        assert!(!is_npc(account, Some("Ahmet_1")) && !is_npc(9, Some(".Bedrock_1")) && !is_npc(account, None));
    }

    #[test]
    fn packets_of_every_version_reach_the_log() {
        for p in [47, 340, 758, 763, 765, 777] {
            let mut game = game(p);
            let i = &by_protocol(p).unwrap().play_in;
            for _ in 0..ARRIVAL {
                game.tick();
            }
            // The floor of the test world does not carry in the oldest versions.
            game.body.pos = [0.5, 64.0, 0.5];
            let ahmet = 3u128 << 100;
            game.packet(i.player_info, &mut Reader::new(&entry(p, ahmet, "Ahmet").data)).unwrap();
            let mut spawn = bare();
            spawn.varint(50).uuid(ahmet);
            if p < 764 {
                spawn_at(p, &mut spawn);
                game.packet(i.spawn_player, &mut Reader::new(&spawn.data)).unwrap();
            } else {
                spawn.varint(player_kind(&game));
                spawn_at(p, &mut spawn);
                game.packet(i.spawn, &mut Reader::new(&spawn.data)).unwrap();
            }
            let mut event = bare();
            event.i32(50).u8(3);
            game.packet(i.entity_event, &mut Reader::new(&event.data)).unwrap();
            let mut death = bare();
            if p < 755 {
                death.varint(2);
            }
            death.varint(7);
            if p < 763 {
                death.i32(50);
            }
            if p >= 765 { death.u8(8).raw(&[0, 4]).raw(b"oldu") } else { death.string("{\"text\":\"oldu\"}") };
            game.packet(i.death, &mut Reader::new(&death.data)).unwrap();
            game.health(0.0);
            game.health(0.0);
            let mut gone = bare();
            gone.varint(1).varint(50);
            game.packet(i.remove_entities, &mut Reader::new(&gone.data)).unwrap();
            let seen: Vec<&What> = game.people.notes.iter().map(|n| &n.what).collect();
            let left = What::Left { stay: 0, nearest: 10.0, by_us: false };
            assert_eq!(seen, [&What::Came { loud: true }, &What::Died, &What::OwnDeath("oldu".into()), &left], "{p}");
            assert_eq!(game.people.notes[0].name, "Ahmet");
        }
    }

    /// Ten blocks along +x from where the test's player stands.
    fn spawn_at(p: i32, w: &mut Writer) {
        for v in [10.5, 64.0, 0.5] {
            if p < 107 { w.i32((v * 32.0) as i32) } else { w.f64(v) };
        }
    }
}
