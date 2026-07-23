//! Structured v83 front-end packets: the world list and the character list.
//!
//! Every layout here was read off the server's own writers rather than guessed - see
//! `Cosmic/src/main/java/tools/PacketCreator.java`: `getServerList`, `getCharList`,
//! `addCharEntry` -> `addCharStats` + `addCharLook` + `addCharEquips`. Where a capture
//! disagrees with any reference client, the capture wins.
//!
//! This module is I/O-free: it turns already-decrypted payloads into data the UI can draw.

// ---------------------------------------------------------------------------
// Little-endian reader / writer
// ---------------------------------------------------------------------------

/// Reader over a decrypted payload (the opcode has already been stripped).
///
/// Every accessor is saturating: running off the end yields zeroes instead of panicking, so a
/// short or unexpected packet degrades to empty fields rather than killing the client. Callers
/// that care can check [`Reader::left`] or [`Reader::overran`].
pub struct Reader<'a> {
    b: &'a [u8],
    p: usize,
    overran: bool,
}

impl<'a> Reader<'a> {
    pub fn new(b: &'a [u8]) -> Self {
        Reader { b, p: 0, overran: false }
    }
    pub fn left(&self) -> usize {
        self.b.len().saturating_sub(self.p)
    }
    pub fn pos(&self) -> usize {
        self.p
    }
    /// True if any read ran past the end of the buffer.
    pub fn overran(&self) -> bool {
        self.overran
    }
    fn take(&mut self, n: usize) -> &[u8] {
        let end = self.p.saturating_add(n);
        if end > self.b.len() {
            self.overran = true;
            self.p = self.b.len();
            return &[];
        }
        let s = &self.b[self.p..end];
        self.p = end;
        s
    }
    pub fn skip(&mut self, n: usize) {
        self.take(n);
    }
    pub fn u8(&mut self) -> u8 {
        self.take(1).first().copied().unwrap_or(0)
    }
    pub fn i8(&mut self) -> i8 {
        self.u8() as i8
    }
    pub fn bool(&mut self) -> bool {
        self.u8() != 0
    }
    pub fn u16(&mut self) -> u16 {
        let s = self.take(2);
        if s.len() < 2 {
            return 0;
        }
        u16::from_le_bytes([s[0], s[1]])
    }
    pub fn i16(&mut self) -> i16 {
        self.u16() as i16
    }
    pub fn i32(&mut self) -> i32 {
        let s = self.take(4);
        if s.len() < 4 {
            return 0;
        }
        i32::from_le_bytes([s[0], s[1], s[2], s[3]])
    }
    pub fn i64(&mut self) -> i64 {
        let s = self.take(8);
        if s.len() < 8 {
            return 0;
        }
        let mut a = [0u8; 8];
        a.copy_from_slice(s);
        i64::from_le_bytes(a)
    }
    /// Length-prefixed string (`writeString`: u16 length then bytes).
    pub fn str(&mut self) -> String {
        let n = self.u16() as usize;
        String::from_utf8_lossy(self.take(n)).to_string()
    }
    /// v83 fixed-width 13-byte character name, NUL padded (`writeFixedString`).
    pub fn name13(&mut self) -> String {
        let raw = self.take(13);
        let end = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
        String::from_utf8_lossy(&raw[..end]).to_string()
    }
}

/// Builder for an outgoing payload (the opcode is added by the transport).
#[derive(Default)]
pub struct Writer {
    pub b: Vec<u8>,
}

impl Writer {
    pub fn new() -> Self {
        Writer { b: Vec::new() }
    }
    pub fn u8(&mut self, v: u8) -> &mut Self {
        self.b.push(v);
        self
    }
    pub fn u16(&mut self, v: u16) -> &mut Self {
        self.b.extend_from_slice(&v.to_le_bytes());
        self
    }
    pub fn i32(&mut self, v: i32) -> &mut Self {
        self.b.extend_from_slice(&v.to_le_bytes());
        self
    }
    pub fn str(&mut self, s: &str) -> &mut Self {
        self.u16(s.len() as u16);
        self.b.extend_from_slice(s.as_bytes());
        self
    }
    pub fn zeros(&mut self, n: usize) -> &mut Self {
        self.b.resize(self.b.len() + n, 0);
        self
    }
    pub fn take(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.b)
    }
}

// ---------------------------------------------------------------------------
// World list (SERVERLIST 0x0A)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct Channel {
    /// Display name, which the server builds as "<world>-<n>".
    pub name: String,
    /// Server-side capacity figure; the client shows it as a load bar.
    pub capacity: i32,
    pub world: u8,
    /// 0-based channel index, which is what CHARLIST_REQ expects.
    pub id: u8,
    pub adult: bool,
}

#[derive(Debug, Clone, Default)]
pub struct World {
    pub id: u8,
    pub name: String,
    /// 0 none, 1 event, 2 new, 3 hot - picks the little ribbon on the world button.
    pub flag: u8,
    pub event_msg: String,
    pub channels: Vec<Channel>,
}

/// Parse one SERVERLIST entry. Returns `None` for the end-of-list marker (id 0xFF).
///
/// Layout (`PacketCreator.getServerList`):
///   u8 id | str name | u8 flag | str eventmsg | u8 100 | u8 0 | u8 100 | u8 0 | u8 0
///   u8 channelCount | { str name, i32 capacity, u8 world, u8 channelId, u8 adult } * n | u16 0
pub fn parse_world(body: &[u8]) -> Option<World> {
    let mut r = Reader::new(body);
    let id = r.u8();
    if id == 0xFF {
        return None;
    }
    let name = r.str();
    let flag = r.u8();
    let event_msg = r.str();
    r.skip(5); // rate modifiers and a pad byte, all constant in v83
    let count = r.u8() as usize;
    let mut channels = Vec::with_capacity(count);
    for _ in 0..count {
        if r.left() < 8 {
            break;
        }
        channels.push(Channel {
            name: r.str(),
            capacity: r.i32(),
            world: r.u8(),
            id: r.u8(),
            adult: r.bool(),
        });
    }
    Some(World { id, name, flag, event_msg, channels })
}

// ---------------------------------------------------------------------------
// Character list (CHARLIST 0x0B)
// ---------------------------------------------------------------------------

