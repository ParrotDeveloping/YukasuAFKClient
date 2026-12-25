// Regenerates assets/mining.bin: how hard each block is to break and which tool helps, for every
// supported protocol. Kept apart from data.bin so that it can be rebuilt on its own.
//
//   node tools/gen_mining.js <cache folder>
//
// Versions up to 26.1 come from PrismarineJS/minecraft-data (downloaded into the cache folder).
// Newer ones are read from an installed game. For each of those the cache folder needs:
//   <version>-mining.json     output of `java -cp <game classpath> tools/GameMining.java <file>`
//   <version>-tags/           data/minecraft/tags/block of the game's jar
const fs = require('fs'), path = require('path'), zlib = require('zlib');
const cache = process.argv[2]; if (!cache) throw Error('cache folder missing');
const { COVERED, DUMPED, Out, snake } = require('./gen_data.js');
const TOOLS = ['', 'pickaxe', 'axe', 'shovel', 'hoe'];
// What has to be in hand for drops, and so for full speed: 0 nothing, 1 any tool of the kind,
// 2 stone, 3 iron, 4 diamond, 5 something we do not model (shears for cobwebs...).
const NEEDS = ['wooden', 'stone', 'iron', 'diamond'], OTHER = 5;
const toolOf = name => { const m = name?.match(/^(\w+)_(pickaxe|axe|shovel|hoe)$/); return m && [m[1].replace('golden', 'wooden').replace('copper', 'stone'), TOOLS.indexOf(m[2])] };

function covered(blocks, items, protocol) {
  const names = Object.fromEntries(items.map(i => [i.id, i.name])), states = [];
  for (const b of blocks) {
    const tools = Object.keys(b.harvestTools ?? {}).map(id => toolOf(names[id])).filter(Boolean), material = b.material ?? '';
    let tool = material.match(/mineable\/(\w+)/)?.[1] ?? { rock: 'pickaxe', wood: 'axe', dirt: 'shovel' }[material]; tool = tool ? TOOLS.indexOf(tool) : tools[0]?.[1] ?? 0;
    const need = !b.harvestTools ? 0 : (NEEDS.findIndex(n => tools.some(t => t[0] === n)) + 1) || OTHER;
    const row = [b.diggable === false || b.hardness == null ? -1 : b.hardness, tool, need].join();
    const min = protocol < 393 ? b.id * 16 : b.minStateId, max = protocol < 393 ? min + 15 : b.maxStateId;
    for (let id = min; id <= max; id++) states[id] = row;
  }
  return states;
}
function dumped(rows, tags) {
  const read = name => JSON.parse(fs.readFileSync(path.join(tags, name + '.json'))).values.flatMap(v => { v = (v.id ?? v).replace('minecraft:', ''); return v[0] === '#' ? read(v.slice(1).replace('minecraft:', '')) : [v] });
  const kinds = TOOLS.map(t => new Set(t ? read('mineable/' + t) : [])), levels = ['stone', 'iron', 'diamond'].map(n => new Set(read(`needs_${n}_tool`)));
  return rows.flatMap(([name, hardness, needs, count]) => {
    const tool = Math.max(kinds.findIndex(k => k.has(name)), 0), level = levels.findIndex(l => l.has(name));
    return Array(count).fill([hardness < 0 ? -1 : hardness, tool, !needs ? 0 : !tool ? OTHER : level + 2 || 1].join());
  });
}
const ATTRIBUTES = ['mining_efficiency', 'block_break_speed'];
function write(states, attributes) {
  // Row 0 is air and everything unknown.
  const kinds = new Map([['0,0,0', 0]]), runs = [];
  for (let i = 0; i < states.length; i++) {
    const row = i ? states[i] ?? '0,0,0' : '0,0,0'; if (!kinds.has(row)) kinds.set(row, kinds.size);
    const id = kinds.get(row); if (runs.at(-1)?.[1] === id) runs.at(-1)[0]++; else runs.push([1, id]);
  }
  const f32 = v => { const b = Buffer.alloc(4); b.writeFloatBE(v); return b }, out = new Out();
  out.list([...kinds.keys()], (o, k) => { const [h, tool, need] = k.split(',').map(Number); for (const x of f32(h)) o.u8(x); o.u8(tool).u8(need) });
  out.list(runs, (o, [n, k]) => o.var(n).var(k));
  ATTRIBUTES.forEach(a => out.int(attributes[a] ?? -1));
  return [Buffer.from(out.b), `${states.length} durum, ${kinds.size} tür`];
}

async function main() {
  const get = async f => { const file = path.join(cache, 'mcdata', f); if (!fs.existsSync(file)) { const r = await fetch('https://raw.githubusercontent.com/PrismarineJS/minecraft-data/master/data/' + f); if (!r.ok) throw Error(r.status + ' ' + f); fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, Buffer.from(await r.arrayBuffer())) } return JSON.parse(fs.readFileSync(file)) };
  const paths = (await get('dataPaths.json')).pc, blobs = [];
  const add = (protocol, name, states, attributes) => { const [raw, note] = write(states, attributes), packed = zlib.deflateSync(raw, { level: 9 }); blobs.push([protocol, packed]); console.log(name.padEnd(8), note, ATTRIBUTES.map(a => attributes[a] ?? -1).join('/'), `${raw.length} -> ${packed.length} bayt`) };
  for (const [protocol, name, v] of COVERED) {
    const p = await get(`${paths[v].protocol}/protocol.json`), key = p.play.toClient.types.packet_entity_update_attributes?.[1].find(f => f.name === 'properties').type[1].type[1].find(f => f.name === 'key')?.type;
    const attributes = key?.[0] === 'mapper' ? Object.fromEntries(Object.entries(key[1].mappings).map(([id, n]) => [snake(n), +id])) : {};
    add(protocol, name, covered(await get(`${paths[v].blocks}/blocks.json`), await get(`${paths[v].items}/items.json`), protocol), attributes);
  }
  for (const [protocol, name] of DUMPED) { const d = JSON.parse(fs.readFileSync(path.join(cache, name + '-mining.json'))); add(protocol, name, dumped(d.states, path.join(cache, name + '-tags')), d.attributes) }
  const table = new Out().list(blobs, (o, [protocol, b]) => o.var(protocol).var(b.length));
  const file = path.join(__dirname, '../assets/mining.bin'); fs.writeFileSync(file, Buffer.concat([Buffer.from(table.b), ...blobs.map(b => b[1])]));
  console.log('mining.bin', fs.statSync(file).size, 'bayt');
}
main();
