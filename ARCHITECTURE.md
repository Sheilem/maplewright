# Architecture

How Maplewright is put together, and why. This is the document to read before making a non-trivial
change.

## Principles

1. **One core, two targets.** All game logic lives in a platform-free crate (`client`) that knows
   nothing about windows, canvases, or sockets. A thin native binary and a thin WebAssembly shell
   each drive it. If a feature needs a `#[cfg]` on the platform, it belongs in a shell, not the core.

2. **Measure, don't guess.** Every number that describes the original - a physics constant, a UI
   coordinate, a packet field offset - is recovered from ground truth (the WZ, captured packets, the
   client's own draw list, a reference server's serializers) rather than tuned by eye. When a
   measurement contradicts a guess, the measurement is right.

3. **The runtime carries no WZ.** WZ parsing and asset decoding are an *offline* concern. The
   shipped client consumes baked, GPU-ready data. This keeps the hot path small and the browser
   payload sane.

4. **Draw order is meaning.** 2D MapleStory is painter's-algorithm. The renderer never sorts
   sprites; it draws them in the order given. A great deal follows from taking this seriously.

## The data path

```
   WZ files (yours)
        |
        v
  crates/wz  ----------------------------------------------------------.
   reader: AES + checksum + directory tree + canvas decode              |
   tools:  wzmap (bake a map)   wzui (extract UI sprites)               |
           wzlayout (recover UI coordinates)  wzanim (dump animations)  |
        |                                                               |
        v                                                               |
  baked map (foreground PNG + footholds + background manifest),         |
  UI sprites + layout files, character/mob sprites                      |
        |                                                               |
        v                                                               v
  crates/client  <----  crates/physics            crates/net  <-->  wsproxy  <-->  v83 server
   game core:            movement + footholds       protocol:                        (TCP)
   world, entities,      from ground truth          crypto + typed packets
   UI screens
        |
        +---------------------------.
        v                           v
   native window (minifb today)   crates/web (WASM) -> canvas
        \                         /
         `----> crates/render (wgpu): the GPU path both are moving onto
