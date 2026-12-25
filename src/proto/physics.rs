//! Player movement as the game itself computes it, twenty times a second: gravity, knockback,
//! friction, stairs, water, ladders and slowing blocks. The server expects these exact numbers.
//!
//! Single precision is used in the same places as in the game, so results match to the last bits.

use super::data::{Class, flag};
use super::world::{Pos, World};

pub type Vec3 = [f64; 3];

const WIDTH: f64 = 0.6;
const HEIGHT: f64 = 1.8;
pub const EYES: f64 = 1.62;
const FULL: &[[f32; 6]] = &[[0.0, 0.0, 0.0, 1.0, 1.0, 1.0]];

/// What the player presses.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Input {
    /// 1 forward, -1 backward.
    pub forward: i8,
    /// 1 left, -1 right.
    pub strafe: i8,
    pub jump: bool,
}

/// Values the server may change through attributes and effects.
#[derive(Clone, Debug)]
pub struct Traits {
    /// In the order of `data::ATTRIBUTES`.
    pub attributes: [f64; 9],
    /// Amplifier of jump boost, levitation and slow falling while active.
    pub effects: [Option<i32>; 3],
}

impl Default for Traits {
    fn default() -> Self {
        Self { attributes: [0.1, 0.08, 0.42, 0.6, 0.0, 0.0, 1.0, 1.0, 0.0], effects: [None; 3] }
    }
}

#[derive(Clone, Debug)]
pub struct Body {
    pub pos: Vec3,
    pub vel: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub on_ground: bool,
    /// Pushing against a wall.
    pub blocked: bool,
    pub traits: Traits,
    protocol: i32,
    support: Option<Pos>,
    jump_delay: u8,
    /// Set by cobwebs and the like, applied to the next move.
    stuck: Option<Vec3>,
    water: f64,
    lava: f64,
    /// The last movement: where it began, what was wished and what became of it.
    path: [Vec3; 3],
}

#[derive(Clone, Copy, Debug)]
struct Bounds {
    min: Vec3,
    max: Vec3,
    /// Belongs to the same block as the box before it.
    joined: bool,
}

impl Bounds {
    fn moved(self, by: Vec3) -> Self {
        Self { min: add(self.min, by), max: add(self.max, by), ..self }
    }

    /// Stretched towards a movement.
    fn reaching(mut self, by: Vec3) -> Self {
        for a in 0..3 {
            if by[a] < 0.0 {
                self.min[a] += by[a];
            } else {
                self.max[a] += by[a];
            }
        }
        self
    }

    fn overlaps(&self, min: Vec3, max: Vec3, slack: f64) -> bool {
        (0..3).all(|a| max[a] - self.min[a] > slack && self.max[a] - min[a] > slack)
    }
}

fn add(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] + b[i])
}

fn length_sq(v: Vec3) -> f64 {
    v[0] * v[0] + v[1] * v[1] + v[2] * v[2]
}

fn normalize(v: Vec3) -> Vec3 {
    let len = length_sq(v).sqrt();
    if len < 1e-5 { [0.0; 3] } else { v.map(|x| x / len) }
}

/// The game looks sines up in a table of 65536 entries; the rounding is part of its physics.
fn table_sin(index: i64) -> f64 {
    ((index & 65535) as f64 * std::f64::consts::PI * 2.0 / 65536.0).sin() as f32 as f64
}

/// Sine and cosine of an angle in degrees.
fn turn(protocol: i32, degrees: f32) -> (f64, f64) {
    let radians = degrees * (std::f64::consts::PI / 180.0) as f32;
    if protocol >= 775 {
        // Newer versions scale in double precision.
        let steps = radians as f64 * 10430.378350470453;
        return (table_sin(steps as i64), table_sin((steps + 16384.0) as i64));
    }
    (table_sin((radians * 10430.378) as i64), table_sin((radians * 10430.378 + 16384.0) as i64))
}

/// Unit vector of the direction someone with this yaw and pitch looks in.
pub fn look(yaw: f32, pitch: f32) -> Vec3 {
    let (yaw, pitch) = ((yaw as f64).to_radians(), (pitch as f64).to_radians());
    [-yaw.sin() * pitch.cos(), -pitch.sin(), yaw.cos() * pitch.cos()]
}

fn fluid_height(class: &Class) -> f64 {
    (class.fluid & 15) as f64 / 9.0
}

