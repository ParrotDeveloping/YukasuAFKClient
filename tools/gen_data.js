// Regenerates src/proto/versions.rs (packet ids) and assets/data.bin (block shapes, item names,
// entity sizes, item component layouts) for every supported protocol.
//
//   node tools/gen_data.js <cache folder>
//
// Versions up to 26.1 come from PrismarineJS/minecraft-data (downloaded into the cache folder).
// Newer ones are read from an installed game. For each of those the cache folder needs:
//   <version>/reports   output of `java -cp <game classpath> net.minecraft.data.Main --reports`
//   <version>.json      output of `java -cp <game classpath> tools/GameDump.java <version>.json`
const fs = require('fs'), path = require('path'), zlib = require('zlib');
const cache = process.argv[2]; if (!cache) throw Error('cache folder missing');
const COVERED = [[47, '1.8.x', '1.8'], [110, '1.9.4', '1.9.4'], [210, '1.10.x', '1.10'], [316, '1.11.2', '1.11.2'], [340, '1.12.2', '1.12.2'], [404, '1.13.2', '1.13.2'], [498, '1.14.4', '1.14.4'], [578, '1.15.2', '1.15.2'], [736, '1.16.1', '1.16.1'], [753, '1.16.3', '1.16.2'], [754, '1.16.5', '1.16.5'], [755, '1.17', '1.17'], [756, '1.17.1', '1.17.1'], [757, '1.18.1', '1.18'], [758, '1.18.2', '1.18.2'], [761, '1.19.3', '1.19.3'], [762, '1.19.4', '1.19.4'], [763, '1.20.1', '1.20'], [764, '1.20.2', '1.20.2'], [765, '1.20.4', '1.20.3'], [766, '1.20.6', '1.20.5'], [767, '1.21.1', '1.21.1'], [768, '1.21.3', '1.21.3'], [769, '1.21.4', '1.21.4'], [770, '1.21.5', '1.21.5'], [771, '1.21.6', '1.21.6'], [772, '1.21.8', '1.21.8'], [773, '1.21.10', '1.21.9'], [774, '1.21.11', '1.21.11'], [775, '26.1', '26.1']];
const DUMPED = [[776, '26.2'], [777, '26.3']];

