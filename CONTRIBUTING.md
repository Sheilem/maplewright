# Contributing to Maplewright

Thanks for wanting to help. This project gets better with more hands, and there is a lot of
well-defined work at every level of experience.

## The one hard rule: where reference material may come from

Maplewright reproduces the *behaviour* of the original client and the *format* of its data and
protocol. That is legitimate interoperability work. But how you learn a behaviour matters, for both
legal and licensing reasons. Please follow these:

- **Do not copy code from other MapleStory clients or servers.** The open-source projects in this
  space (HeavenClient/Journey, HeavenMS/Cosmic, and others) are **AGPL/GPL**. You may *read* them to
  understand a behaviour or a protocol, and Maplewright itself did so - but you must reimplement in
  your own words. Do not paste, do not translate line by line.

- **Prefer ground truth to any client's source.** The best sources are the ones that are facts, not
  someone else's code: the WZ data itself, packets you captured, the client's observable behaviour,
  public DirectX/Windows documentation. Facts (a constant, a coordinate, a field offset) are not
  copyrightable; someone's particular code expressing them is.

- **Never add game assets.** No art, audio, maps, or data from any MapleStory version, ever, in any
  form (including baked/derived). The repository is code only. See `docs/ASSETS.md`.

- **License of your contribution.** By contributing you agree your work is licensed under the
  project's **AGPL-3.0**. Do not contribute code you do not have the right to license this way.

If you are unsure whether something is safe to bring in, open an issue and ask before writing it.

## Getting set up

1. Install Rust (stable). This is developed on the **GNU** toolchain (`x86_64-pc-windows-gnu`) on
   Windows; other platforms are welcome and fixes for them are appreciated.
2. `cargo build --release` builds the tools, the engine, and the native client.
3. If you hit `error calling dlltool` when building anything with `wgpu`/`windows-sys`, put a 64-bit
   MinGW-w64 `dlltool.exe` and `as.exe` on your `PATH` (see the README).
4. You need your own v83 WZ files to generate assets and run against real data - `docs/ASSETS.md`.
5. The browser build needs the `wasm32-unknown-unknown` target and a matching `wasm-bindgen-cli`.
6. The `d3dhook` research tool is optional and needs a 32-bit MinGW-w64 (see its
   `.cargo/config.toml.example`). You do not need it for engine work.

Read **[ARCHITECTURE.md](ARCHITECTURE.md)** before a non-trivial change - it explains where things
live and why.

## Good places to start

- **Asset pipeline.** The biggest single lever. Turning per-map PNG bakes into proper atlased,
  compressed bundles (see the "open design" section of ARCHITECTURE) unblocks a lot.
- **Renderer.** Porting the game core's CPU drawing primitives onto `crates/render`; adding features
  (clipping, text, effects) to the wgpu path.
- **Physics edge cases.** Ladders and ropes, walking into a step-up being blocked, water. Each has a
  clear correct answer that can be validated.
- **In-game UI.** Inventory, stats, skills, shop, quest windows. `d3dhook` + `wzlayout` recover the
  layout; the work is drawing it.
- **Cross-platform.** This is developed on Windows; making the tools and engine build cleanly on
  Linux/macOS is genuinely useful.
- **Docs and tests.** Every subsystem should be reproducible from its README/`--help` and covered by
  a headless check.

Look for issues labelled `good first issue` and `help wanted`.

## How to submit

- Branch from the default branch; keep a change focused on one thing.
- Match the surrounding code: naming, comment density, idiom. Comments explain *why*, not *what*.
- If you change behaviour, add or update the check that proves it (physics `validate`, protocol
  `netflow`/`netvalidate`, rendering `imgdiff`, etc.). "I tested it by looking" is not enough for
  anything measurable.
- Run `cargo fmt` and `cargo clippy` and make sure `cargo build --release` is clean.
- Open a pull request describing what changed and, for a behaviour change, how you verified it. Link
  the issue it addresses.

## Reporting bugs and asking for features

Open an issue. For a bug, include what you did, what you expected, what happened, and enough detail
to reproduce (your OS, toolchain, and the exact command help a lot). For a rendering or layout bug, a
description of the difference from the original is ideal - screenshots that contain game art should be
kept to what is necessary to show the problem.

## Code of conduct

Be decent. Assume good faith, keep criticism about the work, and help newcomers. Harassment or
hostility is not welcome and will be moderated.