impl Body {
    pub fn new(protocol: i32) -> Self {
        Self {
            pos: [0.0; 3], vel: [0.0; 3], yaw: 0.0, pitch: 0.0, on_ground: false, blocked: false,
            traits: Traits::default(), protocol, support: None, jump_delay: 0, stuck: None, water: 0.0, lava: 0.0,
            path: [[0.0; 3]; 3],
        }
    }

    pub fn eyes(&self) -> Vec3 {
        [self.pos[0], self.pos[1] + EYES, self.pos[2]]
    }

    pub fn block_pos(&self) -> Pos {
        self.pos.map(|v| v.floor() as i32)
    }

    /// Back to a fresh player, keeping only the place.
    pub fn respawn(&mut self) {
        *self = Self { pos: self.pos, yaw: self.yaw, pitch: self.pitch, ..Self::new(self.protocol) };
    }

    fn bounds(&self) -> Bounds {
        // The game keeps half of a 32-bit width.
        let half = (WIDTH as f32 / 2.0) as f64;
        let [x, y, z] = self.pos;
        Bounds { min: [x - half, y, z - half], max: [x + half, y + HEIGHT as f32 as f64, z + half], joined: false }
    }

    fn gravity(&self) -> f64 {
        let gravity = self.traits.attributes[1];
        if self.vel[1] <= 0.0 && self.traits.effects[2].is_some() { gravity.min(0.01) } else { gravity }
    }

    /// Advances one tick. The caller makes sure the player's own chunk is loaded.
    pub fn tick(&mut self, world: &World, input: Input) {
        self.touch_fluids(world, true);
        self.jump_delay = self.jump_delay.saturating_sub(1);

        // Speeds too small to matter are dropped.
        let limit = if self.protocol < 107 { 0.005 } else { 0.003 };
        if self.protocol >= 770 {
            if self.vel[0] * self.vel[0] + self.vel[2] * self.vel[2] < 9e-6 {
                self.vel[0] = 0.0;
                self.vel[2] = 0.0;
            }
        } else {
            for a in [0, 2] {
                if self.vel[a].abs() < limit {
                    self.vel[a] = 0.0;
                }
            }
        }
        if self.vel[1].abs() < limit {
            self.vel[1] = 0.0;
        }

        if input.jump {
            self.jump(world);
        } else {
            self.jump_delay = 0;
        }
        let steer = steering(self.protocol, input);
        if self.water > 0.0 || self.lava > 0.0 {
            self.travel_in_fluid(world, steer, input);
        } else {
            self.travel_in_air(world, steer, input);
        }
        self.touch_blocks(world);
    }

    // -------------------------------------------------------------- travel

    fn jump(&mut self, world: &World) {
        let swimming = |height: f64| height > 0.4 || (height > 0.0 && !self.on_ground);
        if swimming(self.water) || swimming(self.lava) {
            self.vel[1] += 0.04f32 as f64;
        } else if self.on_ground && self.jump_delay == 0 {
            let [here, below] = [self.block_pos(), self.ground_pos(world, 0.500001)].map(|p| world.flags(p) & flag::HONEY != 0);
            let factor = if here || below { 0.5f32 } else { 1.0 };
            let boost = self.traits.effects[0].map_or(0.0, |level| 0.1f32 * (level as f32 + 1.0));
            let power = (self.traits.attributes[2] as f32 * factor + boost) as f64;
            self.vel[1] = if self.protocol >= 766 { power.max(self.vel[1]) } else { power };
            self.jump_delay = 10;
        }
    }

    fn steer(&mut self, speed: f32, input: Vec3) {
        let square = length_sq(input);
        if square < 1e-7 {
            return;
        }
        let input = if square > 1.0 { normalize(input) } else { input }.map(|v| v * speed as f64);
        let (sin, cos) = turn(self.protocol, self.yaw);
        self.vel[0] += input[0] * cos - input[2] * sin;
        self.vel[2] += input[2] * cos + input[0] * sin;
    }

