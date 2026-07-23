# d3dhook - UI layout recovery tool

**This is a research and development tool, not part of the engine.** It is excluded from the
default workspace build, it is not required to build or run Maplewright, and it never runs as part
of the game. If you just want to build or play the engine, you can ignore this crate entirely.

## What problem it solves

The classic MapleStory client keeps its **art** in the WZ files but compiles its UI **coordinates**
into the executable. The data files contain no positions at all - dump `Login.img` and you find
origins, z-order, delays, and blend flags, but not a single `pos` node. So to draw the login,
world-select, and character-select screens in the right place, an independent client has to recover
those coordinates from somewhere.

You can measure them from screenshots by hand, and that works for anything visible, but it is slow,
approximate, and blind to things that are not sprites - input-field rectangles, text baselines, the
exact spacing of a character row, animation timing.

`d3dhook` recovers them directly and exactly from the client's own rendering.

## What it does

It is a small 32-bit DLL that you load into a copy of the classic client **that you own and launch
yourself**. It hooks the client's **DirectX 8** device - the standard, publicly documented
`IDirect3DDevice8` interface - and logs, for each sprite the client draws, the bound texture, the
screen rectangle, the texture coordinates, the vertex colour, and the blend mode. It also saves each
texture's pixels.

A companion tool (`wzlayout`, in the `wz` crate) then identifies every logged sprite by searching
your WZ files for the pixels the client actually uploaded, and writes out the layout - the client's
own coordinates, for every screen at once.

## Why this is legitimate

This is **API observation**, the same category of technique as a graphics debugger such as RenderDoc,
apitrace, or PIX - tools that record an application's own Direct3D calls so you can see what it drew.
Concretely, this tool:

- Runs entirely **locally**, on a client **you own** and started yourself.
- **Only reads** what the client draws to your own screen. It does not modify the game, its files,
  its memory beyond the graphics call table, or its behaviour.
- **Never touches the network.** It does not connect to, authenticate against, or interact with any
  server. It has nothing to do with online play.
- Is not an anti-cheat bypass, a trainer, or a hack. It gives no in-game advantage and changes
  nothing a player would see.
- Exists for **interoperability**: recovering the interface layout so a separate, compatible engine
  can position its own UI correctly. Reverse-engineering for interoperability is a well-established,
  legitimate practice.

Please use it in that spirit: on the classic client, locally, to recover layout facts - not on
software you do not own, and not against any live service.

## Building it

The client is 32-bit, so this must be too. That needs a full i686 MinGW-w64 with the DWARF exception
model (winlibs i686; **not** w64devkit). Copy `.cargo/config.toml.example` to `.cargo/config.toml`,
point it at your MinGW, then:

```sh
cargo build -p d3dhook --release --target i686-pc-windows-gnu
```

`inject.exe --launch <client.exe>` starts the client with the hook in place; `uidrive` scripts a
walk through the screens so a capture is repeatable. See [ARCHITECTURE.md](../../ARCHITECTURE.md) for
how the recovered data flows back into the engine.
