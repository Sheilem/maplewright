# Assets: bring your own WZ

Maplewright ships **no** MapleStory art, audio, maps, or data. It reads the WZ files you already
have. This page explains what you need and how to turn it into the baked assets the client uses.

Everything generated here is written under paths that are **gitignored** - none of it can be
accidentally committed. If you add a new output location, add it to `.gitignore` too.

## What you need

A set of **v83 GMS** WZ files - the same ones the classic client uses, for example:

```
Base.wz  Character.wz  Effect.wz  Etc.wz  Item.wz  Map.wz  Mob.wz  Npc.wz
Quest.wz  Reactor.wz  Skill.wz  Sound.wz  String.wz  TamingMob.wz  UI.wz
```

You are expected to obtain these legally. They are not distributed here and must never be added to
this repository.

Point the tools at wherever your copies live; the examples below use `PATH_TO_WZ`.

## Generate the assets

All commands are run from the repository root after `cargo build --release`.

### A map

Bake a map to a foreground image, its footholds, and its background layers:

```sh
WZMAP_BGDUMP=crates/web/assets/maps/<id> \
WZMAP_DUMP=crates/web/assets/maps/<id>/map.fh \
cargo run -p wz --release --bin wzmap -- \
    "PATH_TO_WZ/Map.wz" crates/web/assets/maps/<id>/fg.png Map/Map<N>/<id>.img
```

`<id>` is the map id (e.g. `100000000`), `<N>` its top-level group. This produces `fg.png` (tiles and
objects), `map.fh` (footholds + a header), and `bg_*.png` + `bg.txt` (parallax background layers).

### UI sprites

Extract the front-end widgets, cursor, and their metadata:

```sh
cargo run -p wz --release --bin wzui -- "PATH_TO_WZ/UI.wz" crates/web/assets/ui
```

### UI layout (coordinates)

v83 compiles UI positions into the executable, so they are not in the WZ. Two ways to recover them:

- **From a screenshot** of the real client, with `uimatch` (matches known sprites, writes
  `name x y err`).
- **From the client's own draw list**, with the `d3dhook` tool plus `wzlayout` - exact, and covers
  every screen at once. This is the research path; see `crates/d3dhook` and
  [ARCHITECTURE.md](../ARCHITECTURE.md).

The engine reads `.layout` files (`name x y err`); a zero `err` means the value came from the draw
list, non-zero means it was measured from a screenshot.

### Character and mob art

For live play, `assetd` renders paper-dolls and mob sprites on demand from the WZ and caches them, so
you do not pre-bake them:

```sh
cargo run -p assetd --release -- 8080 crates/web/dist "PATH_TO_WZ/Character.wz" "PATH_TO_WZ/Base.wz" .cache
```

## Run

### Native window

```sh
cargo run -p client --release -- crates/web/assets/maps/<id>
```

Arrows walk, Alt/Space jump, Down+Alt down-jump, Esc quits.

### Browser

Build the WASM bundle, run `wasm-bindgen`, and serve `crates/web/dist` over HTTP. Because the web
crate currently embeds its assets with `include_bytes!`, they must exist before you build it:

```sh
cargo build -p web --target wasm32-unknown-unknown --release
wasm-bindgen target/wasm32-unknown-unknown/release/web.wasm --out-dir crates/web/dist/pkg --target web
# serve crates/web/dist over http, e.g. any static file server on :8080
```

To reach a TCP v83 server from the browser, run `wsproxy` and let the page connect through it.

## A note on the `.wasm` and generated files

The built browser bundle, baked maps, extracted sprites, and the asset cache are all local build
products. They are gitignored on purpose. If you are preparing a change, do not force-add any of
them.