// ---- packet ids: [field, minecraft-data names, Mojang names, first protocol] --------------------
const PLAY_IN = [
  ['login', 'login', 'login'], ['keep_alive', 'keep_alive', 'keep_alive'], ['disconnect', 'kick_disconnect', 'disconnect'], ['legacy_chat', 'chat', ''], ['system_chat', 'system_chat', 'system_chat'], ['player_chat', 'player_chat', 'player_chat'],
  ['disguised_chat', 'profileless_chat', 'disguised_chat'], ['position', 'position', 'player_position'], ['resource_pack', 'resource_pack_send|add_resource_pack', 'resource_pack_push'], ['health', 'update_health', 'set_health'], ['ping', 'ping', 'ping'],
  ['transaction', 'transaction', ''], ['start_config', 'start_configuration', 'start_configuration'], ['transfer', 'transfer', 'transfer'], ['cookie_request', 'cookie_request', 'cookie_request'], ['store_cookie', 'store_cookie', 'store_cookie'],
  ['chunk_batch_finished', 'chunk_batch_finished', 'chunk_batch_finished'], ['legacy_title', 'title', ''], ['action_bar', 'action_bar', 'set_action_bar_text'], ['title', 'set_title_text', 'set_title_text'], ['subtitle', 'set_title_subtitle', 'set_subtitle_text'],
  ['block_entity', 'tile_entity_data', 'block_entity_data', 763], ['open_sign', 'open_sign_entity', 'open_sign_editor', 763],
  ['chunk', 'map_chunk', 'level_chunk_with_light'], ['chunk_bulk', 'map_chunk_bulk', ''], ['unload_chunk', 'unload_chunk', 'forget_level_chunk'], ['block_update', 'block_change', 'block_update'], ['blocks_update', 'multi_block_change', 'section_blocks_update'],
  ['explosion', 'explosion', 'explode'], ['velocity', 'entity_velocity', 'set_entity_motion'], ['respawn', 'respawn', 'respawn'], ['abilities', 'abilities', 'player_abilities'], ['rotation', 'player_rotation', 'player_rotation'],
  ['held_slot', 'held_item_slot', 'set_held_slot'], ['window_items', 'window_items', 'container_set_content'], ['set_slot', 'set_slot', 'container_set_slot'], ['player_slot', 'set_player_inventory', 'set_player_inventory'], ['open_window', 'open_window', 'open_screen'], ['close_window', 'close_window', 'container_close'],
  ['spawn', 'spawn_entity', 'add_entity'], ['spawn_living', 'spawn_entity_living', ''], ['spawn_player', 'named_entity_spawn', ''], ['entity_move', 'rel_entity_move', 'move_entity_pos'], ['entity_move_look', 'entity_move_look', 'move_entity_pos_rot'], ['entity_teleport', 'entity_teleport', 'teleport_entity'],
  ['entity_sync', 'sync_entity_position', 'entity_position_sync'], ['remove_entities', 'entity_destroy|destroy_entity', 'remove_entities'], ['attributes', 'entity_update_attributes|update_attributes', 'update_attributes'], ['effect', 'entity_effect', 'update_mob_effect'], ['effect_end', 'remove_entity_effect', 'remove_mob_effect'],
  ['passengers', 'set_passengers', 'set_passengers'], ['attach', 'attach_entity', '', 0, 47],
  ['player_info', 'player_info', 'player_info_update'], ['player_remove', 'player_remove', 'player_info_remove'], ['entity_event', 'entity_status', 'entity_event'], ['death', 'combat_event|death_combat_event', 'player_combat_kill'],
];
const PLAY_OUT = [
  ['teleport_confirm', 'teleport_confirm', 'accept_teleportation'], ['chat', 'chat|chat_message', 'chat'], ['chat_command', 'chat_command', 'chat_command'], ['chat_session', 'chat_session_update', 'chat_session_update'], ['chat_ack', 'message_acknowledgement', 'chat_ack'], ['client_command', 'client_command', 'client_command'],
  ['settings', 'settings', 'client_information'], ['keep_alive', 'keep_alive', 'keep_alive'], ['position_look', 'position_look', 'move_player_pos_rot'], ['swing', 'arm_animation', 'punch|swing'], ['resource_pack', 'resource_pack_receive', 'resource_pack'], ['pong', 'pong', 'pong'], ['transaction', 'transaction', ''], ['plugin', 'custom_payload', 'custom_payload'],
  ['config_ack', 'configuration_acknowledged|configuation_acknowledged', 'configuration_acknowledged'], ['cookie_response', 'cookie_response', 'cookie_response'], ['chunk_batch_received', 'chunk_batch_received', 'chunk_batch_received'], ['player_loaded', 'player_loaded', 'player_loaded'], ['tick_end', 'tick_end', 'client_tick_end'], ['sign_update', 'update_sign', 'sign_update', 763],
  ['position', 'position', 'move_player_pos'], ['look', 'look', 'move_player_rot'], ['flying', 'flying', 'move_player_status_only'], ['player_input', 'player_input', 'player_input'], ['attack', 'attack', 'attack'], ['interact', 'use_entity', 'interact'], ['use_item', 'use_item', 'use_item'], ['block_place', 'block_place', 'use_item_on'],
  ['dig', 'block_dig', 'player_action'], ['click', 'window_click', 'container_click'], ['close_window', 'close_window', 'container_close'], ['held_slot', 'held_item_slot', 'set_carried_item'],
];
const CONFIG_IN = [['cookie_request', 'cookie_request', 'cookie_request'], ['disconnect', 'disconnect', 'disconnect'], ['finish', 'finish_configuration', 'finish_configuration'], ['keep_alive', 'keep_alive', 'keep_alive'], ['ping', 'ping', 'ping'], ['registry', 'registry_data', 'registry_data'], ['resource_pack', 'resource_pack_send|add_resource_pack', 'resource_pack_push'], ['store_cookie', 'store_cookie', 'store_cookie'], ['transfer', 'transfer', 'transfer'], ['known_packs', 'select_known_packs', 'select_known_packs'], ['code_of_conduct', 'code_of_conduct', 'code_of_conduct']];
const CONFIG_OUT = [['settings', 'settings', 'client_information'], ['cookie_response', 'cookie_response', 'cookie_response'], ['plugin', 'custom_payload', 'custom_payload'], ['finish', 'finish_configuration', 'finish_configuration'], ['keep_alive', 'keep_alive', 'keep_alive'], ['pong', 'pong', 'pong'], ['resource_pack', 'resource_pack_receive', 'resource_pack'], ['known_packs', 'select_known_packs', 'select_known_packs'], ['accept_code', 'accept_code_of_conduct', 'accept_code_of_conduct']];