    fn travel_in_air(&mut self, world: &World, steer: Vec3, input: Input) {
        let drag = |friction: f32, modifier: f64| {
            if modifier == 1.0 { friction } else { (1.0 - (1.0 - friction) * modifier as f32).clamp(0.0, 1.0) }
        };
        let depth = if self.protocol < 573 { 1.0 } else { 0.500001 };
        let below = self.ground_pos(world, depth);
        let friction = if self.on_ground {
            drag(world.block(below).map_or(0.6, |c| c.friction), self.traits.attributes[6])
        } else {
            1.0
        };
        let speed = self.traits.attributes[0] as f32;
        let speed = match self.on_ground {
            // Slippery ground accelerates less; the newest versions leave rough ground alone.
            true if self.protocol < 776 || friction as f64 > 0.6 => speed * (0.21600002 / (friction * friction * friction)),
            true => speed,
            false => 0.02,
        };
        self.steer(speed, steer);
        let climbing = self.climbing(world);
        if climbing {
            let max = 0.15f32 as f64;
            self.vel = [self.vel[0].clamp(-max, max), self.vel[1].max(-max), self.vel[2].clamp(-max, max)];
        }
        self.travel(world);
        if (self.blocked || input.jump) && self.climbing(world) {
            self.vel[1] = 0.2;
        }

        let vy = match self.traits.effects[1] {
            Some(level) => self.vel[1] + (0.05 * (level + 1) as f64 - self.vel[1]) * 0.2,
            None => self.vel[1] - self.gravity(),
        };
        let air = drag(0.91, self.traits.attributes[7]);
        let side = (friction * air) as f64;
        self.vel = [self.vel[0] * side, vy * drag(0.98, self.traits.attributes[7]) as f64, self.vel[2] * side];
    }

    fn travel_in_fluid(&mut self, world: &World, steer: Vec3, _input: Input) {
        let falling = self.vel[1] <= 0.0;
        let old_y = self.pos[1];
        let gravity = self.gravity();
        let modern = self.protocol >= 393;
        let sink = |v: Vec3| -> Vec3 {
            if gravity == 0.0 {
                return v;
            }
            if !modern {
                return [v[0], v[1] - 0.02, v[2]];
            }
            let slow = gravity / 16.0;
            let hover = falling && (v[1] - 0.005).abs() >= 0.003 && (v[1] - slow).abs() < 0.003;
            [v[0], if hover { -0.003 } else { v[1] - slow }, v[2]]
        };
        if self.water > 0.0 {
            let mut slow = 0.8f32;
            let mut speed = 0.02f32;
            let mut skill = self.traits.attributes[5] as f32;
            if !self.on_ground {
                skill *= 0.5;
            }
            if skill > 0.0 {
                slow += (0.54600006 - slow) * skill;
                speed += (self.traits.attributes[0] as f32 - speed) * skill;
            }
            self.steer(speed, steer);
            self.travel(world);
            if self.blocked && self.climbing(world) {
                self.vel[1] = 0.2;
            }
            let v = self.vel;
            self.vel = sink([v[0] * slow as f64, v[1] * 0.8f32 as f64, v[2] * slow as f64]);
        } else {
            self.steer(0.02, steer);
            self.travel(world);
            let shallow = self.lava <= 0.4;
            let v = self.vel;
            self.vel = if shallow && modern {
                sink([v[0] * 0.5, v[1] * 0.8f32 as f64, v[2] * 0.5])
            } else {
                v.map(|v| v * 0.5)
            };
            self.vel[1] -= gravity / 4.0;
        }
        if self.blocked {
            // Climbing out onto a ledge.
            let up = [self.vel[0], self.vel[1] + 0.6f32 as f64 - self.pos[1] + old_y, self.vel[2]];
            let space = self.bounds().moved(up);
            if self.boxes(world, space).is_empty() && !self.any_fluid(world, space) {
                self.vel[1] = 0.3f32 as f64;
            }
        }
    }

    fn climbing(&self, world: &World) -> bool {
        world.flags(self.block_pos()) & flag::CLIMB != 0
    }

    // ----------------------------------------------------------- collisions

