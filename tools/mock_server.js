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
const nbtText = (named, text) => Buffer.concat([Buffer.from([10]), named ? Buffer.from([0, 0]) : Buffer.alloc(0), Buffer.from([8, 0, 4]), Buffer.from('text'), Buffer.from([text.length >> 8, text.length & 255]), Buffer.from(text), Buffer.from([0])]);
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
      case 'UUID': return Buffer.alloc(16, 7);
      case 'string': case 'pstring': { const b = Buffer.from(v ?? ''); return Buffer.concat([varint(b.length), b]) }
      case 'nbt': return v ?? nbtText(true, '');
      case 'anonymousNbt': return v ?? nbtText(false, '');
      case 'optionalNbt': case 'anonOptionalNbt': return Buffer.from([0]);
      case 'restBuffer': return v ?? Buffer.alloc(0);
      case 'buffer': return a.count !== undefined ? v ?? Buffer.alloc(+a.count) : Buffer.concat([this.write(a.countType, (v ?? '').length), v ?? Buffer.alloc(0)]);
      case 'option': return v === undefined ? Buffer.from([0]) : Buffer.concat([Buffer.from([1]), this.write(a, v, ctx)]);
      case 'array': return Buffer.concat([a.countType ? this.write(a.countType, (v ?? []).length) : Buffer.alloc(0), ...(v ?? []).map(x => this.write(a.type, x, ctx))]);
      case 'mapper': { const e = Object.entries(a.mappings).find(([, n]) => n === v); return this.write(a.type, e ? +e[0] : typeof v === 'number' ? v : 0) }
      case 'switch': { let c = [...ctx].reverse()[0]; for (const part of a.compareTo.split('/')) c = part === '..' ? ctx[ctx.indexOf(c) - 1] : c?.[part]; const f = a.fields[String(c)] ?? a.default; return f === undefined ? Buffer.alloc(0) : this.write(f, v, ctx) }
      case 'container': { const o = { ...v }; return Buffer.concat(a.map(f => this.write(f.type, f.anon ? v : o[f.name], [...ctx, o]))) }
      case 'bitfield': return Buffer.alloc(a.reduce((s, f) => s + f.size, 0) / 8);
      case 'bitflags': return this.write(a.type, 0);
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
  const got = [], problems = [];
  const server = net.createServer(sock => {
    let state = 'handshaking', buf = Buffer.alloc(0), compress = false, enc, dec, secret, configs = 0;
    const keys = crypto.generateKeyPairSync('rsa', { modulusLength: 1024 }), token = crypto.randomBytes(4);
    const raw = b => { if (compress) b = b.length >= 64 ? Buffer.concat([varint(b.length), zlib.deflateSync(b)]) : Buffer.concat([varint(0), b]); b = Buffer.concat([varint(b.length), b]); sock.write(enc ? enc.update(b) : b) };
    const send = (name, v) => raw(new Proto(p, state, 'toClient').encode(name, v));
    const maybe = (name, v) => new Proto(p, state, 'toClient').has(name) && send(name, v);
    const success = () => { send('compress', { threshold: 64 }); compress = true; send('success', { uuid: '00000000-0000-0000-0000-000000000000', username: 'Test' }); if (id < 764) { state = 'play'; play() } };
    const config = () => { configs++; send('keep_alive', { keepAliveId: 5 }); send('ping', { id: 9 }); maybe('select_known_packs', { packs: [] }); if (configs === 1) pack(); send('finish_configuration') };
    const pack = () => maybe('add_resource_pack', { url: 'http://x/y', hash: 'h' }) || maybe('resource_pack_send', { url: 'http://x/y', hash: 'h' });
    const play = () => {
      send('login', {}); if (id < 764) pack();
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
      maybe('chunk_batch_finished', { batchSize: 3 }); send('update_health', { health: 0, food: 1, foodSaturation: 0 });
    };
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
        else if (name === 'configuration_acknowledged') { state = 'configuration'; config() }
        else if ((name === 'chat' && v.message === '/komut') || (name === 'chat_command' && v.command === 'komut')) {
          // Real servers send keep-alives all the time; without them the client rightly times out.
          const beat = setInterval(() => send('keep_alive', { keepAliveId: 78 }), 5000);
          setTimeout(() => { clearInterval(beat); send('kick_disconnect', { reason: text('bitti') }) }, HOLD);
        }
      }
    });
  });
  await new Promise(r => server.listen(port, '127.0.0.1', r));
  const child = spawn(CLIENT, [`127.0.0.1:${port}`, 'Test_Oyuncu'], { env: { ...process.env, JOIN: 'selam;/komut' } });
  let out = ''; child.stdout.on('data', d => out += d); child.stderr.on('data', d => out += d);
  setTimeout(() => child.stdin.write('erken mesaj\n'), 700);
  const timer = setTimeout(() => child.kill(), 9000 + HOLD); await new Promise(r => child.on('exit', r)); clearTimeout(timer); server.close();
  const names = got.map(g => g[0]), need = (what, ok) => ok || problems.push('missing ' + what), val = n => got.filter(g => g[0] === n).map(g => g[1]);
  need('settings', val('settings').some(s => s.viewDistance === 2 && s.locale === 'tr_tr')); need('brand', val('custom_payload').length);
  need('keep alive echo', names.includes('keep_alive')); need('position', val('position_look').some(v => v.x === 10.5 && v.z === -3.25 && v.yaw === 90));
  if (id >= 107) need('teleport confirm', val('teleport_confirm').some(v => v.teleportId === 3));
  need('pong', id < 755 ? val('transaction').some(v => v.accepted && v.action === 4) : names.includes('pong'));
  need('resource pack', val('resource_pack_receive').length === (id >= 765 ? 3 : 2)); need('respawn', names.includes('client_command'));
  need('chat', [...val('chat'), ...val('chat_message')].some(v => v.message === 'erken mesaj' || v.message === 'selam'));
  need('command', [...val('chat').map(v => v.message), ...val('chat_command').map(v => '/' + v.command)].includes('/komut'));
  if (HOLD) need('anti-afk swing', names.includes('arm_animation'));
  need('shown chat', out.includes('CHAT sohbet')); need('shown title', out.includes('OVERLAY baslik')); need('kick reason', out.includes('bitti'));
  if (id >= 759) { need('player chat', /CHAT <Ali> imzali/.test(out)); need('disguised chat', /CHAT <Veli> gizli/.test(out)) }
  console.log(`${problems.length ? 'FAIL' : 'ok  '} ${version} (${id})${problems.length ? '\n     ' + [...new Set(problems)].join('\n     ') : ''}`);
  if (problems.length && process.env.VERBOSE) console.log(out, names.join(' '));
  return !problems.length;
}
(async () => { let port = 25700, bad = 0; for (const v of process.argv.length > 2 ? process.argv.slice(2) : Object.keys(VERSIONS)) try { bad += !await check(v, port++) } catch (e) { bad++; console.log('FAIL', v, e.stack) } process.exit(bad ? 1 : 0) })();