const row = (fields, lookup, protocol, column) => fields.map(f => {
  const names = f[column].split('|').filter(Boolean), skip = protocol < (f[3] ?? 0) || protocol > (f[4] ?? 1e9);
  return [f[0], skip ? -1 : names.map(lookup).find(id => id >= 0) ?? -1];
});
const mcdata = (p, state, dir) => { const m = p[state]?.[dir]?.types.packet[1][0].type[1].mappings ?? {}; const by = Object.fromEntries(Object.entries(m).map(([id, n]) => [n, +id])); return n => by[n] ?? -1 };
const mojang = (r, state, dir) => n => r[state][dir]['minecraft:' + n]?.protocol_id ?? -1;

// ---- binary output ------------------------------------------------------------------------------
class Out {
  constructor() { this.b = [] }
  var(n) { if (!Number.isInteger(n) || n < 0) throw Error('bad varint ' + n); while (n > 127) { this.b.push(n & 127 | 128); n >>>= 7 } this.b.push(n); return this }
  int(n) { return this.var(n + 1) } // -1 is common
  u8(n) { this.b.push(n & 255); return this }
  // Every coordinate the game uses is a multiple of 1/1024.
  fix(v) { const n = v * 1024; if (!Number.isInteger(n) || Math.abs(n) > 32767) throw Error('not a multiple of 1/1024: ' + v); this.b.push(n >> 8 & 255, n & 255); return this }
  str(s) { const b = Buffer.from(s ?? ''); this.var(b.length); for (const x of b) this.b.push(x); return this }
  list(a, f) { this.var(a.length); a.forEach(x => f(this, x)); return this }
}

// ---- blocks -------------------------------------------------------------------------------------
const FLAG = { CLIMB: 1, WEB: 2, BERRY: 4, POWDER: 8, SLOW: 16, HONEY: 32, SLIME: 64, BED: 128, BUBBLE_UP: 256, BUBBLE_DOWN: 512, TALL: 1024, AIR: 2048, ICE: 4096 };
const CLIMB = new Set(['ladder', 'vine', 'scaffolding', 'weeping_vines', 'weeping_vines_plant', 'twisting_vines', 'twisting_vines_plant', 'cave_vines', 'cave_vines_plant']);
const flags = name => (CLIMB.has(name) ? FLAG.CLIMB : 0) | (name === 'web' || name === 'cobweb' ? FLAG.WEB : 0) | (name === 'sweet_berry_bush' ? FLAG.BERRY : 0) | (name === 'powder_snow' ? FLAG.POWDER : 0) | (name === 'soul_sand' || name === 'honey_block' ? FLAG.SLOW : 0)
  | (name === 'honey_block' ? FLAG.HONEY : 0) | (name === 'slime' || name === 'slime_block' ? FLAG.SLIME : 0) | (/(^|_)bed$/.test(name) ? FLAG.BED : 0) | (/(fence|wall|fence_gate)$/.test(name) ? FLAG.TALL : 0) | (/^(cave_|void_)?air$/.test(name) ? FLAG.AIR : 0) | (name === 'ice' || name === 'frosted_ice' ? FLAG.ICE : 0);
