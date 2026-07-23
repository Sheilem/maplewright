<div align="center">

# Maplewright

**An open-source, HD, browser-native game engine compatible with MapleStory v83 content.**

Written from scratch in Rust. Runs on the GPU via wgpu, in a native window or in the browser through WebAssembly.

[![License: AGPL v3](https://img.shields.io/badge/License-AGPLv3-blue.svg)](LICENSE)
[![Language: Rust](https://img.shields.io/badge/Rust-stable-orange.svg)](https://www.rust-lang.org/)
[![Target: WebAssembly](https://img.shields.io/badge/WebAssembly-wgpu-654ff0.svg)](https://webassembly.org/)
![Status: alpha](https://img.shields.io/badge/status-alpha-yellow.svg)

</div>

---

## What this is

Maplewright is a clean reimplementation of a v83-era MapleStory client. Not a fork of an existing
client, not a private-server pack - a new engine that reads the original data formats, reproduces
the original physics and network protocol, and draws the world itself.

It exists because the classic client is a 32-bit DirectX 8 executable from 2005 that runs only on
Windows. A modern engine that speaks the same data can run **anywhere a browser does**, at higher
resolution, with none of the original's platform baggage - and it can be studied, extended, and
improved in the open.

The goal is **fidelity, not approximation**. Where a value can be measured from ground truth
instead of guessed - a physics constant, a UI coordinate, a packet layout - it is measured. That
discipline is most of what makes this hard, and most of what makes it worth doing.

> **Maplewright ships no game content.** No art, no audio, no maps, no data. It reads the WZ files
> you already have. See [Legal & ethics](#legal--ethics) and [docs/ASSETS.md](docs/ASSETS.md).

## Status

Early, but real. The load-bearing systems - reading the data, the physics, the network protocol,
the front end - work end to end against a live v83 server. Breadth and the GPU renderer are in
progress. Honest snapshot:

| Area | State | Notes |
|---|---|---|
| WZ archive reader | **Working** | AES/checksum, directory tree, all canvas formats -> RGBA |
| Map rendering | **Working** | Tiles, objects, layered parallax backgrounds |
| Physics | **Partial** | Walk/jump/fall/slopes/down-jump verified vs captured packets; no ladders, swim, or step-up walls yet |
| Network protocol (v83) | **Working** | Login -> world -> channel -> in-game; mobs, combat, loot, EXP, inventory, skills, other players |
| Front end (login/world/char) | **Working** | UI positions recovered from the real client (see below) |
| GPU renderer (wgpu) | **Early** | Instanced sprite batcher; native + WebGL2/WebGPU; wiring the game onto it is in progress |
| Browser client (WASM) | **Working** | Plays through the same code path as native |
| Asset pipeline | **Ad hoc** | Per-map PNG bakes today; the atlas/bundle pipeline is designed but not built |
| Sound | **Not started** | |
| Content breadth (NPCs, quests, shops, ...) | **Not started** | The core loop only |

Honest estimate: playable end to end on a single map - a fraction of a complete client. The hard,
uncertain parts are largely solved; most of what remains is volume.

## Architecture

**Stack:** Rust - wgpu (WebGPU / WebGL2) - WebAssembly. One codebase, two targets: a native window
and the browser, driving the same platform-free game core.

**Design decisions, up front:**

- **Data-oriented 2D sprite renderer.** Everything drawn is a textured axis-aligned quad, so the
  renderer is one thing done well: an instanced quad batcher over a texture atlas, back-to-front,
  no depth test. Its shape is taken from what the original client actually does at the draw-call
  level, not guessed.
- **Baked assets, not WZ at runtime.** The runtime should not carry a WZ reader. WZ is read offline
  and turned into GPU-ready bundles. (Today that pipeline is minimal; the design is in
  [ARCHITECTURE.md](ARCHITECTURE.md).)
- **Ground truth over guesswork.** Physics constants come from the WZ and are checked against real
  movement packets. UI coordinates come from the client's own draw list. Packet layouts come from a
  reference server's own serializers. Where a measurement and a guess disagree, the measurement wins.

**Workspace crates:**

```
crates/
  wz         WZ archive reader + offline tools (map render, sprite extract, layout recovery)
  physics    Movement + foothold collision, derived from ground truth
  net        v83 packet protocol: AES-OFB + Shanda crypto, structured packet types
  client     Platform-free game core (world, entities, UI) + a native window binary
  web        WebAssembly browser shell around the same core
  render     GPU sprite renderer (wgpu)
  assetd     Dev asset server: renders character/mob art on demand from WZ
  wsproxy    WebSocket <-> TCP bridge so the browser can reach a TCP game server
  d3dhook    Research tool: logs the original client's DirectX 8 draw list to recover UI layout
```

```
                          your v83 WZ files
                                 |
                       [ offline tools: wz ]
                                 |
                   baked maps / sprites / layouts
                                 |
   native window  <----  client core (physics, net, UI)  ---->  browser (web + WASM)
        |                        |                                     |
     render (wgpu)          net  <-->  wsproxy  <-->  v83 game server (TCP)
```

For the deep version - the renderer model, the network flow, how UI coordinates are recovered, the
physics derivation - read **[ARCHITECTURE.md](ARCHITECTURE.md)**.

## How some of it works

A few techniques that make this more than a straight port:

- **Physics from captured packets.** The four movement constants live in the WZ (`Physics.img`), but
  the timestep and scaling are not written down anywhere. They were pinned by capturing real
  movement packets and checking that a jump rises exactly its measured height, a fall caps at its
  measured terminal velocity, and so on. The result is a deterministic, frame-tested simulation.

- **UI layout from the client's own draw list.** v83 keeps art in the WZ but compiles UI
  *coordinates* into the executable - the data files contain no positions at all. Rather than
  measure screenshots by hand, the `d3dhook` tool logs the client's DirectX 8 draw calls (which
  texture, which screen rectangle, which blend), and a matcher names each sprite by comparing its
  pixels to the WZ. The output is the client's own layout, exact, for every screen at once -
  including things a screenshot can never give, like input-field rectangles and animation timing.

- **Protocol from a reference server's serializers.** The wire format is reproduced from how an
  open-source v83 server writes its packets, then verified live: send a well-formed action, get the
  correct game response; send a malformed one, get silence. Getting damage, death, loot, and EXP
  back from a real server is the proof the layout is right.

## Build and run

You need **Rust (stable)** and a terminal. On Windows this is developed against the GNU toolchain
(`x86_64-pc-windows-gnu`); install Rust from [rustup.rs](https://rustup.rs/) if you don't have it.

```sh
git clone https://github.com/Sheilem/maplewright
cd maplewright
```

### 1. Verify it - no game files needed

The physics engine and the network protocol are self-contained and ship their own tests. You can
build and run these on a fresh clone with nothing else installed - they prove the core works:

```sh
# Physics: reproduces real v83 movement (jump height, terminal velocity, walk speed, slopes, down-jump)
cargo run -p physics --bin validate

# Network: v83 packet crypto + protocol, checked against known-answer vectors and a captured stream
cargo run -p net --bin netvalidate
```

Expected: every line printed with `[ok]`. That is the ground-truth-tested core of the engine, and it
runs with no WZ files and no GPU.

### 2. Build everything

```sh
cargo build --workspace --exclude web --release
```

This builds all the offline tools and the native client. (`web` is excluded because it embeds assets
you generate yourself - see below; `d3dhook` is a separate 32-bit tool, see its
[README](crates/d3dhook/README.md).)

> **If you hit `error calling dlltool`:** some GNU-toolchain setups lack `dlltool`/`as`, which
> anything using `windows-sys` (all of wgpu) needs to link. Put a 64-bit MinGW-w64 `dlltool.exe` and
> `as.exe` on your `PATH`. Rustup even bundles a `dlltool` under
> `.../rustlib/x86_64-pc-windows-gnu/bin/self-contained/`; it just needs an assembler beside it.

### 3. Run the client - bring your own WZ

The graphical client needs game data, which Maplewright does **not** include. Supply your own v83 WZ
files and generate the baked assets from them. The full, exact commands - map bakes, UI extraction,
running native or in the browser against a v83 server - are in **[docs/ASSETS.md](docs/ASSETS.md)**,
and every tool prints usage with `--help`.

In short:

```sh
# Bake a map from your Map.wz (see docs/ASSETS.md for the full command and options)
cargo run -p wz --release --bin wzmap -- "PATH_TO_WZ/Map.wz" out/fg.png Map/Map1/100000000.img

# Native window: walk with arrows, jump with Alt/Space, Esc to quit
cargo run -p client --release -- out/

# Browser: build to wasm32, run wasm-bindgen, serve crates/web/dist, connect through wsproxy
```

### Prerequisites, by target

- **Core / tools / native client:** Rust stable. That's it.
- **Browser build:** the `wasm32-unknown-unknown` target and a matching `wasm-bindgen-cli`.
- **`d3dhook` research tool (optional):** a 32-bit MinGW-w64 (winlibs i686, DWARF). Not needed to
  build or run the engine.

## Roadmap

See **[ROADMAP.md](ROADMAP.md)**. In short: finish the wgpu renderer and move the browser onto it,
build the real baked-asset pipeline, fill out physics (ladders, walls, water), then breadth (NPCs,
quests, shops) and HD art.

## Contributing

Contributions are very welcome - this is exactly the kind of project that gets better with more
people. Good first areas: the asset pipeline, physics edge cases, in-game UI windows, and renderer
features. See **[CONTRIBUTING.md](CONTRIBUTING.md)** for how to build, where things live, and the
one hard rule about reference code and licensing.

## Legal & ethics

Maplewright is an independent, fan-made game engine. It is **not affiliated with, endorsed by, or
connected to Nexon** in any way. *MapleStory* is a trademark of its respective owners.

- **No game content is included or distributed.** The repository contains only original source code.
  All art, audio, maps, and data are read from WZ files that **you** supply and are expected to
  legally own. This is the same footing as other open reimplementation projects.
- The `d3dhook` tool is a DirectX 8 API logger for interoperability research on a client you own -
  the same category of tool as a graphics debugger. It is not required to build or run the engine.
- The project reproduces file formats, physics, and network protocols for interoperability. It does
  not circumvent DRM and contains no proprietary code.

If you represent a rights holder and have a concern, please open an issue.

## Acknowledgements

This work stands on years of community reverse-engineering. In particular it learned from the
open-source MapleStory client and server projects (the HeavenClient/Journey client and the
HeavenMS/Cosmic server lineage), whose source served as reference for physics behaviour and protocol
structure. Their copyleft is honored here - see the license note in
[CONTRIBUTING.md](CONTRIBUTING.md).

## License

**GNU Affero General Public License v3.0** - see [LICENSE](LICENSE).

Maplewright is copyleft: you may use, study, modify, and share it, and any distributed or
network-hosted derivative must remain open under the same license. This keeps the engine, and every
fork of it, open for everyone.