    /// Moves by the current velocity as far as the blocks allow.
    fn travel(&mut self, world: &World) {
        let mut wish = self.vel;
        if let Some(factor) = self.stuck.take() {
            wish = std::array::from_fn(|a| wish[a] * factor[a]);
            self.vel = [0.0; 3];
        }
        let done = self.collide(world, wish);
        self.path = [self.pos, wish, done];
        let moved = length_sq(done);
        if moved > 1e-7 || (self.protocol >= 768 && length_sq(wish) - moved < 1e-7) {
            self.pos = add(self.pos, done);
        }
        // The comparison forgives rounding on the sides since 1.14, but not up and down.
        let hit = |a: usize| if self.protocol < 477 { wish[a] != done[a] } else { (wish[a] - done[a]).abs() >= 1e-5f32 as f64 };
        let (hit_x, hit_y, hit_z) = (hit(0), wish[1] != done[1], hit(2));
        self.blocked = hit_x || hit_z;
        self.on_ground = hit_y && wish[1] < 0.0;
        self.support = self.find_support(world, done);
        if self.water == 0.0 {
            // Falling into water is noticed at once. The newest versions look for lava too.
            self.touch_fluids(world, self.protocol >= 775);
        }

        let landed = world.flags(self.ground_pos(world, 0.2));
        if hit_x {
            self.vel[0] = 0.0;
        }
        if hit_z {
            self.vel[2] = 0.0;
        }
        if hit_y {
            self.vel[1] = if self.on_ground { self.bounce(landed, done) } else { 0.0 };
        }
        if self.protocol < 768 {
            self.step_on(world);
        }
        // Soul sand and honey, unless "soul speed" cancels it.
        let here = self.block_pos();
        let mut slow = world.flags(here) & flag::SLOW != 0;
        if !slow && !world.block(here).is_some_and(|c| c.fluid & 128 == 0 && c.fluid & 15 != 0) {
            slow = world.flags(self.ground_pos(world, 0.500001)) & flag::SLOW != 0;
        }
        if slow {
            let factor = 0.4f32 + (1.0 - 0.4) * self.traits.attributes[4] as f32;
            self.vel[0] *= factor as f64;
            self.vel[2] *= factor as f64;
        }
    }

    /// Walking on slime is slow and sticky.
    fn step_on(&mut self, world: &World) {
        let fall = self.vel[1].abs();
        if self.on_ground && fall < 0.1 && world.flags(self.ground_pos(world, 0.2)) & flag::SLIME != 0 {
            self.vel[0] *= 0.4 + fall * 0.2;
            self.vel[2] *= 0.4 + fall * 0.2;
        }
    }

    /// Vertical speed after landing: slime and beds throw the player back up.
    fn bounce(&self, landed: u16, done: Vec3) -> f64 {
        let modern = self.protocol >= 776;
        let strength = match landed {
            f if f & flag::SLIME != 0 => 1.0,
            f if f & flag::BED != 0 => if modern { 0.75 } else { 0.66f32 as f64 },
            _ => return 0.0,
        };
        let speed = self.vel[1];
        if !modern {
            return if speed < 0.0 { -speed * strength } else { 0.0 };
        }
        if -speed <= self.gravity() {
            return 0.0;
        }
        let part = done[1] / speed;
        (part * self.gravity() - speed) * (1.0 + part * (0.98f32 as f64 - 1.0)) * strength
    }

    fn collide(&self, world: &World, wish: Vec3) -> Vec3 {
        if length_sq(wish) == 0.0 {
            return wish;
        }
        let own = self.bounds();
        let step = self.traits.attributes[3] as f32;
        let done = self.slide(&self.boxes(world, own.reaching(wish)), own, wish);
        let hit = |a: usize| wish[a] != done[a];
        let landing = hit(1) && wish[1] < 0.0;
        if step <= 0.0 || !(landing || self.on_ground) || !(hit(0) || hit(2)) {
            return done;
        }
        // Blocked sideways on the ground: try every ledge up to the step height.
        let ground = if landing { own.moved([0.0, done[1], 0.0]) } else { own };
        let mut area = ground.reaching([wish[0], step as f64, wish[2]]);
        if !landing {
            area.min[1] += -1e-5f32 as f64;
        }
        let boxes = self.boxes(world, area);
        let mut ledges: Vec<f32> = boxes
            .iter()
            .flat_map(|b| [b.min[1], b.max[1]])
            .map(|y| (y - ground.min[1]) as f32)
            .filter(|h| *h >= 0.0 && *h != done[1] as f32 && *h <= step)
            .collect();
        ledges.sort_by(f32::total_cmp);
        for ledge in ledges {
            let up = self.slide(&boxes, ground, [wish[0], ledge as f64, wish[2]]);
            if up[0] * up[0] + up[2] * up[2] > done[0] * done[0] + done[2] * done[2] {
                return [up[0], up[1] - (own.min[1] - ground.min[1]), up[2]];
            }
        }
        done
    }

    /// Resolves one axis after the other: height first, then the side with more movement.
    fn slide(&self, boxes: &[Bounds], mut own: Bounds, wish: Vec3) -> Vec3 {
        let mut done = wish;
        if boxes.is_empty() {
            return done;
        }
        for a in self.axis_order(wish) {
            let mut d = wish[a];
            if d != 0.0 {
                for b in boxes {
                    if d.abs() < 1e-7 && !b.joined {
                        d = 0.0;
                        break;
                    }
                    let aside = |o: usize| b.max[o] <= own.min[o] + 1e-7 || b.min[o] >= own.max[o] - 1e-7;
                    if (0..3).any(|o| o != a && aside(o)) {
                        continue;
                    }
                    if d > 0.0 {
                        let gap = b.min[a] - own.max[a];
                        if gap >= -1e-7 {
                            d = d.min(gap);
                        }
                    } else {
                        let gap = b.max[a] - own.min[a];
                        if gap <= 1e-7 {
                            d = d.max(gap);
                        }
                    }
                }
            }
            done[a] = d;
            own.min[a] += d;
            own.max[a] += d;
        }
        done
    }