const friction = name => ({ ice: 1, packed_ice: 1, frosted_ice: 1, blue_ice: 2, slime: 3, slime_block: 3 })[name] ?? 0;
const FRICTION = [0.6, 0.98, 0.989, 0.8];
const fluid = level => level === 0 ? 8 : level < 8 ? 8 - level : 8 | 64;
// Per state: [name, shape, fluid, extra flags]
function mcdataBlocks(blocks, shapes, protocol) {
  const states = [];
  for (const b of blocks) {
    const old = protocol < 393, min = old ? b.id * 16 : b.minStateId, max = old ? min + 15 : b.maxStateId, ids = shapes.blocks[b.name];
    for (let id = min; id <= max; id++) {
      const at = {}; let n = id - min;
      for (const s of [...b.states ?? []].reverse()) { const v = n % s.num_values; n = Math.floor(n / s.num_values); at[s.name] = s.type === 'bool' ? v === 0 : s.values ? s.values[v] : v }
      const level = old ? (id - min) & 15 : +at.level;
      let f = 0; if (/^(flowing_)?water$/.test(b.name)) f = fluid(level); else if (/^(flowing_)?lava$/.test(b.name)) f = fluid(level) | 128;
      else if (at.waterlogged === true || /^(kelp|kelp_plant|seagrass|tall_seagrass|bubble_column)$/.test(b.name)) f = 8;
      const shape = ids === undefined ? (b.boundingBox === 'block' ? [[0, 0, 0, 1, 1, 1]] : []) : shapes.shapes[Array.isArray(ids) ? ids[Math.min(id - min, ids.length - 1)] : ids];
      states[id] = [b.name, shape, f, b.name === 'bubble_column' ? (at.drag === true ? FLAG.BUBBLE_DOWN : FLAG.BUBBLE_UP) : 0];
    }
  }
  return states;
}
function dumpedBlocks(d) {
  return d.states.map(([name, shape, f, slip, speed, jump, drag, climb]) => {
    // The game itself confirms what the name rules above assume for the older versions.
    const want = [FRICTION[friction(name)], flags(name) & FLAG.SLOW ? 0.4 : 1, flags(name) & FLAG.HONEY ? 0.5 : 1, !!(flags(name) & FLAG.CLIMB)].map(x => typeof x === 'number' ? Math.fround(x) : x), have = [slip, speed, jump, climb].map(x => typeof x === 'number' ? Math.fround(x) : x);
    if (String(want) !== String(have)) throw Error(`${name}: rules say ${want}, game says ${have}`);
    return [name, d.shapes[shape], f, name === 'bubble_column' ? (drag ? FLAG.BUBBLE_DOWN : FLAG.BUBBLE_UP) : 0];
  });
}
function writeBlocks(out, states) {
  const shapes = new Map([['[]', 0]]), classes = new Map(), runs = [];
  for (let i = 0; i < states.length; i++) {
    const [name, shape, f, extra] = states[i] ?? ['air', [], 0, 0], key = JSON.stringify(shape);
    if (!shapes.has(key)) shapes.set(key, shapes.size);
    const c = [shapes.get(key), friction(name), flags(name) | extra, f].join(); if (!classes.has(c)) classes.set(c, classes.size);
    const id = classes.get(c); if (runs.at(-1)?.[1] === id) runs.at(-1)[0]++; else runs.push([1, id]);
  }
  out.list([...shapes.keys()], (o, s) => o.list(JSON.parse(s), (o, box) => box.forEach(v => o.fix(v))));
  out.list([...classes.keys()], (o, c) => { const [s, slip, fl, f] = c.split(',').map(Number); o.var(s).u8(slip).var(fl).u8(f) });
  out.list(runs, (o, [n, c]) => o.var(n).var(c));
  return `${states.length} durum, ${shapes.size} şekil, ${classes.size} sınıf`;
}

