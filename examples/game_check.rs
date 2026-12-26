//! Hareket ve eşya okuma kodunu oyunun kendisiyle karşılaştırır. Kayıtları `tools/GameCheck.java`
//! üretir: `cargo run --example game_check -- <kayıt klasörü> <protokol>`.

use serde_json::Value;
use std::sync::Arc;
use yukasu_afk::proto::buf::Reader;
use yukasu_afk::proto::data::Data;
use yukasu_afk::proto::items::read_item;
use yukasu_afk::proto::physics::{Body, Input};
use yukasu_afk::proto::world::World;

/// Sunucular 0,0001 bloktan küçük sapmaları fark etmez.
const LIMIT: f64 = 1e-4;

/// Her eşya, artan ya da eksik bayt kalmadan okunmalı.
fn items(lines: &str, data: &Data, protocol: i32) {
    let (mut good, mut all) = (0, 0);
    for line in lines.lines() {
        let (name, hex) = line.split_once(' ').unwrap();
        let bytes: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let mut r = Reader::new(&bytes);
        let read = read_item(protocol, data, &mut r);
        all += 1;
        if read.is_ok_and(|i| i.is_some()) && r.rest().is_empty() {
            good += 1;
        } else {
            println!("okunamayan eşya: {name}, artan {} bayt\n  {}", r.rest().len(), &hex[..hex.len().min(300)]);
        }
    }
    println!("{good}/{all} eşya eksiksiz okundu");
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let protocol: i32 = args[2].parse().unwrap();
    let data = Arc::new(Data::load(protocol).unwrap());
    items(&std::fs::read_to_string(format!("{}/items.txt", args[1])).unwrap(), &data, protocol);
    let (mut scenes, mut exact, mut ticks, mut worst) = (0, 0, 0, 0.0);
    for (n, line) in std::fs::read_to_string(format!("{}/physics.txt", args[1])).unwrap().lines().enumerate() {
        let scene: Value = serde_json::from_str(line).unwrap();
        let mut world = World::new(protocol, data.clone());
        world.enter(-64, 384, true);
        for (x, z) in (0..25).map(|i| (i % 5 - 2, i / 5 - 2)) {
            world.load_empty(x, z);
        }
        let number = |v: &Value| v.as_f64().unwrap();
        for b in scene["blocks"].as_array().unwrap() {
            let at = |i: usize| b[i].as_i64().unwrap() as i32;
            world.set_state([at(0), at(1), at(2)], at(3));
        }
        let mut body = Body::new(protocol);
        body.yaw = number(&scene["yaw"]) as f32;
        body.pos = std::array::from_fn(|i| number(&scene["start"][i]));
        scenes += 1;
        exact += 1;
        for (t, want) in scene["ticks"].as_array().unwrap().iter().enumerate() {
            if want[3].is_array() {
                body.vel = std::array::from_fn(|i| number(&want[3][i]));
            }
            let before = body.clone();
            let key = |i: usize| want[i].as_i64().unwrap() as i8;
            let input = Input { forward: key(0), strafe: key(1), jump: want[2].as_bool().unwrap() };
            body.tick(&world, input);
            let pos: [f64; 3] = std::array::from_fn(|i| number(&want[4 + i]));
            let vel: [f64; 3] = std::array::from_fn(|i| number(&want[8 + i]));
            let off = (0..3).map(|i| (body.pos[i] - pos[i]).abs().max((body.vel[i] - vel[i]).abs())).fold(0.0, f64::max);
            worst = if off > LIMIT { worst } else { off.max(worst) };
            if off > LIMIT || body.on_ground != want[7].as_bool().unwrap() {
                exact -= 1;
                println!(
                    "sahne {n} an {t}: fark {off:.6}\n  önce {:?} hız {:?} yer {}\n  bizim {:?} hız {:?} yer {}\n  oyun  {pos:?} hız {vel:?} yer {} {input:?}",
                    before.pos, before.vel, before.on_ground, body.pos, body.vel, body.on_ground, want[7]
                );
                let feet = before.block_pos();
                for (dy, dz, dx) in (0..45).map(|i| (i / 9 - 1, i / 3 % 3 - 1, i % 3 - 1)) {
                    let at = [feet[0] + dx, feet[1] + dy, feet[2] + dz];
                    if let Some(c) = world.block(at).filter(|c| c.shape != 0 || c.fluid != 0 || c.flags & !2048 != 0) {
                        println!("    {at:?} {:?} akışkan {} bayrak {}", world.shape(at), c.fluid, c.flags);
                    }
                }
                break;
            }
            ticks += 1;
        }
    }
    println!("{exact}/{scenes} sahne aynı, {ticks} an karşılaştırıldı, kabul edilen en büyük fark {worst:e}");
}
