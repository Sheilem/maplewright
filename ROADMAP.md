# Roadmap

Direction, not dates. This is a spare-time project; the order is roughly what unblocks the most.

The guiding milestones the project has followed:

- **M0 - Read the data.** WZ reader + a throwaway renderer that composites full maps. **Done.**
- **M1 - Physics from ground truth.** Movement constants and foothold collision, validated against
  captured packets. **Core done** (ladders/walls remain).
- **M2 - Offline sandbox.** A playable character on a real map with real physics, mobs, parallax.
  **Done** (CPU-rendered).
- **M3 - Networking.** The full front end and the protocol, live against a reference v83 server.
  **Done.**
- **M4 - The game loop.** Mobs, combat, loot, EXP, levels, inventory, skills, other players.
  **Done** for the core; behaviour breadth remains.
- **M5 / M6 - HD and breadth.** Higher-resolution presentation, and covering every map / mob /
  NPC / window. **Not started.**

## Now / next

**Finish the GPU renderer and move onto it.**
- Port the game core's CPU drawing primitives (`sprite`, `sprite_sub`, `text`, `rect`) behind a
  single interface, keeping the CPU path as a reference oracle.
- Bring the whole game - map, parallax, character, mobs, UI - through `crates/render`.
- Switch the browser shell from the 2D canvas onto the wgpu path.

**Build the real asset pipeline.**
- Replace per-map PNG bakes with atlased, compressed, per-map bundles designed around the renderer.
- Decide the runtime format now that the renderer's needs are known (atlases, a compact texture
  format, resolved references, per-map bundles).
- Bake more than one map; make baking a documented one-command step.

**Fill in physics.**
- Ladders and ropes (climb).
- Walking into a step-up being blocked (per-wall-foothold horizontal collision).
- Water (swim), and the remaining movement modes.

## Later

- **Real v83 mob AI.** What exists is a placeholder patrol; real behaviour is driven by the mob's WZ
  data (speed, body attack, HP thresholds, skills) with idle/move/aggro/attack/flee states.
- **Content breadth.** NPCs and dialogue, quests, shops, storage, party/guild/trade, pets. Most ride
  on top of protocol work.
- **In-game windows.** Inventory, stats, skills, equipment, quest log, world map, key config - layout
  recovered via `d3dhook` + `wzlayout`, then drawn.
- **Sound.** Not started.
- **HD presentation.** Higher-resolution art and effects on top of the faithful logical layout.
- **Cross-platform.** Clean builds and CI on Linux and macOS, not just Windows.

## Known gaps worth a contributor

- The web crate `include_bytes!`s its assets, so it will not build until you generate them; a
  runtime asset-loading path would be friendlier.
- No CI yet.
- Physics has no ladder/rope model.
- The renderer is new and thin - text, clipping, and effects on the GPU path are all open.

See [CONTRIBUTING.md](CONTRIBUTING.md) for how to pick something up.