// ---- item component layouts, compiled from ProtoDef into a flat node table ------------------------
const OP = { VOID: 0, VAR: 1, BYTES: 2, STR: 3, NBT: 4, OPT: 5, ARR: 6, SEQ: 7, SWITCH: 8, HOLDER: 9, HOLDERS: 10, SLOT: 11, TEMPLATE: 12, COMPONENT: 13 };
const SIZE = { bool: 1, i8: 1, u8: 1, i16: 2, u16: 2, i32: 4, u32: 4, f32: 4, i64: 8, f64: 8, UUID: 16 };
class Layout {
  constructor(types) { this.types = types; this.nodes = []; this.named = new Map(); this.same = new Map() }
  add(node) { const key = JSON.stringify(node); if (!this.same.has(key)) { this.same.set(key, this.nodes.length); this.nodes.push(node) } return this.same.get(key) }
  type(t) {
    const [k, a] = Array.isArray(t) ? t : [t];
    if (k in SIZE) return this.add([OP.BYTES, SIZE[k]]);
    switch (k) {
      case 'void': return this.add([OP.VOID]);
      case 'varint': case 'varlong': return this.add([OP.VAR]);
      case 'string': case 'pstring': case 'ByteArray': return this.add([OP.STR]);
      case 'anonymousNbt': case 'anonOptionalNbt': case 'nbt': return this.add([OP.NBT]);
      case 'Slot': return this.add([OP.SLOT]);
      case 'ItemStackTemplate': return this.add([OP.TEMPLATE]);
      case 'SlotComponent': return this.add([OP.COMPONENT]);
      case 'SlotComponentType': return this.add([OP.VAR]);
      case 'mapper': return this.type(a.type);
      case 'option': return this.add([OP.OPT, this.type(a)]);
      case 'array': if (a.countType !== 'varint') throw Error('array count ' + JSON.stringify(a)); return this.add([OP.ARR, this.type(a.type)]);
      case 'bitfield': return this.add([OP.BYTES, a.reduce((s, f) => s + f.size, 0) / 8]);
      case 'registryEntryHolder': return this.add([OP.HOLDER, this.type(a.otherwise.type)]);
      case 'registryEntryHolderSet': return this.add([OP.HOLDERS]);
      case 'container': return this.add([OP.SEQ, a.map((f, i) => {
        if (!Array.isArray(f.type) || f.type[0] !== 'switch') return this.type(f.type);
        const s = f.type[1], by = a[i - 1]; if (by?.name !== s.compareTo) throw Error('switch does not follow its selector: ' + s.compareTo);
        let sel = by.type; while (typeof sel === 'string' && this.types[sel] && this.types[sel] !== 'native') sel = this.types[sel];
        const value = v => v === 'true' ? 1 : v === 'false' ? 0 : sel[0] === 'mapper' ? +Object.keys(sel[1].mappings).find(k => sel[1].mappings[k] === v) : +v;
        const cases = Object.entries(s.fields).map(([v, t]) => [value(v), this.type(t)]); if (cases.some(c => Number.isNaN(c[0]))) throw Error('switch value in ' + JSON.stringify(s));
        return this.add([OP.SWITCH, s.default ? this.type(s.default) : this.type('void'), cases]);
      })]);
    }
    const def = this.types[k]; if (!def || def === 'native') throw Error('unknown type ' + JSON.stringify(t));
    if (this.named.has(k)) return this.named.get(k);
    const id = this.nodes.length; this.nodes.push(null); this.named.set(k, id); // reserved first: some types contain themselves
    this.nodes[id] = [OP.SEQ, [this.type(def)]]; return id;
  }
}
function writeComponents(out, types, order) {
  const layout = new Layout(types), sw = types.SlotComponent[1].find(f => f.name === 'data').type[1].fields;
  const ids = order.map(name => { const t = sw[name]; if (!t) throw Error('no layout for component ' + name); return layout.type(t) });
  out.list(layout.nodes, (o, n) => { o.u8(n[0]); switch (n[0]) { case OP.BYTES: case OP.OPT: case OP.ARR: case OP.HOLDER: o.var(n[1]); break; case OP.SEQ: o.list(n[1], (o, t) => o.var(t)); break; case OP.SWITCH: o.var(n[1]).list(n[2], (o, [v, t]) => o.var(v).var(t)) } });
  out.list(ids, (o, t) => o.var(t));
  for (const name of ['custom_name', 'item_name', 'lore', 'damage', 'max_damage']) out.int(order.indexOf(name));
  return `${order.length} bileşen`;
}
const order = types => { const m = types.SlotComponentType[1].mappings; return Object.keys(m).map(Number).sort((a, b) => a - b).map((id, i) => { if (id !== i) throw Error('component ids have gaps'); return m[id] }) };