    fn axis_order(&self, wish: Vec3) -> [usize; 3] {
        if self.protocol >= 477 && wish[0].abs() < wish[2].abs() { [1, 2, 0] } else { [1, 0, 2] }
    }

    /// Collision boxes of all blocks that overlap an area.
    fn boxes(&self, world: &World, area: Bounds) -> Vec<Bounds> {
        let mut found = Vec::new();
        self.each_box(world, area, |_, b| found.push(b));
        found
    }

    fn each_box(&self, world: &World, area: Bounds, mut f: impl FnMut(Pos, Bounds)) {
        let low = area.min.map(|v| (v - 1e-7).floor() as i32);
        let high = area.max.map(|v| (v + 1e-7).floor() as i32);
        // One lower: fences and walls are taller than their block.
        for z in low[2]..=high[2] {
            for y in low[1] - 1..=high[1] {
                for x in low[0]..=high[0] {
                    let shape = world.shape([x, y, z]);
                    let origin = [x, y, z].map(f64::from);
                    let placed = |b: &[f32; 6]| {
                        let min = std::array::from_fn(|a| origin[a] + b[a] as f64);
                        (min, std::array::from_fn(|a| origin[a] + b[a + 3] as f64))
                    };
                    // The game compares whole cubes exactly and other shapes with some slack.
                    let slack = if shape == FULL { 0.0 } else { 1e-7 };
                    if shape.iter().any(|b| area.overlaps(placed(b).0, placed(b).1, slack)) {
                        for (n, b) in shape.iter().enumerate() {
                            let (min, max) = placed(b);
                            f([x, y, z], Bounds { min, max, joined: n > 0 });
                        }
                    }
                }
            }
        }
    }

    /// The block under the player's feet that counts when several do (since 1.20).
    fn find_support(&self, world: &World, moved: Vec3) -> Option<Pos> {
        if !self.on_ground || self.protocol < 763 {
            return None;
        }
        let mut feet = self.bounds();
        feet.max[1] = feet.min[1];
        feet.min[1] -= 1e-6;
        let nearest = |area: Bounds| {
            let mut best: Option<(f64, Pos)> = None;
            self.each_box(world, area, |pos, _| {
                let center = pos.map(|v| v as f64 + 0.5);
                let distance = length_sq(std::array::from_fn(|a| center[a] - self.pos[a]));
                let order = |p: Pos| (p[1], p[2], p[0]);
                if best.is_none_or(|(d, p)| distance < d || distance == d && order(p) < order(pos)) {
                    best = Some((distance, pos));
                }
            });
            best.map(|(_, pos)| pos)
        };
        nearest(feet).or_else(|| nearest(feet.moved([-moved[0], 0.0, -moved[2]])))
    }

    /// The block whose properties apply `depth` below the feet.
    fn ground_pos(&self, world: &World, depth: f32) -> Pos {
        let y = (self.pos[1] - depth as f64).floor() as i32;
        match self.support {
            Some(pos) if world.flags(pos) & flag::TALL != 0 => pos,
            Some([x, _, z]) => [x, y, z],
            None => [self.pos[0].floor() as i32, y, self.pos[2].floor() as i32],
        }
    }

    // -------------------------------------------------- fluids and effects

    fn any_fluid(&self, world: &World, area: Bounds) -> bool {
        let low = area.min.map(|v| v.floor() as i32);
        let high = area.max.map(|v| v.ceil() as i32);
        (low[0]..high[0]).any(|x| {
            (low[1]..high[1])
                .any(|y| (low[2]..high[2]).any(|z| world.block([x, y, z]).is_some_and(|c| c.fluid != 0)))
        })
    }