/// Everything needed to draw a character's paper-doll.
#[derive(Debug, Clone, Default)]
pub struct Look {
    /// 0 male, 1 female.
    pub gender: u8,
    pub skin: u8,
    pub face: i32,
    pub hair: i32,
    /// Visible equips as (slot, itemId). Slot is the positive form of the equip position.
    pub equips: Vec<(u8, i32)>,
    /// Equips hidden underneath a cash item, same encoding.
    pub masked: Vec<(u8, i32)>,
    pub cash_weapon: i32,
    pub pets: [i32; 3],
}

/// Slots that matter for rendering, so the UI does not carry magic numbers around.
pub mod slot {
    pub const CAP: u8 = 1;
    pub const FACE_ACC: u8 = 2;
    pub const EYE_ACC: u8 = 3;
    pub const EARRING: u8 = 4;
    pub const COAT: u8 = 5;
    pub const PANTS: u8 = 6;
    pub const SHOES: u8 = 7;
    pub const GLOVE: u8 = 8;
    pub const CAPE: u8 = 9;
    pub const SHIELD: u8 = 10;
    pub const WEAPON: u8 = 11;
}

impl Look {
    /// Item id in a given slot, if anything is equipped there.
    pub fn equip(&self, s: u8) -> Option<i32> {
        self.equips.iter().find(|(p, _)| *p == s).map(|(_, id)| *id)
    }
}

#[derive(Debug, Clone, Default)]
pub struct CharEntry {
    pub id: i32,
    pub name: String,
    pub look: Look,
    pub level: u8,
    pub job: u16,
    pub str_: u16,
    pub dex: u16,
    pub int_: u16,
    pub luk: u16,
    pub hp: u16,
    pub max_hp: u16,
    pub mp: u16,
    pub max_mp: u16,
    pub ap: u16,
    pub sp: u16,
    pub exp: i32,
    pub fame: i16,
    pub map_id: i32,
    pub spawnpoint: u8,
    /// World/job ranking, only sent for non-GM characters.
    pub rank: Option<Rank>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Rank {
    pub world: i32,
    pub world_move: i32,
    pub job: i32,
    pub job_move: i32,
}

#[derive(Debug, Clone, Default)]
pub struct CharList {
    pub status: u8,
    pub chars: Vec<CharEntry>,
    /// 0 = PIC not set, 1 = PIC set, 2 = PIC disabled on this server.
    pub pic: u8,
    pub slots: i32,
}

/// Evan is the one v83 job whose remaining-SP is a table rather than a single short.
/// (`GameConstants.hasSPTable`: EVAN and EVAN1..EVAN10.)
fn has_sp_table(job: u16) -> bool {
    job == 2001 || (2200..=2218).contains(&job)
}

fn parse_look(r: &mut Reader) -> Look {
    let mut lk = Look { gender: r.u8(), skin: r.u8(), face: r.i32(), ..Default::default() };
    r.u8(); // !mega, always 1 in a char entry
    lk.hair = r.i32();
    // Two 0xFF-terminated (slot, itemId) runs: visible equips, then the ones masked by cash items.
    for list in [0, 1] {
        loop {
            let pos = r.u8();
            if pos == 0xFF || r.left() < 4 {
                break;
            }
            let item = r.i32();
            if list == 0 {
                lk.equips.push((pos, item));
            } else {
                lk.masked.push((pos, item));
            }
        }
    }
    lk.cash_weapon = r.i32();
    for p in lk.pets.iter_mut() {
        *p = r.i32();
    }
    lk
}

/// The stats block (`addCharStats`), shared by the character list and SET_FIELD.
fn parse_char_stats(r: &mut Reader) -> CharEntry {
    let mut c = CharEntry { id: r.i32(), name: r.name13(), ..Default::default() };
    // addCharStats writes gender/skin/face/hair again ahead of the pets; the authoritative copy
    // is the one inside addCharLook below, so read these into the same struct and let it be
    // overwritten - keeping the cursor honest is what matters here.
    c.look.gender = r.u8();
    c.look.skin = r.u8();
    c.look.face = r.i32();
    c.look.hair = r.i32();
    r.skip(24); // three pet unique ids (i64 each)
    c.level = r.u8();
    c.job = r.u16();
    c.str_ = r.u16();
    c.dex = r.u16();
    c.int_ = r.u16();
    c.luk = r.u16();
    c.hp = r.u16();
    c.max_hp = r.u16();
    c.mp = r.u16();
    c.max_mp = r.u16();
    c.ap = r.u16();
    if has_sp_table(c.job) {
        let n = r.u8() as usize;
        r.skip(n * 2); // (index, value) byte pairs
    } else {
        c.sp = r.u16();
    }
    c.exp = r.i32();
    c.fame = r.i16();
    r.skip(4); // gacha exp
    c.map_id = r.i32();
    c.spawnpoint = r.u8();
    r.skip(4);
    c
}

fn parse_char_entry(r: &mut Reader) -> CharEntry {
    let mut c = parse_char_stats(r);
    c.look = parse_look(r);
    r.u8(); // "viewall" pad, always 0 from getCharList

    // GM characters end here; everyone else carries a ranking block.
    if r.u8() != 0 {
        c.rank = Some(Rank { world: r.i32(), world_move: r.i32(), job: r.i32(), job_move: r.i32() });
    }
    c
}

/// Parse a CHARLIST payload.
///
/// Layout (`PacketCreator.getCharList`): u8 status | u8 count | charEntry * count | u8 pic | i32 slots
pub fn parse_charlist(body: &[u8]) -> CharList {
    let mut r = Reader::new(body);
    let status = r.u8();
    let count = r.u8() as usize;
    let mut chars = Vec::with_capacity(count);
    for _ in 0..count {
        if r.left() < 20 {
            break;
        }
        chars.push(parse_char_entry(&mut r));
    }
    let pic = r.u8();
    let slots = r.i32();
    CharList { status, chars, pic, slots }
}

// ---------------------------------------------------------------------------
// Channel migration (SERVER_IP 0x0C)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct Migration {
    pub ip: [u8; 4],
    pub port: u16,
    pub char_id: i32,
}

/// Layout (`PacketCreator.getServerIP`): u16 0 | 4 bytes ip | u16 port | i32 charId
pub fn parse_migration(body: &[u8]) -> Option<Migration> {
    if body.len() < 12 {
        return None;
    }
    let mut r = Reader::new(body);
    r.skip(2);
    let mut ip = [0u8; 4];
    for b in ip.iter_mut() {
        *b = r.u8();
    }
    Some(Migration { ip, port: r.u16(), char_id: r.i32() })
}

impl Migration {
    pub fn addr(&self) -> String {
        format!("{}.{}.{}.{}:{}", self.ip[0], self.ip[1], self.ip[2], self.ip[3], self.port)
    }
}

