//! A small top view of the surroundings, turned so that "up" is where the player looks.

use super::entities::Entities;
use super::physics::Body;
use super::world::World;

/// Width and height in pixels; each pixel covers half a block.
pub const SIZE: usize = 64;
const BLOCKS_PER_PIXEL: f64 = 0.5;

/// Row by row, three bytes of color per pixel.
pub type Map = Vec<u8>;

type Color = [u8; 3];
const UNKNOWN: Color = [0x0f, 0x13, 0x1b];
const HOLE: Color = [0x08, 0x0a, 0x10];
const WALL: Color = [0x5b, 0x6b, 0x8c];
const LEDGE: Color = [0x31, 0x5f, 0x97];
const FLOOR: Color = [0x21, 0x40, 0x68];
const LOWER: Color = [0x18, 0x2d, 0x49];
const WATER: Color = [0x2b, 0x8f, 0xd9];
const LAVA: Color = [0xe0, 0x6a, 0x2b];
const CREATURE: Color = [0xec, 0x70, 0x69];
const PLAYER: Color = [0xff, 0xd1, 0x66];
const SELF: Color = [0xff, 0xff, 0xff];

pub fn draw(world: &World, body: &Body, entities: &Entities) -> Map {
    let (sin, cos) = (body.yaw as f64).to_radians().sin_cos();
    let half = SIZE as f64 / 2.0;
    let mut map = Vec::with_capacity(SIZE * SIZE * 3);
    let feet = (body.pos[1] + 0.01).floor() as i32;
    for row in 0..SIZE {
        for column in 0..SIZE {
            let right = (column as f64 + 0.5 - half) * BLOCKS_PER_PIXEL;
            let ahead = (half - row as f64 - 0.5) * BLOCKS_PER_PIXEL;
            // Yaw 0 looks along +z with -x on the right.
            let x = body.pos[0] - ahead * sin - right * cos;
            let z = body.pos[2] + ahead * cos - right * sin;
            map.extend(column_color(world, x.floor() as i32, feet, z.floor() as i32));
        }
    }
    let mut dot = |right: f64, ahead: f64, size: i32, color: Color| {
        let (x, y) = ((half + right / BLOCKS_PER_PIXEL) as i32, (half - ahead / BLOCKS_PER_PIXEL) as i32);
        for (dx, dy) in (0..size * size).map(|i| (i % size, i / size)) {
            let (x, y) = (x + dx - size / 2, y + dy - size / 2);
            if (0..SIZE as i32).contains(&x) && (0..SIZE as i32).contains(&y) {
                let at = (y as usize * SIZE + x as usize) * 3;
                map[at..at + 3].copy_from_slice(&color);
            }
        }
    };
    for e in entities.all() {
        let (dx, dz) = (e.pos[0] - body.pos[0], e.pos[2] - body.pos[2]);
        if (e.pos[1] - body.pos[1]).abs() < 6.0 {
            let color = if e.is_player() { PLAYER } else { CREATURE };
            dot(-dx * cos - dz * sin, -dx * sin + dz * cos, 2, color);
        }
    }
    // An arrow head pointing up.
    for (row, width) in [(2, 1), (1, 2), (0, 3), (-1, 3)] {
        for i in 0..width * 2 - 1 {
            dot((i + 1 - width) as f64 * BLOCKS_PER_PIXEL, row as f64 * BLOCKS_PER_PIXEL, 1, SELF);
        }
    }
    map
}

fn column_color(world: &World, x: i32, feet: i32, z: i32) -> Color {
    if !world.is_loaded(x, z) {
        return UNKNOWN;
    }
    // Slabs, carpets and the like can be stepped on without jumping.
    let blocks = |y: i32| world.shape([x, y, z]).iter().any(|b| b[4] > 0.6);
    let fluid = |y: i32| world.block([x, y, z]).map_or(0, |c| c.fluid);
    if blocks(feet + 1) {
        return WALL;
    }
    if blocks(feet) {
        return if blocks(feet + 2) { WALL } else { LEDGE };
    }
    for depth in 0..5 {
        let y = feet - depth;
        match fluid(y) {
            0 => {}
            f if f & 128 != 0 => return LAVA,
            _ => return WATER,
        }
        if !world.shape([x, y - 1, z]).is_empty() {
            return if depth == 0 { FLOOR } else { LOWER };
        }
    }
    HOLE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_ahead() {
        let mut world = super::super::world::tests::empty(777);
        for (x, z) in (0..400).map(|i| (i % 20 - 10, i / 20 - 10)) {
            world.set_state([x, 63, z], 1);
        }
        // A wall east of the player.
        for (y, z) in (0..60).map(|i| (64 + i % 3, i / 3 - 10)) {
            world.set_state([4, y, z], 1);
        }
        let mut body = Body::new(777);
        (body.pos, body.yaw) = ([0.5, 64.0, 0.5], -90.0);
        let map = draw(&world, &body, &Entities::default());
        let at = |x: usize, y: usize| -> Color { map[(y * SIZE + x) * 3..][..3].try_into().unwrap() };
        assert_eq!(at(32, 24), WALL);
        assert_eq!(at(24, 32), FLOOR);
        assert_eq!(at(32, 40), FLOOR);
        assert_eq!(at(32, 31), SELF);
    }
}