    /// Measures how deep the player stands in water or lava, and lets currents push.
    fn touch_fluids(&mut self, world: &World, with_lava: bool) {
        self.water = 0.0;
        if with_lava {
            self.lava = 0.0;
        }
        let own = self.bounds();
        let low = own.min.map(|v| (v + 0.001).floor() as i32);
        let high = own.max.map(|v| (v - 0.001).ceil() as i32);
        let mut push = [([0.0; 3], 0), ([0.0; 3], 0)];
        for x in low[0]..high[0] {
            for y in low[1]..high[1] {
                for z in low[2]..high[2] {
                    let Some(class) = world.block([x, y, z]).filter(|c| c.fluid != 0) else { continue };
                    let lava = class.fluid & 128 != 0;
                    if lava && !with_lava {
                        continue;
                    }
                    let same = |c: &Class| c.fluid != 0 && (c.fluid & 128 != 0) == lava;
                    let full = world.block([x, y + 1, z]).is_some_and(same);
                    let top = y as f64 + if full { 1.0 } else { fluid_height(class) as f32 as f64 };
                    if top < own.min[1] + 0.001 {
                        continue;
                    }
                    let depth = if lava { &mut self.lava } else { &mut self.water };
                    *depth = depth.max(top - own.min[1]);
                    let mut flow = flow(world, [x, y, z], class);
                    if *depth < 0.4 {
                        flow = flow.map(|v| v * *depth);
                    }
                    let sum = &mut push[lava as usize];
                    *sum = (add(sum.0, flow), sum.1 + 1);
                }
            }
        }
        for ((sum, count), scale) in push.into_iter().zip([0.014, 0.0023333333333333335]) {
            if count == 0 || length_sq(sum) < 1e-5 {
                continue;
            }
            let mut push = sum.map(|v| v / count as f64 * scale);
            // A still player always notices a current.
            if self.vel[0].abs() < 0.003 && self.vel[2].abs() < 0.003 && length_sq(push).sqrt() < 0.0045000000000000005 {
                push = normalize(push).map(|v| v * 0.0045000000000000005);
            }
            self.vel = add(self.vel, push);
        }
    }

    /// The space the body went through in the last tick. Since 1.21.2 the game checks the whole
    /// way, one axis after the other; before, only the place where it ended.
    fn touched_space(&self) -> Vec<Bounds> {
        let mut own = self.bounds();
        if self.protocol < 768 {
            return vec![own];
        }
        let [from, wish, done] = self.path;
        own = own.moved(std::array::from_fn(|a| from[a] - self.pos[a]));
        let mut space = Vec::new();
        for a in self.axis_order(wish) {
            if done[a] != 0.0 {
                let mut part = [0.0; 3];
                part[a] = done[a];
                space.push(own.reaching(part));
                own = own.moved(part);
            }
        }
        if space.is_empty() {
            space.push(own);
        }
        space
    }

    /// Cobwebs, berry bushes, powder snow, honey and bubble columns act on whoever touches them.
    fn touch_blocks(&mut self, world: &World) {
        if self.protocol >= 768 {
            self.step_on(world);
        }
        let mut seen: Vec<Pos> = Vec::new();
        for area in self.touched_space() {
            let low = area.min.map(|v| (v + 1e-5).floor() as i32);
            let high = area.max.map(|v| (v - 1e-5).floor() as i32);
            for x in low[0]..=high[0] {
                for y in low[1]..=high[1] {
                    for z in low[2]..=high[2] {
                        let flags = world.flags([x, y, z]);
                        if flags & !flag::AIR != 0 && !seen.contains(&[x, y, z]) {
                            seen.push([x, y, z]);
                            self.touch_block(world, [x, y, z], flags);
                        }
                    }
                }
            }
        }
    }

    fn touch_block(&mut self, world: &World, [x, y, z]: Pos, flags: u16) {
        if flags & flag::WEB != 0 {
            self.stuck = Some([0.25, 0.05f32 as f64, 0.25]);
        } else if flags & flag::BERRY != 0 {
            self.stuck = Some([0.8f32 as f64, 0.75, 0.8f32 as f64]);
        } else if flags & flag::POWDER != 0 && self.block_pos() == [x, y, z] {
            self.stuck = Some([0.9f32 as f64, 1.5, 0.9f32 as f64]);
        } else if flags & flag::HONEY != 0 {
            self.slide_down([x, y, z]);
        } else if flags & (flag::BUBBLE_UP | flag::BUBBLE_DOWN) != 0 {
            let open = world.flags([x, y + 1, z]) & flag::AIR != 0;
            let v = self.vel[1];
            self.vel[1] = match (flags & flag::BUBBLE_DOWN != 0, open) {
                (true, true) => (v - 0.03).max(-0.9),
                (true, false) => (v - 0.03).max(-0.3),
                (false, true) => (v + 0.1).min(1.8),
                (false, false) => (v + 0.06).min(0.7),
            };
        }
    }