// ---------------------------------------------------------------------------
// Combat and loot results
// ---------------------------------------------------------------------------

/// SHOW_MONSTER_HP: i32 oid | u8 remaining hp percentage.
pub fn parse_monster_hp(body: &[u8]) -> Option<(i32, u8)> {
    if body.len() < 5 {
        return None;
    }
    let mut r = Reader::new(body);
    Some((r.i32(), r.u8()))
}

/// KILL_MONSTER: i32 oid | u8 animation (0 disappear, 1 fade out).
pub fn parse_kill_monster(body: &[u8]) -> Option<(i32, u8)> {
    if body.len() < 5 {
        return None;
    }
    let mut r = Reader::new(body);
    Some((r.i32(), r.u8()))
}

#[derive(Debug, Clone, Default)]
pub struct Drop {
    pub oid: i32,
    /// True when the drop is mesos rather than an item.
    pub meso: bool,
    /// Item id, or the meso amount when `meso` is set.
    pub item_id: i32,
    pub owner: i32,
    pub x: i16,
    pub y: i16,
    /// Object id of whatever dropped it.
    pub dropper: i32,
}

/// DROP_ITEM_FROM_MAPOBJECT.
///
/// Layout (`PacketCreator.dropItemFromMapObject`): u8 mod | i32 oid | u8 isMeso | i32 itemId |
/// i32 ownerId | u8 dropType | i16 x | i16 y | i32 dropperOid | then, when mod != 2, the
/// origin position and a delay, and further trailing fields this does not need.
pub fn parse_drop(body: &[u8]) -> Option<Drop> {
    let mut r = Reader::new(body);
    let _mod = r.u8();
    let oid = r.i32();
    let meso = r.bool();
    let item_id = r.i32();
    let owner = r.i32();
    let _drop_type = r.u8();
    let (x, y) = (r.i16(), r.i16());
    let dropper = r.i32();
    if r.overran() {
        return None;
    }
    Some(Drop { oid, meso, item_id, owner, x, y, dropper })
}

/// REMOVE_ITEM_FROM_MAP: u8 animation | i32 oid (a picking-up character id may follow).
pub fn parse_remove_item(body: &[u8]) -> Option<i32> {
    if body.len() < 5 {
        return None;
    }
    let mut r = Reader::new(body);
    r.u8();
    Some(r.i32())
}

/// SHOW_STATUS_INFO carries several kinds of gain; only exp matters to the game loop for now.
///
/// Layout (`PacketCreator.getShowExpGain`): u8 kind (3 = exp) | u8 white | i32 gain | ...
pub fn parse_exp_gain(body: &[u8]) -> Option<i32> {
    if body.len() < 6 {
        return None;
    }
    let mut r = Reader::new(body);
    if r.u8() != 3 {
        return None; // fame / mesos / guild points
    }
    r.u8();
    Some(r.i32())
}

// ---------------------------------------------------------------------------
// Stat updates (STAT_CHANGED 0x1F)
// ---------------------------------------------------------------------------

/// Bit values from Cosmic's `client.Stat`.
pub mod stat {
    pub const SKIN: u32 = 0x1;
    pub const FACE: u32 = 0x2;
    pub const HAIR: u32 = 0x4;
    pub const LEVEL: u32 = 0x10;
    pub const JOB: u32 = 0x20;
    pub const STR: u32 = 0x40;
    pub const DEX: u32 = 0x80;
    pub const INT: u32 = 0x100;
    pub const LUK: u32 = 0x200;
    pub const HP: u32 = 0x400;
    pub const MAXHP: u32 = 0x800;
    pub const MP: u32 = 0x1000;
    pub const MAXMP: u32 = 0x2000;
    pub const AVAILABLE_AP: u32 = 0x4000;
    pub const AVAILABLE_SP: u32 = 0x8000;
    pub const EXP: u32 = 0x10000;
    pub const FAME: u32 = 0x20000;
    pub const MESO: u32 = 0x40000;
    pub const GACHA_EXP: u32 = 0x200000;
}

/// One changed stat and its new value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StatChange {
    pub stat: u32,
    pub value: i32,
}

/// Parse STAT_CHANGED.
///
/// Layout (`PacketCreator.updatePlayerStats`): u8 enableActions | u32 mask | then one value per
/// set bit, ASCENDING by bit value. The width depends on the bit, which is the fiddly part:
/// `0x1` is a byte, `0x2`/`0x4` are ints, anything below `0x20` is a byte, below `0xFFFF` a
/// short, `0x20000` a short, and everything else an int.
///
/// Returns the changes in the order they appeared. `AVAILABLE_SP` is skipped for Evan-style
/// jobs, whose SP is a table rather than a short - the same exception the character list has.
pub fn parse_stat_change(body: &[u8], sp_table: bool) -> Vec<StatChange> {
    let mut r = Reader::new(body);
    r.u8(); // enableActions
    let mask = r.i32() as u32;
    let mut out = Vec::new();
    for bit in 0..32u32 {
        let s = 1u32 << bit;
        if mask & s == 0 {
            continue;
        }
        let value = if s == 0x1 {
            r.u8() as i32
        } else if s <= 0x4 {
            r.i32()
        } else if s < 0x20 {
            r.u8() as i32
        } else if s == stat::AVAILABLE_SP && sp_table {
            // A table of (index, value) byte pairs instead of a single short.
            let n = r.u8() as usize;
            r.skip(n * 2);
            continue;
        } else if s < 0xFFFF || s == stat::FAME {
            r.i16() as i32
        } else {
            r.i32()
        };
        if r.overran() {
            break;
        }
        out.push(StatChange { stat: s, value });
    }
    out
}

/// Convenience: the new value of one stat, if this update carried it.
pub fn stat_value(changes: &[StatChange], stat: u32) -> Option<i32> {
    changes.iter().find(|c| c.stat == stat).map(|c| c.value)
}

/// A skill the character knows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkillEntry {
    pub id: i32,
    pub level: i32,
    pub master_level: i32,
}

/// Parse UPDATE_SKILLS.
///
/// Layout (`PacketCreator.updateSkill`): u8 1 | u16 count | then per skill
/// `i32 id | i32 level | i32 masterLevel | i64 expiration` | u8 4
pub fn parse_update_skills(body: &[u8]) -> Vec<SkillEntry> {
    let mut r = Reader::new(body);
    r.u8();
    let count = r.u16() as usize;
    let mut out = Vec::with_capacity(count.min(256));
    for _ in 0..count.min(256) {
        let e = SkillEntry { id: r.i32(), level: r.i32(), master_level: r.i32() };
        r.i64(); // expiration
        if r.overran() {
            break;
        }
        out.push(e);
    }
    out
}