```

## Crate by crate

### `wz` - the archive reader and offline tools

Reads the v83 WZ format end to end: the `PKG1` header and version brute-force, the AES-256 keystream
(GMS region key, trimmed UserKey) plus the rolling XOR mask for strings, the directory tree, the
property tree, and canvas decoding for every format the game uses (raw, zlib, and the block-encrypted
variants; 4444/8888/565 and the 16x16-block form) into RGBA.

On top of the reader sit the offline tools, each a small binary:

- **`wzmap`** - composites a full map to a foreground PNG plus a foothold file and a background
  manifest, ready for the client. Handles tiles, layered objects, and the parallax background types.
- **`wzui`** - extracts UI sprites (login/world/character-select widgets, cursor, etc.) with their
  origins, animation delays, and blend flags.
- **`wzlayout`** - recovers UI *coordinates* by matching a `d3dhook` capture against the WZ (see
  below).
- **`wzanim`** - enumerates every animation in a WZ image (frame count, per-frame delay, origin
  drift, alpha keyframes, additive blend) so a screen can be reproduced faithfully instead of
  approximated.

Key facts the reader encodes so they never have to be rediscovered:

- The AES-256 key is the *trimmed* UserKey (every 16th byte of the 128-byte array, rest zero), not
  every fourth byte. The GMS IV is `4D 23 C7 2B`.
- A map's draw order is: backgrounds (by `front`), then tiles/objects by layer 0..7, each sprite
  sorted by its canvas `z`. Object origins come from the canvas `origin` vector; horizontal flip
  when `f == 1`.
- `Base.wz/zmap.img` is the authority for character layer draw order (front-most first; draw in
  reverse).

### `physics` - movement from ground truth

The four constants (walk 125, jump 555, terminal fall 670, gravity 2000) are in the WZ, but the
timestep is not. It was fixed by capturing real MOVE packets and confirming a jump rises its measured
height (`v^2 / 2g`) and a fall caps at its measured terminal velocity. Foothold collision - chained
segments, slopes, walls, and the down-jump drop-through - is a fixed-step semi-implicit Euler stepper
over the map's foothold geometry.

Verified (`cargo run -p physics --bin validate`): jump apex, terminal velocity, walk speed, the
speed cap, slope following, and down-jump behaviour. **Not yet done:** ladders/ropes, walking into a
step-up being blocked (needs per-wall-foothold horizontal collision), swim/fly.

### `net` - the v83 protocol

Two layers. The crypto (`AES-OFB` in the v83 chunking, plus the six-round "Shanda" byte shuffle and
its inverse, with the byte-swapped version mask) is verified against reference vectors. On top,
`proto.rs` holds structured packet types whose field layouts are read directly from an open-source
v83 server's own serializers, then range-checked against a live server.

Notable subtleties captured in code so they are not relearned the hard way: the handshake's two IVs
are (client->server, server->client) in that order; the header version mask is stored byte-swapped
(v83 is `0x5300`, not `0x0053`); some informational opcodes must be skipped rather than treated as
errors; SET_FIELD's skill layout differs from UPDATE_SKILLS'; and the client must answer the
server's 30-second keepalive PING or be dropped.

### `client` - the platform-free core

The game itself: the world (map, parallax, entities), the front-end screens (login/world/channel/
character-select as a small state machine that pans a camera between scenes), the in-game HUD, and
the UI primitives. It renders into an abstract framebuffer today; the move to `render` (below) is the
work of turning those primitives into GPU draw calls. It also holds the offline verification tools
(`uimatch`, `drawmatch`, `imgdiff`) that keep the UI honest.

The native binary (`crates/client/src/main.rs`) wraps the core in a `minifb` window.

### `web` - the browser shell

A `cdylib` that drives the same core from a `<canvas>`: keyboard/mouse input, `requestAnimationFrame`
loop, and a WebSocket to a `wsproxy`. Assets are provided to the core as decoded bytes. The logical
viewport is fixed (faithful gameplay); output is scaled.

### `render` - the GPU renderer (wgpu)

An instanced quad batcher over a texture atlas. No vertex buffer - the four corners come from the
vertex index, so a sprite is three `vec4`s (destination rect, UV rect, colour). Two blend modes
(normal and additive, the WZ's `blend = 1`). Device limits are pinned to WebGL2 defaults so the
browser path needs no separate code. Runs headless (renders to a texture, reads back to a PNG) so it
can be verified automatically. Design comes straight from the original's own draw list: order is
meaning, per-sprite colour multiply is how everything fades, and two blend modes cover everything.

### `assetd`, `wsproxy` - development services

`assetd` renders character and mob art on demand from the WZ and caches it, so the browser can fetch
a paper-doll by look string. `wsproxy` is a dumb byte pipe between a browser WebSocket and a TCP game
server (the target port is chosen by the WS path), plus `tcprelay` for pointing the original client
at a differently-numbered server port. Neither parses packets - all protocol logic stays in `net`.

### `d3dhook` - recovering UI coordinates

v83 stores UI art in the WZ but compiles the *coordinates* into `MapleStory.exe`; the data files
contain no positions. `d3dhook` recovers them from the client's own rendering.

It is a 32-bit DLL injected into the client at launch. It hooks `IDirect3D8::CreateDevice`, and
through the device it returns, the draw-call entry points - logging, per sprite, the bound texture,
the screen rectangle (vertices put through the client's own transform), the UVs, the vertex colour,
and the blend state. It also dumps each texture's pixels. A companion tool scripts the walk through
the UI so a capture is repeatable.

`wzlayout` then names each captured sprite by searching the WZ for the pixels the client actually
uploaded, and writes the layout the client reads. Because it searches the WZ rather than a fixed set
of expectations, it can *correct* the client (it found, for instance, that the login logo comes from
a different WZ node than assumed) and it handles in-game windows for free.

This crate is a research tool. It is excluded from the default workspace build, is 32-bit (the client
is), and is not needed to build or run the engine.

## Cross-cutting choices

- **Coordinate space.** The front end works in a fixed logical space; a small `fx()/fy()` maps it to
  the render target. UI layout files are `name x y err`, where a zero `err` means the value came from
  the client's draw list and a non-zero one means it was measured from a screenshot.
- **Verification is a first-class citizen.** Most subsystems have a headless checker (`validate` for
  physics, `netflow`/`netvalidate` for protocol, `imgdiff` for rendering). New behaviour should come
  with the check that proves it.
- **Toolchain.** Developed on Rust's `x86_64-pc-windows-gnu`. The 32-bit hook needs a full i686
  MinGW-w64 with the DWARF exception model (winlibs; **not** w64devkit). See
  `crates/d3dhook/.cargo/config.toml.example`.

## Where the design is still open

- The baked-asset format. Today maps bake to PNG + text sidecars and UI to loose PNGs. The intended
  end state is atlased, compressed, per-map bundles designed around the renderer's needs - deliberately
  left until the renderer is real.
- Moving the game core's drawing from the CPU framebuffer onto `render`. The interface is a small set
  of primitives (`sprite`, `sprite_sub`, `text`, `rect`); porting them behind one trait, with the CPU
  path kept as a reference, is the near-term structural work.