    /// Sticking to the side of a honey block.
    fn slide_down(&mut self, [x, y, z]: Pos) {
        // Since 1.21.2 the check runs after gravity, so gravity is taken out and put back.
        let late = self.protocol >= 768;
        let (raw, cooked) = (|v: f64| if late { v / 0.98f32 as f64 + 0.08 } else { v }, |v: f64| if late { (v - 0.08) * 0.98f32 as f64 } else { v });
        let speed = raw(self.vel[1]);
        let aside = |a: usize, b: i32| (b as f64 + 0.5 - self.pos[a]).abs() + 1e-7 > 0.4375 + WIDTH / 2.0;
        let high = self.pos[1] > y as f64 + 0.9375 - 1e-7;
        if self.on_ground || high || speed >= -0.08 || !(aside(0, x) || aside(2, z)) {
            return;
        }
        if speed < -0.13 {
            self.vel[0] *= -0.05 / speed;
            self.vel[2] *= -0.05 / speed;
        }
        self.vel[1] = cooked(-0.05);
    }
}

/// Direction in which a fluid block pushes, towards lower neighbours.
fn flow(world: &World, [x, y, z]: Pos, class: &Class) -> Vec3 {
    const SIDES: [(i32, i32); 4] = [(0, -1), (1, 0), (0, 1), (-1, 0)];
    let own = fluid_height(class) as f32;
    let lava = class.fluid & 128;
    let related = |c: &Class| c.fluid == 0 || c.fluid & 128 == lava;
    let mut flow = [0.0; 3];
    for (dx, dz) in SIDES {
        let side = [x + dx, y, z + dz];
        let Some(next) = world.block(side).filter(|c| related(c)) else { continue };
        let mut height = fluid_height(next) as f32;
        let mut drop = 0.0;
        if height == 0.0 {
            if world.shape(side).is_empty()
                && let Some(below) = world.block([side[0], y - 1, side[2]]).filter(|c| related(c))
            {
                height = fluid_height(below) as f32;
                if height > 0.0 {
                    drop = own - (height - 0.8888889);
                }
            }
        } else {
            drop = own - height;
        }
        flow[0] += (dx as f32 * drop) as f64;
        flow[2] += (dz as f32 * drop) as f64;
    }
    if class.fluid & 64 != 0 {
        // Falling next to a wall pulls down. The wall's far side decides, as in the game.
        let wall = |x: i32, y: i32, z: i32, dx: i32, dz: i32| {
            let (across, along, positive) = if dx != 0 { (2, 0, dx > 0) } else { (0, 2, dz > 0) };
            let Some(block) = world.block([x, y, z]) else { return false };
            if block.flags & flag::ICE != 0 || (block.fluid != 0 && block.fluid & 128 == lava) {
                return false;
            }
            // Soul sand is a little lower than it counts for.
            block.flags & (flag::SLOW | flag::HONEY) == flag::SLOW || world.shape([x, y, z]).iter().any(|b| {
                let far = if positive { b[along + 3] == 1.0 } else { b[along] == 0.0 };
                far && b[1] == 0.0 && b[4] == 1.0 && b[across] == 0.0 && b[across + 3] == 1.0
            })
        };
        if SIDES.iter().any(|(dx, dz)| wall(x + dx, y, z + dz, *dx, *dz) || wall(x + dx, y + 1, z + dz, *dx, *dz)) {
            flow = add(normalize(flow), [0.0, -6.0, 0.0]);
        }
    }
    normalize(flow)
}

/// Key presses as a movement vector (sideways, up, forward), scaled like the game does.
fn steering(protocol: i32, input: Input) -> Vec3 {
    let diagonal = input.strafe != 0 && input.forward != 0;
    let scale = if protocol >= 770 && diagonal { std::f32::consts::FRAC_1_SQRT_2 } else { 0.98 };
    [(input.strafe as f32 * scale) as f64, 0.0, (input.forward as f32 * scale) as f64]
}

#[cfg(test)]
mod tests {
    use super::super::world::tests::{empty, state_where};
    use super::*;

    const STONE: i32 = 1;

    /// A stone floor whose surface is at y = 64.
    fn floor(protocol: i32) -> World {
        let mut world = empty(protocol);
        for x in -20..20 {
            for z in -20..20 {
                world.set_state([x, 63, z], STONE);
            }
        }
        world
    }