// ---------------------------------------------------------------------------
// Spawn (SET_FIELD 0x7D)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct SetField {
    /// 0-based channel.
    pub channel: i32,
    /// Everything `addCharStats` carries, including the map the server actually put us in.
    pub chr: CharEntry,
}

/// Parse SET_FIELD far enough to learn the channel and the character's stats.
///
/// Layout (`PacketCreator.getCharInfo`): i32 channel | u8 1 | u8 1 | u16 0 | 3 * i32 random |
/// then `addCharacterInfo`, which opens with i64 -1 | u8 0 before the stats block.
///
/// Only the leading fields are decoded - the rest of the packet is the full inventory, skill
/// and quest dump, which the game loop will want later but the map loader does not.
pub fn parse_set_field(body: &[u8]) -> Option<SetField> {
    if body.len() < 80 {
        return None;
    }
    let mut r = Reader::new(body);
    let channel = r.i32();
    r.skip(1 + 1 + 2 + 12); // two flag bytes, a pad short, three random ints
    r.skip(8 + 1); // addCharacterInfo: i64 -1, u8 0
    let chr = parse_char_stats(&mut r);
    (!r.overran()).then_some(SetField { channel, chr })
}

// ---------------------------------------------------------------------------
// Monsters (SPAWN_MONSTER 0xEC, SPAWN_MONSTER_CONTROL 0xEE)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MobSpawn {
    /// Server-side object id; the handle for every later packet about this mob.
    pub oid: i32,
    /// Mob.wz id, e.g. 100100 for a snail.
    pub mob_id: i32,
    pub x: i16,
    pub y: i16,
    pub stance: u8,
    /// Foothold the mob stands on.
    pub fh: i16,
    /// True when the server handed us control of this mob's movement.
    pub controlled: bool,
    /// Control packets flag aggressive mobs with 2 rather than 1.
    pub aggro: bool,
}

/// Parse SPAWN_MONSTER, or SPAWN_MONSTER_CONTROL when `control` is set.
///
/// Layout (`PacketCreator.spawnMonsterInternal`):
///   [u8 aggro - control packets only] i32 oid | u8 (5 = uncontrolled, 1 = controlled) |
///   i32 mobId | 16 bytes of buff state | i16 x | i16 y | u8 stance | i16 originFh | i16 fh |
///   [spawn effect] | u8 team | i32 0
///
/// The buff block is a fixed 16 zero bytes for a plain spawn; a control packet encodes the
/// mob's active stati there instead, which is why only the leading fields are trusted here.
pub fn parse_mob_spawn(body: &[u8], control: bool) -> Option<MobSpawn> {
    let mut r = Reader::new(body);
    let aggro = if control { r.u8() == 2 } else { false };
    let oid = r.i32();
    let controlled = r.u8() == 1;
    let mob_id = r.i32();
    r.skip(16); // buff state
    let (x, y) = (r.i16(), r.i16());
    let stance = r.u8();
    r.skip(2); // origin foothold, always 0 in v83
    let fh = r.i16();
    if r.overran() || mob_id <= 0 {
        return None;
    }
    Some(MobSpawn { oid, mob_id, x, y, stance, fh, controlled, aggro })
}

// ---------------------------------------------------------------------------
// Inventory
// ---------------------------------------------------------------------------

/// Which bag an item lives in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bag {
    /// Worn equipment.
    Equipped,
    /// Worn cash equipment (the cosmetic layer over `Equipped`).
    EquippedCash,
    Equip,
    Use,
    Setup,
    Etc,
    Cash,
}

#[derive(Debug, Clone)]
pub struct Item {
    pub bag: Bag,
    /// Slot within the bag. Worn items use the positive form of the equip position.
    pub slot: i16,
    pub item_id: i32,
    /// Stack size. Always 1 for equipment.
    pub quantity: u16,
    pub cash: bool,
    pub owner: String,
}

/// Cash-item classification, mirroring Cosmic's `ItemInformationProvider.isCash`: `5xxxxxx` is
/// always cash, anything outside `1xxxxxx` never is, and an equip is cash only when its WZ node
/// says so - hence the set, which the `wzcash` tool extracts from Character.wz.
///
/// NOTE this is NOT needed to parse an inventory: the server writes the cash flag into every
/// item, so the packet is self-describing. This is here for item metadata elsewhere (tooltips,
/// rendering rules), not for framing.
pub fn is_cash(item_id: i32, cash_equips: &[i32]) -> bool {
    match item_id / 1_000_000 {
        5 => true,
        1 => cash_equips.binary_search(&item_id).is_ok(),
        _ => false,
    }
}

/// `ItemConstants.isRechargeable`: throwing stars and bullets carry 8 extra bytes.
fn is_rechargeable(item_id: i32) -> bool {
    matches!(item_id / 10_000, 207 | 233)
}

/// Read one item. `equip_slot` selects the slot width, which the section decides: worn and
/// equipment bags use a short, consumable bags use a byte.
///
/// The cash flag comes from the packet itself, so no item metadata is needed to walk this.
/// Returns `None` at a zero slot, which is how every section terminates.
fn parse_item(r: &mut Reader, bag: Bag, equip_slot: bool) -> Option<Item> {
    let slot = if equip_slot { r.i16() } else { r.u8() as i16 };
    if slot == 0 || r.overran() {
        return None;
    }
    let item_type = r.u8();
    let item_id = r.i32();
    let cash = r.bool();
    if cash {
        r.i64(); // cash id
    }
    r.i64(); // expiration

    // itemType 3 is a pet, which carries its own fixed block and nothing else.
    if item_type == 3 {
        r.skip(13); // name
        r.u8(); // level
        r.u16(); // tameness
        r.u8(); // fullness
        r.i64(); // expiration
        r.u16(); // attribute
        r.u16(); // skill
        r.i32(); // remaining life
        r.u16(); // attribute
        return Some(Item { bag, slot, item_id, quantity: 1, cash, owner: String::new() });
    }

    if item_type == 1 {
        // Equipment: upgrade slots, level, fifteen stat shorts, owner, flags.
        r.u8();
        r.u8();
        for _ in 0..15 {
            r.i16();
        }
        let owner = r.str();
        r.u16(); // flags
        if cash {
            r.skip(10);
        } else {
            r.u8();
            r.u8(); // item level
            r.i32(); // item exp
            r.i32(); // vicious
            r.i64();
        }
        r.i64(); // time
        r.i32(); // -1
        if r.overran() {
            return None;
        }
        return Some(Item { bag, slot, item_id, quantity: 1, cash, owner });
    }

    // Bundle.
    let quantity = r.u16();
    let owner = r.str();
    r.u16(); // flags
    if is_rechargeable(item_id) {
        r.skip(8);
    }
    if r.overran() {
        return None;
    }
    Some(Item { bag, slot, item_id, quantity, cash, owner })
}

