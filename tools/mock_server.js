// Checks the client against every supported protocol without needing real servers.
// Packet layouts come from PrismarineJS/minecraft-data (read over HTTPS, not from our own code),
// so a wrong id or field order on our side shows up as a parse error here.
//
//   cargo build --example headless && node tools/mock_server.js [version ...]
const net = require('net'), zlib = require('zlib'), crypto = require('crypto'), { spawn } = require('child_process');
const VERSIONS = { '1.8': 47, '1.9.4': 110, '1.10': 210, '1.11': 316, '1.12.2': 340, '1.13.2': 404, '1.14.4': 498, '1.15.2': 578, '1.16.1': 736, '1.16.2': 754, '1.17': 755, '1.17.1': 756, '1.18': 757, '1.18.2': 758, '1.19.3': 761, '1.19.4': 762, '1.20': 763, '1.20.2': 764, '1.20.3': 765, '1.20.5': 766, '1.21.1': 767, '1.21.3': 768, '1.21.4': 769, '1.21.5': 770, '1.21.6': 771, '1.21.8': 772, '1.21.9': 773, '1.21.11': 774, '26.1': 775 };
// With ANTI_AFK=1 each session is held long enough to see the periodic arm swing.
const HOLD = process.env.ANTI_AFK ? 31000 : 0;
const CLIENT = process.platform === 'win32' ? 'target/debug/examples/headless.exe' : 'target/debug/examples/headless';

// ---- a tiny ProtoDef interpreter -------------------------------------------------------------
const varint = n => { const o = []; n >>>= 0; while (n > 127) { o.push(n & 127 | 128); n >>>= 7 } o.push(n); return Buffer.from(o) };
class In {
  constructor(b) { this.b = b; this.p = 0 }
  take(n) { if (n < 0 || this.p + n > this.b.length) throw Error('packet too short'); this.p += n; return this.b.subarray(this.p - n, this.p) }
  varint() { let v = 0; for (let s = 0; s < 35; s += 7) { const b = this.take(1)[0]; v |= (b & 127) << s; if (b < 128) return v } throw Error('bad varint') }
}
const NUM = { i8: [1, 'Int8'], u8: [1, 'UInt8'], i16: [2, 'Int16BE'], u16: [2, 'UInt16BE'], i32: [4, 'Int32BE'], u32: [4, 'UInt32BE'], f32: [4, 'FloatBE'], f64: [8, 'DoubleBE'], i64: [8, 'BigInt64BE'], u64: [8, 'BigUInt64BE'], li32: [4, 'Int32LE'] };
const nbtStr = s => Buffer.concat([Buffer.from([Buffer.byteLength(s) >> 8, Buffer.byteLength(s) & 255]), Buffer.from(s)]);
// A sign whose first line reads "tabela", as an NBT block entity.
const nbtSign = (named, json) => {
  const line = s => json ? nbtStr(JSON.stringify({ text: s })) : nbtStr(s);
  const list = Buffer.concat([Buffer.from([9]), nbtStr('messages'), Buffer.from([8, 0, 0, 0, 4]), ...['tabela', '', '', ''].map(line)]);
  return Buffer.concat([Buffer.from([10]), named ? nbtStr('') : Buffer.alloc(0), Buffer.from([10]), nbtStr('front_text'), list, Buffer.from([0, 0])]);
};
const nbtText = (named, text) => Buffer.concat([Buffer.from([10]), named ? Buffer.from([0, 0]) : Buffer.alloc(0), Buffer.from([8, 0, 4]), Buffer.from('text'), Buffer.from([text.length >> 8, text.length & 255]), Buffer.from(text), Buffer.from([0])]);
// Any compound as NBT: numbers become ints, arrays lists of compounds.
const nbt = (v, name) => { const head = (t) => Buffer.concat([Buffer.from([t]), name === undefined ? Buffer.alloc(0) : nbtStr(name)]); return Buffer.concat([head(10), nbtBody(v)]) };
const nbtBody = o => Buffer.concat([...Object.entries(o).map(([k, v]) => {
  const tag = t => Buffer.concat([Buffer.from([t]), nbtStr(k)]), int = n => { const b = Buffer.alloc(4); b.writeInt32BE(n); return b };
  if (typeof v === 'number') return Buffer.concat([tag(3), int(v)]); if (typeof v === 'string') return Buffer.concat([tag(8), nbtStr(v)]);
  if (Array.isArray(v)) return Buffer.concat([tag(9), Buffer.from([10]), int(v.length), ...v.map(nbtBody)]); return Buffer.concat([tag(10), nbtBody(v)]);
}), Buffer.from([0])]);