    fn standing(world: &World, protocol: i32) -> Body {
        let mut body = Body { pos: [0.5, 64.0, 0.5], ..Body::new(protocol) };
        for _ in 0..3 {
            body.tick(world, Input::default());
        }
        assert!(body.on_ground);
        assert_eq!(body.pos, [0.5, 64.0, 0.5]);
        body
    }

    #[test]
    fn falls_like_the_game() {
        let world = floor(777);
        let mut body = Body { pos: [0.5, 70.0, 0.5], ..Body::new(777) };
        body.tick(&world, Input::default());
        assert_eq!(body.pos[1], 70.0);
        body.tick(&world, Input::default());
        // (0 - 0.08) * 0.98
        assert!((70.0 - body.pos[1] - 0.0784).abs() < 1e-6);
        for _ in 0..40 {
            body.tick(&world, Input::default());
        }
        assert_eq!((body.pos[1], body.on_ground), (64.0, true));
    }

    #[test]
    fn knockback_throws_and_comes_to_rest() {
        let world = floor(777);
        let mut body = standing(&world, 777);
        body.vel = [0.4, 0.36, 0.0];
        body.tick(&world, Input::default());
        assert!((body.pos[0] - 0.9).abs() < 1e-9 && (body.pos[1] - 64.36).abs() < 1e-9);
        assert!(!body.on_ground);
        for _ in 0..60 {
            body.tick(&world, Input::default());
        }
        assert!(body.on_ground && body.vel[0] == 0.0);
        assert!((2.0..4.0).contains(&body.pos[0]), "{:?}", body.pos);
    }

    #[test]
    fn walls_stop_and_ledges_are_climbed() {
        let mut world = floor(777);
        for y in 64..67 {
            world.set_state([3, y, 0], STONE);
        }
        let slab = state_where(&world, |c, s| s == [[0.0, 0.0, 0.0, 1.0, 0.5, 1.0]] && c.fluid == 0);
        world.set_state([-3, 64, 0], slab);
        // Yaw -90 looks along +x.
        let mut body = Body { yaw: -90.0, ..standing(&world, 777) };
        for _ in 0..40 {
            body.tick(&world, Input { forward: 1, ..Input::default() });
        }
        assert!((body.pos[0] - 2.7).abs() < 1e-6 && body.blocked, "{:?}", body.pos);
        for _ in 0..25 {
            body.tick(&world, Input { forward: -1, ..Input::default() });
        }
        assert_eq!(body.pos[1], 64.5, "{:?}", body.pos);
    }

    #[test]
    fn walking_speed_and_jump_height() {
        let world = floor(777);
        let mut body = standing(&world, 777);
        for _ in 0..20 {
            body.tick(&world, Input { forward: 1, ..Input::default() });
        }
        let start = body.pos[2];
        for _ in 0..20 {
            body.tick(&world, Input { forward: 1, ..Input::default() });
        }
        // The well-known 4.317 blocks per second.
        assert!((body.pos[2] - start - 4.317).abs() < 0.01, "{}", body.pos[2] - start);

        let mut top = 0.0f64;
        body.tick(&world, Input { jump: true, ..Input::default() });
        for _ in 0..12 {
            body.tick(&world, Input::default());
            top = top.max(body.pos[1]);
        }
        assert!((top - 65.2522).abs() < 1e-3, "{top}");
    }

    #[test]
    fn water_slows_the_fall_and_webs_hold() {
        let mut world = floor(777);
        let water = state_where(&world, |c, _| c.fluid == 8 && c.flags == 0);
        let web = state_where(&world, |c, _| c.flags & flag::WEB != 0);
        for y in 64..70 {
            for (x, state) in [(0, water), (5, web)] {
                world.set_state([x, y, 0], state);
            }
        }
        for x in [0.5, 5.5] {
            let mut body = Body { pos: [x, 68.0, 0.5], ..Body::new(777) };
            for _ in 0..20 {
                body.tick(&world, Input::default());
            }
            assert!((66.5..68.0).contains(&body.pos[1]) && !body.on_ground, "{x}: {:?}", body.pos);
        }
    }

    #[test]
    fn slime_bounces() {
        let mut world = floor(777);
        let slime = state_where(&world, |c, _| c.flags & flag::SLIME != 0);
        world.set_state([0, 63, 0], slime);
        let mut body = Body { pos: [0.5, 68.0, 0.5], ..Body::new(777) };
        let mut bounced = false;
        for _ in 0..40 {
            body.tick(&world, Input::default());
            bounced |= body.vel[1] > 0.5;
        }
        assert!(bounced);
    }
}