/// Parse the inventory block of SET_FIELD, leaving the reader on the skill section.
///
/// Layout (`PacketCreator.addInventoryInfo`): five u8 slot limits | i64 time | worn equips |
/// worn cash equips | the equipment bag | then the use, setup, etc and cash bags. Each section
/// ends at a zero slot; the equipment bag's terminator is four bytes rather than two.
///
/// The cash bag has no terminator of its own - it runs into the skill section, whose leading
/// zero byte reads as the terminating slot. That is intentional in the original format, and it
/// is why this returns with the reader positioned exactly on the skill count. That adjacency is
/// also the parser's own check: one byte of drift here turns the skill list into nonsense.
pub fn parse_inventory(r: &mut Reader) -> Vec<Item> {
    let mut out = Vec::new();
    r.skip(5); // slot limits
    r.i64(); // time

    for (bag, wide) in [
        (Bag::Equipped, true),
        (Bag::EquippedCash, true),
        (Bag::Equip, true),
        (Bag::Use, false),
        (Bag::Setup, false),
        (Bag::Etc, false),
        (Bag::Cash, false),
    ] {
        loop {
            match parse_item(r, bag, wide) {
                Some(it) => out.push(it),
                None => break,
            }
            if r.overran() || out.len() > 4096 {
                return out;
            }
        }
        // The equipment bag pads its terminator out to four bytes.
        if bag == Bag::Equip {
            r.skip(2);
        }
        if r.overran() {
            break;
        }
    }
    out
}

/// Fourth-job skills carry an extra master-level field inside SET_FIELD's skill list.
///
/// Mirrors Cosmic's `Skill.isFourthJob`: the job is the skill id without its last four digits,
/// and a job ending in 2 is fourth job - with Evan (2212) excluded and a handful of Aran
/// skills forced true.
fn is_fourth_job(skill_id: i32) -> bool {
    let job = skill_id / 10_000;
    if job == 2212 {
        return false;
    }
    if matches!(skill_id, 22170001 | 22171003 | 22171004 | 22181002 | 22181003) {
        return true;
    }
    job % 10 == 2
}

/// Everything SET_FIELD says about the character: stats, what they carry, and what they know.
#[derive(Debug, Clone, Default)]
pub struct CharSheet {
    pub chr: CharEntry,
    pub meso: i32,
    pub items: Vec<Item>,
    pub skills: Vec<SkillEntry>,
}

/// Parse SET_FIELD in full.
///
/// This goes further than [`parse_set_field`], which stops at the stats because that is all the
/// map loader needs.
pub fn parse_char_sheet(body: &[u8]) -> Option<CharSheet> {
    if body.len() < 80 {
        return None;
    }
    let mut r = Reader::new(body);
    r.i32(); // channel
    r.skip(1 + 1 + 2 + 12);
    r.skip(8 + 1); // addCharacterInfo preamble
    let chr = parse_char_stats(&mut r);
    r.u8(); // buddy list capacity
    if r.bool() {
        r.str(); // linked name
    }
    let meso = r.i32();
    let items = parse_inventory(&mut r);
    // The skill section's leading zero byte was consumed as the cash bag's terminator.
    let count = r.u16() as usize;
    let mut skills = Vec::new();
    for _ in 0..count.min(512) {
        // NOTE the layout differs from UPDATE_SKILLS: here the expiration comes before the
        // master level, and the master level is only present for fourth-job skills.
        let id = r.i32();
        let level = r.i32();
        r.i64(); // expiration
        let master_level = if is_fourth_job(id) { r.i32() } else { 0 };
        if r.overran() {
            break;
        }
        skills.push(SkillEntry { id, level, master_level });
    }
    Some(CharSheet { chr, meso, items, skills })
}

// ---------------------------------------------------------------------------
// Other players (SPAWN_PLAYER 0xA0, REMOVE_PLAYER_FROM_MAP 0xA1)
// ---------------------------------------------------------------------------

/// Another player standing in the same map.
#[derive(Debug, Clone, Default)]
pub struct PlayerSpawn {
    pub char_id: i32,
    pub level: u8,
    pub name: String,
    pub guild: String,
    pub job: u16,
    pub look: Look,
    pub x: i16,
    pub y: i16,
    pub stance: u8,
}

/// Skip the foreign-buff block that sits between the guild info and the job id.
///
/// It is variable-length, but decodably so (`PacketCreator.writeForeignBuffs`):
/// `i32 0 | i16 0 | u8 0xFC | u8 1 | i32 morphFlag | i32 maskHigh |` then an optional value -
/// a short when morphed, a byte when COMBO is up - then `i32 maskLow | i32 energy | i16 0 |
/// 4 bytes`.
///
/// The optional value is knowable in advance because every buff this block can carry
/// (DARKSIGHT, SOULARROW, COMBO, SHADOWPARTNER) lives in the HIGH half of the mask, which has
/// already been read by that point. COMBO is bit 53, so `maskHigh & 0x20_0000`.
fn skip_foreign_buffs(r: &mut Reader) {
    r.i32();
    r.i16();
    r.u8();
    r.u8();
    let morph = r.i32() == 2;
    let mask_high = r.i32() as u32;
    if morph {
        r.i16();
    } else if mask_high & 0x0020_0000 != 0 {
        r.u8();
    }
    r.i32(); // mask low
    r.i32(); // energy
    r.i16();
    r.skip(4);
    // The block continues with a long fixed tail of per-buff slots: dash, speed infusion,
    // homing beacon, zombify and a monster-riding pair, most of them padding. All of it is
    // fixed width, so it is simply consumed. The repeated random int the server writes into
    // several of these slots is what makes this tail obvious in a hex dump.
    r.i32(); // dash
    r.skip(11);
    r.i16();
    r.skip(9);
    r.i32(); // dash again
    r.i16();
    r.u8();
    r.i64(); // mount item + skill, or zero
    r.i32(); // magic
    r.skip(8);
    r.i32(); // magic
    r.u8();
    r.i32(); // magic
    r.i16();
    r.skip(9);
    r.i32(); // magic
    r.i32();
    r.skip(9);
    r.i32(); // magic
    r.i16();
    r.i16();
}