// ---- a chunk whose only blocks are a stone floor at y = 63, in every version's own layout -------
// Worlds had a fixed height before 1.17.
const heights = id => id >= 755 ? { min_y: -64, height: 384 } : { logical_height: 256 };
function floorChunk(id) {
  const stone = id < 393 ? 16 : 1, state = i => (i >> 8) === 15 ? stone : 0, i16 = n => { const b = Buffer.alloc(2); b.writeInt16BE(n); return b };
  if (id < 107) { const blocks = Buffer.alloc(8192); for (let i = 0; i < 4096; i++) blocks.writeUInt16LE(state(i), i * 2); return { mask: 1 << 3, data: Buffer.concat([blocks, Buffer.alloc(4096 + 256)]) } }
  // Five bits per block, so that entries cross word borders where the version allows it.
  const bits = 5, spanning = id < 735, words = [], palette = [0, stone, ...Array.from({ length: 15 }, (_, i) => i + 2)];
  const put = (word, shift, v) => { words[word] = (words[word] ?? 0n) | (v << BigInt(shift) & 0xffffffffffffffffn) };
  for (let i = 0; i < 4096; i++) { const v = BigInt(palette.indexOf(state(i))); if (spanning) { const at = i * bits; put(at >> 6, at & 63, v); if ((at & 63) + bits > 64) put((at >> 6) + 1, 0, v >> BigInt(64 - (at & 63))) } else put(Math.floor(i / 12), i % 12 * bits, v) }
  const longs = Buffer.alloc(words.length * 8); words.forEach((w, i) => longs.writeBigUInt64BE(w, i * 8));
  const floor = Buffer.concat([Buffer.from([bits]), varint(palette.length), ...palette.map(varint), id < 770 ? varint(words.length) : Buffer.alloc(0), longs]);
  if (id < 757) { const index = id >= 755 ? 7 : 3; return { mask: index === 7 ? [1n << 7n] : 1 << 3, data: Buffer.concat([id >= 477 ? i16(256) : Buffer.alloc(0), floor, id < 477 ? Buffer.alloc(4096) : Buffer.alloc(0), id < 393 ? Buffer.alloc(256) : id < 477 ? Buffer.alloc(1024) : Buffer.alloc(0)]) } }
  const single = v => Buffer.concat([Buffer.from([0]), varint(v), id < 770 ? varint(0) : Buffer.alloc(0)]);
  return { data: Buffer.concat(Array.from({ length: 24 }, (_, n) => Buffer.concat([i16(n === 7 ? 256 : 0), n === 7 ? floor : single(0), single(3)]))) };
}
class Proto {
  constructor(p, state, dir) { this.scopes = [p[state][dir].types, p[state].types ?? {}, p.types]; this.map = this.scopes[0].packet[1][0].type[1].mappings; this.types = this.scopes[0].packet[1][1].type[1].fields }
  find(n) { for (const s of this.scopes) if (s[n] && s[n] !== 'native') return s[n] }
  read(t, r, ctx = []) {
    const [k, a] = Array.isArray(t) ? t : [t];
    if (NUM[k]) return r.take(NUM[k][0])['read' + NUM[k][1]]();
    switch (k) {
      case 'varint': return r.varint();
      case 'varlong': { while (r.take(1)[0] > 127); return 0 }
      case 'bool': { const v = r.take(1)[0]; if (v > 1) throw Error('bad bool ' + v); return !!v }
      case 'void': return undefined;
      case 'UUID': return r.take(16).toString('hex');
      case 'lpVec3': { const first = r.take(1)[0]; if (first) { r.take(5); if (first & 4) r.varint() } return first }
      case 'string': case 'pstring': return r.take(r.varint()).toString();
      case 'restBuffer': return r.take(r.b.length - r.p);
      case 'buffer': return r.take(a.count !== undefined ? +a.count : this.read(a.countType, r, ctx));
      case 'option': return r.take(1)[0] ? this.read(a, r, ctx) : undefined;
      case 'array': { const n = a.count !== undefined ? +a.count : this.read(a.countType, r, ctx); return Array.from({ length: n }, () => this.read(a.type, r, ctx)) }
      case 'mapper': { const v = this.read(a.type, r, ctx); return a.mappings[v] ?? a.mappings['0x' + v.toString(16).padStart(2, '0')] ?? v }
      case 'switch': { let v = [...ctx].reverse()[0]; for (const part of a.compareTo.split('/')) v = part === '..' ? ctx[ctx.indexOf(v) - 1] : v?.[part]; const f = a.fields[String(v)] ?? a.default; return f === undefined ? undefined : this.read(f, r, ctx) }
      case 'container': { const o = {}; for (const f of a) { const v = this.read(f.type, r, [...ctx, o]); if (f.anon) Object.assign(o, v); else o[f.name] = v } return o }
      case 'bitfield': case 'bitflags': return this.read(k === 'bitflags' ? a.type : 'i' + a.reduce((s, f) => s + f.size, 0), r, ctx);
    }
    const def = this.find(k); if (!def) throw Error('unknown type ' + k);
    return this.read(def, r, ctx);
  }
  // Writes `v`; anything missing gets a neutral default.
  write(t, v, ctx = []) {
    const [k, a] = Array.isArray(t) ? t : [t];
    if (NUM[k]) { const b = Buffer.alloc(NUM[k][0]); b['write' + NUM[k][1]](/64/.test(k) && k[0] !== 'f' ? BigInt(v ?? 0) : v ?? 0); return b }
    switch (k) {
      case 'varint': case 'varlong': return varint(v ?? 0);
      case 'bool': return Buffer.from([v ? 1 : 0]);
      case 'void': return Buffer.alloc(0);
      case 'UUID': return v ? Buffer.from(v.replace(/-/g, ''), 'hex') : Buffer.alloc(16, 7);
      case 'lpVec3': {
        const { x = 0, y = 0, z = 0 } = v ?? {}, max = Math.max(...[x, y, z].map(Math.abs)); if (max < 3.05e-5) return Buffer.from([0]);
        const scale = Math.ceil(max), more = (scale & 3) !== scale, part = n => BigInt(Math.round((n / scale * 0.5 + 0.5) * 32766));
        const n = BigInt(more ? scale & 3 | 4 : scale) | part(x) << 3n | part(y) << 18n | part(z) << 33n, tail = Buffer.alloc(4); tail.writeUInt32BE(Number(n >> 16n));
        return Buffer.concat([Buffer.from([Number(n & 255n), Number(n >> 8n & 255n)]), tail, more ? varint(scale >> 2) : Buffer.alloc(0)]);
      }
      case 'string': case 'pstring': { const b = Buffer.from(v ?? ''); return Buffer.concat([varint(b.length), b]) }
      case 'nbt': return v ?? nbtText(true, '');
      case 'anonymousNbt': return v ?? nbtText(false, '');
      case 'optionalNbt': case 'anonOptionalNbt': return v ?? Buffer.from([0]);
      case 'restBuffer': return v ?? Buffer.alloc(0);
      case 'entityMetadataLoop': return Buffer.from([a.endVal]);
      case 'buffer': return a.count !== undefined ? v ?? Buffer.alloc(+a.count) : Buffer.concat([this.write(a.countType, (v ?? '').length), v ?? Buffer.alloc(0)]);
      case 'option': return v === undefined ? Buffer.from([0]) : Buffer.concat([Buffer.from([1]), this.write(a, v, ctx)]);
      case 'array': return Buffer.concat([a.countType ? this.write(a.countType, (v ?? []).length) : Buffer.alloc(0), ...(v ?? []).map(x => this.write(a.type, x, ctx))]);
      case 'mapper': { const e = Object.entries(a.mappings).find(([, n]) => n === v); return this.write(a.type, e ? +e[0] : typeof v === 'number' ? v : 0) }
      case 'switch': { let c = [...ctx].reverse()[0]; for (const part of a.compareTo.split('/')) c = part === '..' ? ctx[ctx.indexOf(c) - 1] : c?.[part]; const f = a.fields[String(c)] ?? a.default; return f === undefined ? Buffer.alloc(0) : this.write(f, v, ctx) }
      case 'container': { const o = { ...v }; return Buffer.concat(a.map(f => this.write(f.type, f.anon ? v : o[f.name], [...ctx, o]))) }
      case 'bitfield': return Buffer.alloc(a.reduce((s, f) => s + f.size, 0) / 8);
      case 'bitflags': return this.write(a.type, a.flags.reduce?.((bits, f, i) => bits | (v?.[f] ? 1 << i : 0), 0) ?? 0);
      case 'registryEntryHolder': return varint(typeof v === 'number' ? v + 1 : 1);
      case 'registryEntryHolderSet': return varint(1);
    }
    const def = this.find(k); if (!def) throw Error('unknown type ' + k);
    return this.write(def, v, ctx);
  }
  encode(name, v) { const e = Object.entries(this.map).find(([, n]) => n === name); if (!e) throw Error('no packet ' + name); return Buffer.concat([varint(+e[0]), this.write(this.types[name], v)]) }
  has(name) { return Object.values(this.map).includes(name) }
  decode(b) {
    const r = new In(b), id = r.varint(), name = this.map['0x' + id.toString(16).padStart(2, '0')]; if (!name) throw Error('unknown id ' + id);
    const v = this.read(this.types[name], r); if (r.p !== b.length) throw Error(`${name}: ${b.length - r.p} bytes left over`); return [name, v];
  }
}