// ---- the rest -----------------------------------------------------------------------------------
const snake = s => s.replace(/^minecraft:/, '').replace(/^(generic|player)\./, '').replace(/([a-z])([A-Z])/g, '$1_$2').toLowerCase();
const ATTRIBUTES = ['movement_speed', 'gravity', 'jump_strength', 'step_height', 'movement_efficiency', 'water_movement_efficiency', 'friction_modifier', 'air_drag_modifier', 'bounciness'];
const EFFECTS = ['jump_boost', 'levitation', 'slow_falling'];
const NOT_PICKABLE = /^(item|xp_orb|experience_orb|arrow|spectral_arrow|snowball|egg|ender_pearl|thrown.*|potion|splash_potion|lingering_potion|experience_bottle|xp_bottle|fireball.*|small_fireball|dragon_fireball|wither_skull|firework.*|fireworks.*|area_effect_cloud|lightning.*|marker|.*display|falling_block|falling_sand|fishing_bobber|fishing_float|eye_of_ender.*|evocation_fangs|evoker_fangs|llama_spit|tnt|primed_tnt|trident|wind_charge|breeze_wind_charge|ominous_item_spawner|leash_knot|painting|item_frame|glow_item_frame|ender_crystal|end_crystal|shulker_bullet)$/;

async function main() {
  const get = async f => { const file = path.join(cache, 'mcdata', f); if (!fs.existsSync(file)) { const r = await fetch('https://raw.githubusercontent.com/PrismarineJS/minecraft-data/master/data/' + f); if (!r.ok) throw Error(r.status + ' ' + f); fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, Buffer.from(await r.arrayBuffer())) } return JSON.parse(fs.readFileSync(file)) };
  const paths = (await get('dataPaths.json')).pc, load = (v, kind) => get(`${paths[v][kind]}/${kind}.json`), rows = [], blobs = [];
  const latest = JSON.parse(fs.readFileSync(path.join(cache, DUMPED.at(-1)[1] + '.json')));
  const size = Object.fromEntries(latest.entities.map(([, n, w, h]) => [n, [w, h]]));
  const finish = (protocol, name, out, note) => { const raw = Buffer.from(out.b), packed = zlib.deflateSync(raw, { level: 9 }); blobs.push([protocol, packed]); console.log(name.padEnd(8), note, `${raw.length} -> ${packed.length} bayt`) };
  const attributes = (out, ids) => { ATTRIBUTES.forEach(a => out.int(ids[a] ?? -1)) }, effects = (out, ids) => EFFECTS.forEach(e => out.int(ids[e] ?? -1));
  const entities = (out, list) => out.list(list, (o, [id, name, w, h, pick]) => o.var(id).str(name).var(Math.round(w * 1024)).var(Math.round(h * 1024)).u8(pick ? 1 : 0));

  for (const [protocol, name, v] of COVERED) {
    const p = await load(v, 'protocol'), out = new Out();
    rows.push([protocol, name, row(PLAY_IN, mcdata(p, 'play', 'toClient'), protocol, 1), row(PLAY_OUT, mcdata(p, 'play', 'toServer'), protocol, 1), row(CONFIG_IN, mcdata(p, 'configuration', 'toClient'), protocol, 1), row(CONFIG_OUT, mcdata(p, 'configuration', 'toServer'), protocol, 1)]);
    let note = writeBlocks(out, mcdataBlocks(await load(v, 'blocks'), await load(v, 'blockCollisionShapes'), protocol));
    const items = await load(v, 'items'), names = []; items.forEach(i => names[i.id] = i.displayName);
    if (protocol < 393) for (const b of await load(v, 'blocks')) names[b.id] ??= b.displayName;
    out.list(Array.from(names), (o, n) => o.str(n));
    out.list(items.flatMap(i => (i.variations ?? []).filter(x => x.displayName !== i.displayName).map(x => [i.id, x.metadata, x.displayName])), (o, [id, meta, n]) => o.var(id).var(meta).str(n));
    // Until 1.13 "objects" (boats, minecarts...) are numbered separately; they get 256 added here.
    entities(out, (await load(v, 'entities')).filter(e => e.id !== undefined).map(e => { const s = snake(e.name), [w, h] = size[s] ?? [0.6, 1.8]; return [e.id + (protocol < 477 && e.type === 'object' ? 256 : 0), e.displayName ?? e.name, e.width ?? w, e.height ?? h, !NOT_PICKABLE.test(s)] }));
    effects(out, Object.fromEntries((await load(v, 'effects')).map(e => [snake(e.name), e.id])));
    const attr = p.play.toClient.types.packet_entity_update_attributes?.[1].find(f => f.name === 'properties').type[1].type[1].find(f => f.name === 'key')?.type;
    attributes(out, attr?.[0] === 'mapper' ? Object.fromEntries(Object.entries(attr[1].mappings).map(([id, n]) => [snake(n), +id])) : {});
    if (protocol >= 766) note += ', ' + writeComponents(out, p.types, order(p.types));
    finish(protocol, name, out, note);
  }
  for (const [protocol, name] of DUMPED) {
    const report = JSON.parse(fs.readFileSync(path.join(cache, name, 'reports/packets.json'))), reg = JSON.parse(fs.readFileSync(path.join(cache, name, 'reports/registries.json'))), d = JSON.parse(fs.readFileSync(path.join(cache, name + '.json'))), out = new Out();
    const ids = r => Object.fromEntries(Object.entries(reg['minecraft:' + r].entries).map(([n, e]) => [snake(n), e.protocol_id]));
    rows.push([protocol, name, row(PLAY_IN, mojang(report, 'play', 'clientbound'), protocol, 2), row(PLAY_OUT, mojang(report, 'play', 'serverbound'), protocol, 2), row(CONFIG_IN, mojang(report, 'configuration', 'clientbound'), protocol, 2), row(CONFIG_OUT, mojang(report, 'configuration', 'serverbound'), protocol, 2)]);
    let note = writeBlocks(out, dumpedBlocks(d));
    out.list(d.items, (o, n) => o.str(n)).var(0);
    entities(out, d.entities.map(([id, n, w, h]) => [id, n.split('_').map(x => x[0].toUpperCase() + x.slice(1)).join(' '), w, h, !NOT_PICKABLE.test(n)]));
    effects(out, ids('mob_effect')); attributes(out, ids('attribute'));
    const components = Object.entries(reg['minecraft:data_component_type'].entries).sort((a, b) => a[1].protocol_id - b[1].protocol_id).map(([n]) => n.replace('minecraft:', ''));
    note += ', ' + writeComponents(out, require('./components.js')(protocol, components), components);
    finish(protocol, name, out, note);
  }

  const table = new Out().list(blobs, (o, [protocol, b]) => o.var(protocol).var(b.length));
  fs.writeFileSync(path.join(__dirname, '../assets/data.bin'), Buffer.concat([Buffer.from(table.b), ...blobs.map(b => b[1])]));
  const struct = (name, fields) => `#[derive(Debug)]\npub struct ${name} {\n${fields.map(f => `    pub ${f[0]}: i32,\n`).join('')}}\n`;
  const lit = (name, r) => `${name} { ${r.map(([f, id]) => `${f}: ${id}`).join(', ')} }`;
  fs.writeFileSync(path.join(__dirname, '../src/proto/versions.rs'), `//! Packet ids per protocol version. \`-1\` means the packet does not exist in that version.
//!
//! GENERATED by tools/gen_data.js. Sources: PrismarineJS/minecraft-data (up to 26.1) and the
//! packet report of the vanilla data generator (26.2, 26.3).

${struct('PlayIn', PLAY_IN)}
${struct('PlayOut', PLAY_OUT)}
${struct('ConfigIn', CONFIG_IN)}
${struct('ConfigOut', CONFIG_OUT)}
#[derive(Debug)]
pub struct Version {
    pub protocol: i32,
    pub name: &'static str,
    pub play_in: PlayIn,
    pub play_out: PlayOut,
    pub config_in: ConfigIn,
    pub config_out: ConfigOut,
}

/// Oldest first.
#[rustfmt::skip]
pub static VERSIONS: &[Version] = &[
${rows.map(([protocol, name, a, b, c, d]) => `    Version {
        protocol: ${protocol},
        name: "${name}",
        play_in: ${lit('PlayIn', a)},
        play_out: ${lit('PlayOut', b)},
        config_in: ${lit('ConfigIn', c)},
        config_out: ${lit('ConfigOut', d)},
    },
`).join('')}];
`);
  console.log('data.bin', fs.statSync(path.join(__dirname, '../assets/data.bin')).size, 'bayt');
}
module.exports = { COVERED, DUMPED, Out, snake };
if (require.main === module) main();