/// Parse SPAWN_PLAYER.
///
/// Layout (`PacketCreator.spawnPlayerMapObject`): i32 charId | u8 level | str name |
/// str guild | 6 bytes of guild emblem | foreign buffs | u16 job | char look |
/// i32 chocolate count | i32 itemEffect | i32 chair | i16 x | i16 y | u8 stance | ...
pub fn parse_player_spawn(body: &[u8]) -> Option<PlayerSpawn> {
    let mut r = Reader::new(body);
    let char_id = r.i32();
    let level = r.u8();
    let name = r.str();
    let guild = r.str();
    r.skip(6); // guild emblem
    skip_foreign_buffs(&mut r);
    let job = r.u16();
    let look = parse_look(&mut r);
    r.i32(); // heart-shaped chocolate count
    r.i32(); // item effect
    r.i32(); // chair
    let (x, y) = (r.i16(), r.i16());
    let stance = r.u8();
    if r.overran() || name.is_empty() {
        return None;
    }
    Some(PlayerSpawn { char_id, level, name, guild, job, look, x, y, stance })
}

/// REMOVE_PLAYER_FROM_MAP: i32 charId.
pub fn parse_player_remove(body: &[u8]) -> Option<i32> {
    if body.len() < 4 {
        return None;
    }
    Some(Reader::new(body).i32())
}

/// MOVE_PLAYER (server broadcast): i32 charId, then the mover's movement fragments.
///
/// Only the destination matters to a viewer, and an absolute fragment (command 0, 5 or 17)
/// carries it; relative fragments only update the stance. Returns the last absolute position
/// in the sequence, plus the final stance.
pub fn parse_player_move(body: &[u8]) -> Option<(i32, Option<(i16, i16)>, u8)> {
    let mut r = Reader::new(body);
    let char_id = r.i32();
    r.skip(9); // the same nine bytes the client sends ahead of the fragments
    let count = r.u8();
    if count == 0 || count > 32 {
        return None;
    }
    let (mut pos, mut stance) = (None, 0u8);
    for _ in 0..count {
        let cmd = r.u8();
        match cmd {
            0 | 5 | 17 => {
                let (x, y) = (r.i16(), r.i16());
                r.skip(6); // wobble and foothold
                stance = r.u8();
                r.i16(); // duration
                pos = Some((x, y));
            }
            1 | 2 | 6 | 12 | 13 | 16 | 18 | 19 | 20 | 22 => {
                r.skip(4);
                stance = r.u8();
                r.i16();
            }
            3 | 4 | 7 | 8 | 9 | 11 => {
                r.skip(8);
                stance = r.u8();
            }
            14 => r.skip(9),
            10 => {
                r.u8();
            }
            _ => break, // unknown command: the rest cannot be trusted
        }
        if r.overran() {
            break;
        }
    }
    Some((char_id, pos, stance))
}

// ---------------------------------------------------------------------------
// Requests the front-end sends
// ---------------------------------------------------------------------------

pub mod op {
    // client -> server
    pub const LOGIN_PASSWORD: u16 = 0x01;
    pub const CHARLIST_REQ: u16 = 0x05;
    /// Answer to LOGIN_STATUS 23: a freshly registered account has not accepted the terms yet.
    /// Payload is a single `1`; anything else makes the server hang up.
    pub const ACCEPT_TOS: u16 = 0x07;
    pub const SERVERLIST_REQ: u16 = 0x0B;
    pub const SERVERSTATUS_REQ: u16 = 0x06;
    pub const CREATE_CHAR: u16 = 0x16;
    pub const DELETE_CHAR: u16 = 0x17;
    pub const CHAR_SELECT: u16 = 0x13;
    pub const PLAYER_LOGGEDIN: u16 = 0x14;
    pub const MOVE_PLAYER: u16 = 0x29;
    pub const CLOSE_RANGE_ATTACK: u16 = 0x2C;
    pub const ITEM_PICKUP: u16 = 0xCA;
    pub const MOVE_LIFE: u16 = 0xBC;
    /// Sent once the client has finished loading the map it was warped into. The server only
    /// hands out monster control in response to this, so without it every monster stays
    /// ownerless and MOVE_LIFE is silently ignored.
    pub const PLAYER_MAP_TRANSFER: u16 = 0xCF;
    /// Reply to the server's PING. Cosmic runs a 30 second all-idle timeout, so a client that
    /// never sends this gets dropped and leaves the account stuck as "already logged in".
    pub const PONG: u16 = 0x18;
    // server -> client
    pub const LOGIN_STATUS: u16 = 0x00;
    pub const SERVERLIST: u16 = 0x0A;
    pub const CHARLIST: u16 = 0x0B;
    pub const ADD_NEW_CHAR_ENTRY: u16 = 0x0E;
    pub const DELETE_CHAR_RESPONSE: u16 = 0x0F;
    pub const SERVER_IP: u16 = 0x0C;
    pub const PING: u16 = 0x11;
    pub const SET_FIELD: u16 = 0x7D;
    pub const SPAWN_MONSTER: u16 = 0xEC;
    pub const SPAWN_MONSTER_CONTROL: u16 = 0xEE;
    pub const KILL_MONSTER: u16 = 0xED;
    pub const MOVE_MONSTER: u16 = 0xEF;
    pub const MOVE_MONSTER_RESPONSE: u16 = 0xF0;
    pub const DAMAGE_MONSTER: u16 = 0xF6;
    pub const SHOW_MONSTER_HP: u16 = 0xFA;
    pub const SPAWN_PLAYER: u16 = 0xA0;
    pub const REMOVE_PLAYER: u16 = 0xA1;
    pub const MOVE_PLAYER_BROADCAST: u16 = 0xB9;
    pub const DROP_ITEM: u16 = 0x10C;
    pub const REMOVE_ITEM: u16 = 0x10D;
    pub const STAT_CHANGED: u16 = 0x1F;
    pub const SHOW_STATUS_INFO: u16 = 0x27;
    pub const UPDATE_SKILLS: u16 = 0x24;
}