// ---- one scripted session --------------------------------------------------------------------
async function check(version, port) {
  const id = VERSIONS[version];
  const p = await (await fetch(`https://raw.githubusercontent.com/PrismarineJS/minecraft-data/master/data/pc/${version}/protocol.json`)).json();
  const json = t => JSON.stringify({ text: t }), text = t => id >= 765 ? nbtText(false, t) : json(t);
  const paths = (await (await fetch('https://raw.githubusercontent.com/PrismarineJS/minecraft-data/master/data/dataPaths.json')).json()).pc;
  const kinds = await (await fetch(`https://raw.githubusercontent.com/PrismarineJS/minecraft-data/master/data/${paths[version].entities}/entities.json`)).json(), zombie = kinds.find(e => /^zombie$/i.test(e.name)).id, human = kinds.find(e => /^player$/i.test(e.name))?.id;
  const got = [], problems = [];
  const server = net.createServer(sock => {
    let state = 'handshaking', buf = Buffer.alloc(0), compress = false, enc, dec, secret, configs = 0, struck = false;
    const keys = crypto.generateKeyPairSync('rsa', { modulusLength: 1024 }), token = crypto.randomBytes(4);
    const raw = b => { if (compress) b = b.length >= 64 ? Buffer.concat([varint(b.length), zlib.deflateSync(b)]) : Buffer.concat([varint(0), b]); b = Buffer.concat([varint(b.length), b]); sock.write(enc ? enc.update(b) : b) };
    const send = (name, v) => raw(new Proto(p, state, 'toClient').encode(name, v));
    const maybe = (name, v) => new Proto(p, state, 'toClient').has(name) && send(name, v);
    const success = () => { send('compress', { threshold: 64 }); compress = true; send('success', { uuid: '00000000-0000-0000-0000-000000000000', username: 'Test' }); if (id < 764) { state = 'play'; play() } };
    const dimension = { name: 'minecraft:overworld', id: 0, element: heights(id) }, registries = { 'minecraft:dimension_type': { type: 'minecraft:dimension_type', value: [dimension] } };
    const config = () => { configs++; if (id >= 766) send('registry_data', { id: 'minecraft:dimension_type', entries: [{ key: dimension.name, value: nbt(heights(id)) }] }); else send('registry_data', { codec: nbt(registries) }); send('keep_alive', { keepAliveId: 5 }); send('ping', { id: 9 }); maybe('select_known_packs', { packs: [] }); if (configs === 1) pack(); send('finish_configuration') };
    const pack = () => maybe('add_resource_pack', { url: 'http://x/y', hash: 'h' }) || maybe('resource_pack_send', { url: 'http://x/y', hash: 'h' });
    const play = () => {
      send('login', { entityId: 7, dimensionCodec: nbt(registries, ''), dimension: id >= 751 ? nbt(heights(id), '') : id >= 735 ? dimension.name : 0, worldType: dimension.name }); if (id < 764) pack();
      const chunk = floorChunk(id), at = { x: 0, z: -1, groundUp: true, bitMap: chunk.mask, chunkData: chunk.data, biomes: id === 736 || id === 578 ? Array(1024).fill(1) : [] };
      if (id < 107) send('map_chunk_bulk', { skyLightSent: true, meta: [at], data: chunk.data }); else send('map_chunk', at);
      send('position', { x: 10.5, y: 64, z: -3.25, yaw: 90, pitch: 5, teleportId: 3 }); send('update_health', { health: 20, food: 20, foodSaturation: 5 });
      send('keep_alive', { keepAliveId: 77 });
      if (id < 755) { send('transaction', { windowId: 1, action: 4, accepted: false }); send('chat', { message: json('sohbet ' + 'x'.repeat(100)), position: 0 }); send('title', { action: 0, text: json('baslik') }) }
      else { send('ping', { id: 8 }); send('action_bar', { text: text('baslik') }); if (id < 759) send('chat', { message: json('sohbet ' + 'x'.repeat(100)), position: 0 }) }
      if (id >= 759) {
        send('system_chat', { content: text('sohbet ' + 'x'.repeat(100)), isActionBar: false });
        const type = id >= 767 ? 5 : 0; // out of range on purpose for holders: falls back to the default format
        send('player_chat', { plainMessage: 'imzali', signature: Buffer.alloc(256, 1), previousMessages: [], type, networkName: text('Ali') });
        send('profileless_chat', { message: text('gizli'), type, name: text('Veli') });
      }
      if (id >= 763) { send('tile_entity_data', { action: 7, nbtData: nbtSign(id < 764, id < 770) }); send('open_sign_entity', { isFrontText: true }) }
      maybe('chunk_batch_finished', { batchSize: 3 });
      const reason = { playerId: 7, entityId: 60, message: text('Test_Oyuncu dustu') }; if (id < 755) send('combat_event', { event: 2, ...reason }); else send('death_combat_event', reason);
      send('update_health', { health: 0, food: 1, foodSaturation: 0 });
      setTimeout(world, 900);
    };
    // Things that happen around the player once it stands on the floor.
    const world = () => {
      if (sock.destroyed) return;
      const slot = n => id < 393 ? (n ? { blockId: 264, itemCount: n, itemDamage: 0 } : { blockId: -1 }) : id < 766 ? (n ? { present: true, itemId: 5, itemCount: n } : { present: false }) : n ? { itemCount: n, itemId: 5, addedComponentCount: 2, removedComponentCount: 0, components: [{ type: 'custom_name', data: nbtText(false, 'Elmasim') }, { type: 'max_stack_size', data: 99 }] } : { itemCount: 0 };
      const items = Array.from({ length: id < 107 ? 45 : 46 }, (_, i) => slot(i === 36 ? 5 : i === 44 ? 2 : 0));
      send('window_items', { windowId: 0, stateId: 4, items, carriedItem: slot(0) }); send('update_health', { health: 20, food: 20, foodSaturation: 5 });
      const fixed = id < 107 ? 32 : 1, pos = x => ({ x: x * fixed, y: 64 * fixed, z: -3.25 * fixed });
      send(id < 759 ? 'spawn_entity_living' : 'spawn_entity', { entityId: 50, type: zombie, ...pos(2.5) }); send('entity_teleport', { entityId: 50, ...pos(9) });
      const step = id < 107 ? { dX: -16 } : { dX: -2048 }; send('rel_entity_move', { entityId: 50, dY: 0, dZ: 0, ...step });
      // Other people: one who was there all along and dies, and one who comes, walks around and leaves.
      const uuid = n => '0000000' + n + '-0000-4000-8000-000000000000', skin = [{ name: 'textures', key: 'textures', value: 'abc', signature: 'x' }];
      const enter = (entityId, name, x) => {
        const n = entityId % 10, all = { add_player: true, update_game_mode: true, update_listed: true, update_latency: true, update_display_name: true, update_list_order: true, update_hat: true };
        if (id >= 761) send('player_info', { action: all, data: [{ uuid: uuid(n), player: { name, properties: skin }, gamemode: 0, listed: 1, latency: 30, displayName: text('[VIP] ' + name), listPriority: 1, showHat: true }] });
        else send('player_info', { action: 'add_player', data: [{ uuid: uuid(n), name, properties: skin, gamemode: 0, ping: 30, displayName: json('[VIP] ' + name) }] });
        if (id < 764) send('named_entity_spawn', { entityId, playerUUID: uuid(n), ...pos(x) }); else send('spawn_entity', { entityId, objectUUID: uuid(n), type: human, ...pos(x) });
      };
      enter(61, 'Ahmet', 30.5); send('entity_status', { entityId: 61, entityStatus: 3 });
      if (!HOLD) return;
      const later = (ms, f) => setTimeout(() => state === 'play' && !sock.destroyed && f(), ms);
      later(9000, () => enter(62, 'Mehmet', 30.5)); later(16000, () => send('entity_teleport', { entityId: 62, ...pos(18.5) }));
      later(20000, () => send(id >= 755 && !new Proto(p, state, 'toClient').has('entity_destroy') ? 'destroy_entity' : 'entity_destroy', { entityId: 62, entityIds: [62] }));
    };
    const beats = setInterval(() => state === 'play' && !sock.destroyed && send('keep_alive', { keepAliveId: 79 }), 5000); sock.on('close', () => clearInterval(beats));
    sock.on('error', () => { }).on('data', d => {
      buf = Buffer.concat([buf, dec ? dec.update(d) : d]);
      for (; ;) {
        const r = new In(buf); let frame; try { frame = r.take(r.varint()) } catch { return } buf = buf.subarray(r.p);
        if (compress) { const f = new In(frame), n = f.varint(); frame = f.take(frame.length - f.p); if (n) frame = zlib.inflateSync(frame) }
        let name, v;
        try { [name, v] = new Proto(p, state, 'toServer').decode(frame) } catch (e) { problems.push(`${state}: ${e.message}`); continue }
        if (state !== 'status' && state !== 'handshaking') got.push([name, v]);
        if (name === 'set_protocol') { state = v.nextState === 1 ? 'status' : 'login'; if (state === 'login' && v.protocolVersion !== id && !(id === 316 || id === 754)) problems.push('handshake protocol ' + v.protocolVersion) }
        else if (name === 'ping_start') send('server_info', { response: JSON.stringify({ version: { name: version, protocol: id }, players: { online: 1, max: 2 }, description: 'x' }) });
        else if (name === 'ping') send('ping', { time: v.time });
        else if (name === 'login_start') { if (id >= 766) send('encryption_begin', { serverId: '', publicKey: keys.publicKey.export({ type: 'spki', format: 'der' }), verifyToken: token, shouldAuthenticate: false }); else success() }
        else if (name === 'encryption_begin') {
          const open = b => crypto.privateDecrypt({ key: keys.privateKey, padding: crypto.constants.RSA_PKCS1_PADDING }, b);
          secret = open(v.sharedSecret); if (!open(v.verifyToken).equals(token)) problems.push('verify token mismatch');
          enc = crypto.createCipheriv('aes-128-cfb8', secret, secret); dec = crypto.createDecipheriv('aes-128-cfb8', secret, secret); success();
        }
        else if (name === 'login_acknowledged') { state = 'configuration'; config() }
        else if (name === 'finish_configuration') { state = 'play'; if (configs === 1) play() }
        else if (name === 'client_command' && id >= 764) send('start_configuration');
        // The first hit is answered with knockback.
        else if (name === 'arm_animation' && !struck) { struck = true; send('entity_velocity', { entityId: 7, velocity: id >= 773 ? { x: 0, y: 0.4, z: 0.3 } : { x: 0, y: 3200, z: 2400 } }) }
        else if (name === 'configuration_acknowledged') { state = 'configuration'; config() }
        else if ((name === 'chat' && v.message === '/komut') || (name === 'chat_command' && v.command === 'komut')) {
          // Real servers send keep-alives all the time; without them the client rightly times out.
          const beat = setInterval(() => send('keep_alive', { keepAliveId: 78 }), 5000);
          clearInterval(beats); setTimeout(() => { clearInterval(beat); send('kick_disconnect', { reason: text('bitti') }) }, HOLD);
        }
      }
    });
  });
  await new Promise(r => server.listen(port, '127.0.0.1', r));
  const child = spawn(CLIENT, [`127.0.0.1:${port}`, 'Test_Oyuncu'], { env: { ...process.env, JOIN: 'selam;/bekle;/komut' } });
  let out = ''; child.stdout.on('data', d => out += d); child.stderr.on('data', d => out += d);
  setTimeout(() => child.stdin.write('erken mesaj\n!watch\n'), 700);
  const lines = [[2600, '!hit'], [2700, '!use'], [2800, '!throw 36 all'], [2900, '!throw 44'], [3000, '!walk 1 0 0'], [3800, '!walk 0 0 0'], [3900, '!select 3'], [4000, '!drop'],
    // Looking down at the stone floor: digging starts and is let go, then the floor is clicked.
    [4050, '!turn 0 60'], [4100, '!task 0 hold-left'], [4400, '!task 0 hold-right'], [4750, '!task 9999 jump']].map(([t, line]) => setTimeout(() => child.stdin.write(line + '\n'), t));
  child.stdin.on('error', () => { }); child.on('exit', () => lines.forEach(clearTimeout));
  const timer = setTimeout(() => child.kill(), 11000 + HOLD); await new Promise(r => child.on('exit', r)); clearTimeout(timer); server.close();
  const names = got.map(g => g[0]), need = (what, ok) => ok || problems.push('missing ' + what), val = n => got.filter(g => g[0] === n).map(g => g[1]);
  need('settings', val('settings').some(s => s.viewDistance === 2 && s.locale === 'tr_tr')); need('brand', val('custom_payload').length);
  need('keep alive echo', names.includes('keep_alive')); need('position', val('position_look').some(v => v.x === 10.5 && v.z === -3.25 && v.yaw === 90));
  if (id >= 107) need('teleport confirm', val('teleport_confirm').some(v => v.teleportId === 3));
  need('pong', id < 755 ? val('transaction').some(v => v.accepted && v.action === 4) : names.includes('pong'));
  need('resource pack', val('resource_pack_receive').length === (id >= 765 ? 3 : 2)); need('respawn', names.includes('client_command'));
  need('chat', [...val('chat'), ...val('chat_message')].some(v => v.message === 'erken mesaj' || v.message === 'selam'));
  need('command', [...val('chat').map(v => v.message), ...val('chat_command').map(v => '/' + v.command)].includes('/komut'));
  if (id >= 763) need('sign answer', val('update_sign').some(v => v.isFrontText && v.text1 === 'tabela' && v.text4 === ''));
  if (HOLD) need('anti-afk swing', names.includes('arm_animation'));
  // Knocked into the air and sideways, back on the floor, then walked towards -x.
  const places = got.filter(g => g[0] === 'position' || g[0] === 'position_look').map(g => g[1]), last = places.at(-1);
  need('knockback', places.some(v => v.y > 64.3 && v.z > -3.2)); need('landing', last?.y === 64 && last.z > -2.5); need('walking', last?.x < 8.5 && last.x > 5);
  need('hit', id >= 775 ? val('attack').some(v => v.entityId === 50) : val('use_entity').some(v => v.target === 50 && v.mouse === 1));
  need('swing', names.includes('arm_animation')); need('use', names.includes(id < 107 ? 'block_place' : 'use_item'));
  need('throw all', val('window_click').some(v => v.slot === 36 && v.mouseButton === 1 && [4, 'throw'].includes(v.mode))); need('throw one', val('window_click').some(v => v.slot === 44 && v.mouseButton === 0));
  const digs = val('block_dig').map(v => v.status), on = val('block_place').filter(v => (Number(BigInt.asUintN(64, v.location) >> (id < 477 ? 26n : 0n)) & 4095) === 63);
  need('dig start and abort', digs.includes(0) && digs.includes(1)); need('release', digs.includes(5));
  need('swinging while digging', names.filter(n => n === 'arm_animation').length > 5);

  need('clicks on the floor', on.length >= 2 && on.every(v => v.direction === 1 && (id < 107 ? v.cursorY === 16 : id < 315 ? v.cursorY === 16 : v.cursorY === 1)));
  need('close', names.includes('close_window')); need('select', val('held_item_slot').some(v => v.slotId === 3)); need('items shown', /\[36\] 5x/.test(out) && (id < 766 || out.includes('5x Elmasim')));
  if (id >= 768) need('input', (HOLD ? val('player_input').length >= 2 : val('player_input').length === 2) && names.filter(n => n === 'tick_end').length > 60);
  const seen = (name, what) => new RegExp(`Note\\(Note \\{ name: "${name}".*what: ${what}`).test(out);
  need('player noted', seen('Ahmet', 'Here') && seen('Ahmet', 'Died') && seen('Ahmet', 'Left .*by_us: true')); need('own death', seen('', 'OwnDeath\\("Test_Oyuncu dustu"'));
  if (HOLD) need('visit', seen('Mehmet', 'Came \\{ loud: true') && seen('Mehmet', 'Moved') && seen('Mehmet', 'Left .*by_us: false'));
  need('target shown', out.includes('Zombie')); need('map read', !out.includes('kör=true'));
  need('shown chat', out.includes('CHAT sohbet')); need('shown title', out.includes('OVERLAY baslik')); need('kick reason', out.includes('bitti'));
  if (id >= 759) { need('player chat', /CHAT <Ali> imzali/.test(out)); need('disguised chat', /CHAT <Veli> gizli/.test(out)) }
  console.log(`${problems.length ? 'FAIL' : 'ok  '} ${version} (${id})${problems.length ? '\n     ' + [...new Set(problems)].join('\n     ') : ''}`);
  if (problems.length && process.env.VERBOSE) console.log(out, names.join(' '));
  return !problems.length;
}
(async () => { let port = 25700, bad = 0; for (const v of process.argv.length > 2 ? process.argv.slice(2) : Object.keys(VERSIONS)) try { bad += !await check(v, port++) } catch (e) { bad++; console.log('FAIL', v, e.stack) } process.exit(bad ? 1 : 0) })();
