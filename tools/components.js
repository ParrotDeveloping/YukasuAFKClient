// Item component layouts for versions minecraft-data does not know yet (26.2 and newer), written
// down from the game's own STREAM_CODEC definitions. When a new version arrives, compare those
// definitions with the previous version's and add the differences here.
//
//   v varint   s string   n NBT   f float   i int   b bool   d double   u UUID   - nothing
//   ?x optional   *x list   (x y) sequence   @x registry id or inline x   # registry id set
//   T item   C component   {0:x 1:y} choice by the value just before it   Name another layout
const NAMED = {
  Sound: '@(s ?f)', Details: '(v v b b b ?Details)', Potion: '(v Details)', Explosion: '(v *i *i b b)', Properties: '*(s s ?s)',
  Blocks: '(?# ?*(s b {1:s 0:(?s ?s)}) ?n *C *(b v n))', Condition: '(v f f)', Variant: 'v',
  Consume: '(v {0:(*Potion f) 1:# 3:Teleport 4:Sound})',
  // `either`: a flag, then the left or the right form.
  Int: '(b {1:i 0:s})', Float: '(b {1:f 0:s})',
};
const COMMON = {
  custom_data: 'n', max_stack_size: 'v', max_damage: 'v', damage: 'v', unbreakable: '-', use_effects: '(b b f)', custom_name: 'n', minimum_attack_charge: 'f', damage_type: 'v', item_name: 'n', item_model: 's', lore: '*n', rarity: 'v',
  enchantments: '*(v v)', stored_enchantments: '*(v v)', can_place_on: '*Blocks', can_break: '*Blocks', attribute_modifiers: '*(v s d v v (v {2:n}))', custom_model_data: '(*f *b *s *i)', tooltip_display: '(b *v)', repair_cost: 'v', creative_slot_lock: '-',
  enchantment_glint_override: 'b', intangible_projectile: 'n', food: '(v f b)', consumable: '(f v Sound b *Consume)', use_remainder: 'T', use_cooldown: '(f ?s)', damage_resistant: '#', tool: '(*(# ?f ?b) f v b)', weapon: '(v f)', attack_range: '(f f f f f f)',
  enchantable: 'v', equippable: '(v Sound ?s ?s ?# b b b b b Sound)', repairable: '#', glider: '-', tooltip_style: 's', death_protection: '*Consume', blocks_attacks: '(f f *(f ?# f f) (f f f) ?# ?Sound ?Sound)', piercing_weapon: '(b b ?Sound ?Sound)',
  kinetic_weapon: '(v v ?Condition ?Condition ?Condition f f ?Sound ?Sound)', additional_trade_cost: 'v', dye: 'v', dyed_color: 'i', map_id: 'v', map_decorations: 'n', map_post_processing: 'v', charged_projectiles: '*T', bundle_contents: '*T',
  potion_contents: '(?v ?i *Potion ?s)', potion_duration_scale: 'f', suspicious_stew_effects: '*(v v)', writable_book_content: '*(s ?s)', written_book_content: '(s ?s s v *(n ?n) b)', trim: '(Material @(s n b))', debug_stick_state: 'n', entity_data: '(v n)', bucket_entity_data: 'n',
  block_entity_data: '(v n)', instrument: 'Instrument', provides_trim_material: 'Material', ominous_bottle_amplifier: 'v', jukebox_playable: '@(Sound n f v)', provides_banner_patterns: '#', recipes: 'n', lodestone_tracker: '(?(s d) b)', firework_explosion: 'Explosion',
  fireworks: '(v *Explosion)', profile: '(b {1:(u s Properties) 0:(?s ?u Properties)} ?s ?s ?s ?b)', note_block_sound: 's', banner_patterns: '*(@(s s) v)', base_color: 'v', container: '*?T', block_state: '*(s s)', bees: '*(v n v v)', lock: 'n', container_loot: 'n', break_sound: 'Sound',
  sulfur_cube_content: 'T', 'painting/variant': '@(v v s ?n ?n)',
};
const VERSIONS = {
  776: { Material: '@(s *(s s) n)', Instrument: '@(Sound f f n)', Teleport: 'f', swing_animation: '(v v)', map_color: 'i', pot_decorations: '*v' },
  777: {
    Material: '@(s n)', Instrument: '@(Sound f f v n)', Teleport: '(f b)', attack_animation: '(v v)', interact_animation: '(v v)', block_transformer: 'v', villager_food: 'v', compostable: 'Int', cooking_fuel: '(Int Float)', brewing_fuel: '(Int Float)', mob_visibility: '(# f)',
    pot_decorations: '(?T ?T ?T ?T)', provides_pottery_pattern: 'v', sign_text_front: '(n n n n ?(n n n n) v b)', sign_text_back: '(n n n n ?(n n n n) v b)', waxed: '-', 'cushion/color': 'v',
  },
};
const SIMPLE = { v: 'varint', s: 'string', n: 'anonymousNbt', f: 'f32', i: 'i32', b: 'bool', d: 'f64', u: 'UUID', '-': 'void', T: 'ItemStackTemplate', C: 'SlotComponent' };

function parse(text) {
  const tokens = text.match(/[A-Za-z]\w*|\d+|[^\s]/g); let at = 0;
  const one = previous => {
    const t = tokens[at++];
    if (t === '?') return ['option', one()];
    if (t === '*') return ['array', { countType: 'varint', type: one() }];
    if (t === '@') return ['registryEntryHolder', { baseName: 'id', otherwise: { name: 'data', type: one() } }];
    if (t === '#') return ['registryEntryHolderSet', {}];
    if (t === '(') { const f = []; while (tokens[at] !== ')') f.push({ name: 'f' + f.length, type: one('f' + (f.length - 1)) }); at++; return ['container', f] }
    if (t === '{') { const fields = {}; while (tokens[at] !== '}') { const v = tokens[at++]; if (tokens[at++] !== ':') throw Error('":" expected in ' + text); fields[v] = one() } at++; return ['switch', { compareTo: previous, fields, default: 'void' }] }
    return SIMPLE[t] ?? t;
  };
  const type = one(); if (at !== tokens.length) throw Error('trailing text in ' + text); return type;
}

// Returns ProtoDef-style types, the same shape minecraft-data uses.
module.exports = (protocol, components) => {
  const own = VERSIONS[protocol]; if (!own) throw Error('no component layouts for protocol ' + protocol);
  const all = { ...COMMON, ...own }, types = {}, fields = {};
  for (const [k, v] of Object.entries(NAMED)) types[k] = parse(v);
  for (const k of ['Material', 'Instrument', 'Teleport']) types[k] = parse(own[k]);
  for (const name of components) {
    // Animal variants are plain registry ids.
    const text = all[name] ?? (/^\w+\/(variant|sound_variant|collar|color|size|pattern|base_color|pattern_color)$/.test(name) ? 'v' : null);
    if (text === null) throw Error('unknown component ' + name); fields[name] = parse(text);
  }
  types.SlotComponent = ['container', [{ name: 'type', type: 'varint' }, { name: 'data', type: ['switch', { compareTo: 'type', fields }] }]];
  return types;
};