/// LOGIN_PASSWORD: str user | str pass | 6 pad | 4 hwid
pub fn req_login(user: &str, pass: &str) -> Vec<u8> {
    let mut w = Writer::new();
    w.str(user).str(pass).zeros(6).zeros(4);
    w.take()
}

/// CHARLIST_REQ: u8 0 | u8 world | u8 channel  (channel is 0-based)
pub fn req_charlist(world: u8, channel: u8) -> Vec<u8> {
    let mut w = Writer::new();
    w.u8(0).u8(world).u8(channel);
    w.take()
}

/// MOVE_PLAYER: one absolute-movement fragment describing where we now are.
///
/// Layout (`AbstractMovementPacketHandler.updatePosition`, reached after the handler's
/// `p.skip(9)`): 9 bytes the server ignores | u8 commandCount | then per command
/// `u8 command`, and for an absolute move (command 0) `i16 x | i16 y | i16 vx | i16 vy |
/// i16 fh | u8 stance | i16 durationMs`.
///
/// The server only reads position and stance out of this and re-broadcasts the raw bytes to
/// everyone else in the map, so the fragment has to be shaped exactly right even though most
/// of it is passed straight through.
///
/// `stance` is the client's animation state doubled, plus 1 when facing left - the same
/// encoding mobs use.
pub fn req_move_player(x: i16, y: i16, vx: i16, vy: i16, fh: i16, stance: u8, duration: u16) -> Vec<u8> {
    let mut w = Writer::new();
    w.zeros(9);
    w.u8(1); // one command
    w.u8(0); // absolute move
    w.u16(x as u16).u16(y as u16);
    w.u16(vx as u16).u16(vy as u16);
    w.u16(fh as u16);
    w.u8(stance);
    w.u16(duration);
    // v83 clients append a fixed trailer the server never reads; keeping it means the bytes
    // broadcast to other players are the shape they expect.
    w.zeros(18);
    w.take()
}

/// One target of a melee attack: which monster, where it is, and the damage dealt to it.
#[derive(Debug, Clone, Copy)]
pub struct AttackTarget {
    pub oid: i32,
    pub x: i16,
    pub y: i16,
    pub damage: i32,
}

/// CLOSE_RANGE_ATTACK: a plain melee swing (no skill, not ranged, not magic).
///
/// Layout (`AbstractDealDamageHandler.parseDamage`):
///   u8 - | u8 (numAttacked << 4 | numDamage) | i32 skill | 8 skipped | u8 display |
///   u8 direction | u8 stance | u8 - | u8 speed | 4 skipped |
///   per target: i32 oid | 4 skipped | i16 curX | i16 curY | i16 nextX | i16 nextY |
///               i16 delay | i32 damage * numDamage | 4 skipped
///   then i16 attackDelay
///
/// The server recomputes the damage cap itself and clamps whatever we claim, so this cannot be
/// used to inflate damage - it just has to be shaped correctly.
pub fn req_close_range_attack(targets: &[AttackTarget], stance: u8, speed: u8, delay: u16) -> Vec<u8> {
    let mut w = Writer::new();
    let n = targets.len().min(15) as u8;
    w.u8(0);
    w.u8((n << 4) | 1); // one damage line per target
    w.i32(0); // skill 0 = a regular attack
    w.zeros(8);
    w.u8(0); // display
    w.u8(0); // direction
    w.u8(stance);
    w.u8(0);
    w.u8(speed);
    w.zeros(4);
    for t in targets.iter().take(15) {
        w.i32(t.oid);
        w.zeros(4);
        w.u16(t.x as u16).u16(t.y as u16); // current position
        w.u16(t.x as u16).u16(t.y as u16); // next position
        w.u16(delay);
        w.i32(t.damage);
        w.zeros(4);
    }
    w.u16(delay); // attack delay
    w.take()
}

/// ITEM_PICKUP: pick a drop up off the floor.
pub fn req_pickup(x: i16, y: i16, oid: i32) -> Vec<u8> {
    let mut w = Writer::new();
    w.zeros(4); // timestamp, unread
    w.u8(0);
    w.u16(x as u16).u16(y as u16);
    w.i32(oid);
    w.take()
}

/// MOVE_LIFE: move a monster we have been given control of.
///
/// In v83 the server does not run monster AI - it hands each monster to a nearby client via
/// SPAWN_MONSTER_CONTROL, and that client decides where it walks and reports back. This is why
/// monsters stand still until a client takes responsibility for them.
///
/// Layout (`MoveLifeHandler`): i32 oid | i16 moveId | u8 pNibbles | i8 activity | u8 skillId |
/// u8 skillLevel | i16 option | 8 skipped | u8 - | i32 - | i16 startX | i16 startY | then the
/// same movement fragments a player sends.
pub fn req_move_life(
    oid: i32,
    move_id: u16,
    from: (i16, i16),
    to: (i16, i16),
    vx: i16,
    fh: i16,
    stance: u8,
    duration: u16,
) -> Vec<u8> {
    let mut w = Writer::new();
    w.i32(oid);
    w.u16(move_id);
    w.u8(0); // pNibbles
    w.u8(0xFF); // activity -1: no skill this move
    w.u8(0); // skill id
    w.u8(0); // skill level
    w.u16(0); // option
    w.zeros(8);
    w.u8(0);
    w.i32(0);
    w.u16(from.0 as u16).u16(from.1 as u16);
    // movement fragments
    w.u8(1); // one command
    w.u8(0); // absolute move
    w.u16(to.0 as u16).u16(to.1 as u16);
    w.u16(vx as u16).u16(0);
    w.u16(fh as u16);
    w.u8(stance);
    w.u16(duration);
    w.take()
}

/// CREATE_CHAR: make a new character.
///
/// Layout (`CreateCharHandler`): str name | i32 job | i32 face | i32 hair | i32 hairColor |
/// i32 skinColor | i32 top | i32 bottom | i32 shoes | i32 weapon | u8 gender
///
/// `job` here is the creation category (0 = Beginner/adventurer), not a job id. The server
/// validates every id against what a new character is allowed to pick, so these have to be
/// real starter options.
#[allow(clippy::too_many_arguments)]
pub fn req_create_char(
    name: &str,
    job: i32,
    face: i32,
    hair: i32,
    hair_color: i32,
    skin: i32,
    top: i32,
    bottom: i32,
    shoes: i32,
    weapon: i32,
    gender: u8,
) -> Vec<u8> {
    let mut w = Writer::new();
    w.str(name)
        .i32(job)
        .i32(face)
        .i32(hair)
        .i32(hair_color)
        .i32(skin)
        .i32(top)
        .i32(bottom)
        .i32(shoes)
        .i32(weapon)
        .u8(gender);
    w.take()
}

/// DELETE_CHAR: `i32 birthday (the PIC check, 0 when disabled) | i32 charId`.
pub fn req_delete_char(char_id: i32) -> Vec<u8> {
    let mut w = Writer::new();
    w.i32(0).i32(char_id);
    w.take()
}

/// CHAR_SELECT: i32 charId | str macs | str hostString
///
/// The server validates `hostString` against `[0-9A-F]{12}_[0-9A-F]{8}` and drops the
/// connection if it does not match, so the shape matters even though the value does not.
pub fn req_char_select(char_id: i32) -> Vec<u8> {
    let mut w = Writer::new();
    w.i32(char_id).str("00-00-00-00-00-00").str("000000000000_00000000");
    w.take()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// End-of-list marker must be recognised, not parsed as a world.
    #[test]
    fn worldlist_end_marker() {
        assert!(parse_world(&[0xFF]).is_none());
    }

    /// A world with two channels, byte-for-byte as `getServerList` writes it.
    #[test]
    fn worldlist_roundtrip() {
        let mut b = Vec::new();
        b.push(0u8); // id
        b.extend_from_slice(&6u16.to_le_bytes());
        b.extend_from_slice(b"Scania");
        b.push(2); // flag
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(b"hi");
        b.extend_from_slice(&[100, 0, 100, 0, 0]);
        b.push(2); // channel count
        for i in 0..2u8 {
            let n = format!("Scania-{}", i + 1);
            b.extend_from_slice(&(n.len() as u16).to_le_bytes());
            b.extend_from_slice(n.as_bytes());
            b.extend_from_slice(&300i32.to_le_bytes());
            b.push(1);
            b.push(i);
            b.push(0);
        }
        b.extend_from_slice(&0u16.to_le_bytes());

        let w = parse_world(&b).expect("world parsed");
        assert_eq!(w.name, "Scania");
        assert_eq!(w.flag, 2);
        assert_eq!(w.event_msg, "hi");
        assert_eq!(w.channels.len(), 2);
        assert_eq!(w.channels[1].name, "Scania-2");
        assert_eq!(w.channels[1].id, 1);
        assert_eq!(w.channels[0].capacity, 300);
    }

    /// A real SPAWN_MONSTER payload captured off the live server (a snail in map 680010000).
    #[test]
    fn mob_spawn_matches_a_real_packet() {
        let mut b: Vec<u8> = Vec::new();
        b.extend_from_slice(&1_000_000_002i32.to_le_bytes()); // oid
        b.push(5); // no controller
        b.extend_from_slice(&100_101i32.to_le_bytes()); // mob id
        b.extend_from_slice(&[0u8; 16]); // buff state
        b.extend_from_slice(&(1200i16).to_le_bytes());
        b.extend_from_slice(&(-84i16).to_le_bytes());
        b.push(2); // stance
        b.extend_from_slice(&0i16.to_le_bytes()); // origin fh
        b.extend_from_slice(&(7i16).to_le_bytes()); // fh
        b.push(0xFF); // spawn effect (-1)
        b.push(0); // team
        b.extend_from_slice(&0i32.to_le_bytes());
        assert_eq!(b.len(), 40, "must match the 40-byte payload seen on the wire");

        let m = parse_mob_spawn(&b, false).expect("spawn parsed");
        assert_eq!(m.oid, 1_000_000_002);
        assert_eq!(m.mob_id, 100_101);
        assert_eq!((m.x, m.y), (1200, -84));
        assert_eq!(m.fh, 7);
        assert!(!m.controlled);

        // The control variant is the same payload behind one leading flag byte.
        let mut c = vec![2u8];
        c.extend_from_slice(&b);
        let m2 = parse_mob_spawn(&c, true).expect("control spawn parsed");
        assert!(m2.aggro);
        assert_eq!(m2.mob_id, m.mob_id);
        assert_eq!((m2.x, m2.y), (m.x, m.y));
    }

    /// The STAT_CHANGED payload seen live when exp was gained: mask 0x10000 (EXP), i32 value.
    #[test]
    fn stat_change_matches_a_real_packet() {
        let body = [0x00, 0x00, 0x00, 0x01, 0x00, 0x1c, 0x30, 0x0a, 0x00];
        let c = parse_stat_change(&body, false);
        assert_eq!(c.len(), 1, "one stat in the mask");
        assert_eq!(c[0].stat, stat::EXP);
        assert_eq!(c[0].value, 0x000a_301c);
        assert_eq!(stat_value(&c, stat::EXP), Some(667_676));
        assert_eq!(stat_value(&c, stat::LEVEL), None);
    }

    /// Widths differ per stat, so a level-up carries a byte where exp carries an int.
    #[test]
    fn stat_change_widths() {
        // LEVEL (0x10, byte) + EXP (0x10000, int), ascending by bit value.
        let mut b = vec![1u8];
        b.extend_from_slice(&(stat::LEVEL | stat::EXP).to_le_bytes());
        b.push(71);
        b.extend_from_slice(&12345i32.to_le_bytes());
        let c = parse_stat_change(&b, false);
        assert_eq!(stat_value(&c, stat::LEVEL), Some(71));
        assert_eq!(stat_value(&c, stat::EXP), Some(12345));
    }

    /// The UPDATE_SKILLS payload seen live on spawn.
    #[test]
    fn update_skills_matches_a_real_packet() {
        let body = [
            0x01, 0x01, 0x00, 0x0c, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x14, 0x00, 0x00,
            0x00, 0x00, 0x80, 0x05, 0xbb, 0x46, 0xe6, 0x17, 0x02, 0x04,
        ];
        let sk = parse_update_skills(&body);
        assert_eq!(sk.len(), 1);
        assert_eq!(sk[0].id, 12);
        assert_eq!(sk[0].level, 0);
        assert_eq!(sk[0].master_level, 20);
    }

    /// A short packet must degrade to empty fields, never panic.
    #[test]
    fn truncated_is_safe() {
        let r = parse_charlist(&[0, 3, 1, 2, 3]);
        assert_eq!(r.status, 0);
        assert!(r.chars.is_empty());
        assert!(parse_world(&[0, 9, 0]).is_some());
        assert!(parse_migration(&[0, 0, 1]).is_none());
        assert!(parse_mob_spawn(&[1, 2, 3], false).is_none());
    }
}
