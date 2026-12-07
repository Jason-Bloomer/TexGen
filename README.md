# texgen

A standalone, CPU-only, command-line **procedural texture painter**. Textures are written
as small `.tex` programs in a safe scripting language built for an LLM to read and write.
It is pure math: no AI and no external programs. The output is seamless tiling textures
(height, normal, albedo, roughness, masks...), and, where you ask for it, perfectly looping
animations.

![Example textures generated with TexGen](docs/gallery.png)

```
texgen run wood --variant oak --size 2048           # 2K oak: height + normal + albedo + preview
texgen run boiling --atlas 8 --gif                   # 64-frame looping flipbook + gif
texgen run tree_branches --count 4 --seed 11         # 4 tree masks (seeds 11..14)
texgen run my_material.tex -p rings=30 -p light=[0.9,0.8,0.6]
```

## Build

You only need Rust (https://rustup.rs). Nothing else is installed at runtime.

```
cargo build --release          # -> target/release/texgen  (texgen.exe on Windows)
cargo test --release           # parser, tiling and all-preset tests
```

The binary is self-contained, about 4 MB. All presets are embedded in it. Dependencies
compiled in: `png`, `gif`, `rayon`. `bin/texgen-linux-x86_64` is a prebuilt Linux binary.

## Commands

| command | what it does |
|---|---|
| `texgen list` | built-in presets and their variants |
| `texgen show <preset>` | print a preset's source (copy it to start a new material) |
| `texgen params <file\|preset>` | parameters with types, ranges, docs; variants |
| `texgen check <file\|preset>` | fast (~50 ms) run on a tiny canvas that catches all errors |
| `texgen run <file\|preset> [opts]` | render into `out/<name>/` (or `-o DIR`) |
| `texgen doc [lang\|<category>\|<function>]` | language and function reference |

Common run options: `--size N`, `--seed S`, `-p name=value`, `--variant V|random`,
`--vary 0.2` (random parameter jitter), `--frames N`, `--atlas COLS`, `--gif`,
`--bits 16`, `--count N`, `--profile`. Run `texgen help` for all of them.

Every run prints one line per output with its value range, a **seam** score (below 1.3
means it tiles cleanly) and, for animations, a **loop** score (about 1 means no pop
between the last frame and the first). It also writes `preview.png`, which shows each
output next to a 2×2 tiled copy.

## The language in 30 seconds

```
# Cobbled stones with noise
param scale: int = 6 in 1..64 "cells per tile"        # tunable, shows up in `texgen params`
variant big "large stones" { scale = 3 }               # named parameter set

n = fbm(freq=scale, octaves=6)                         # tileable fractal noise
c = voronoi(freq=scale)                                # record: f1, f2, edge, id, cx, cy...
h = 0.6 * smoothstep(0, 0.02, c.edge) + 0.4 * (n * 0.5 + 0.5)

out height = h, normalize=true, normal=2               # -> height.png + height_normal.png
out albedo = ramp(h, [hex("#3b2a1e"), hex("#8b6a4e"), hex("#d9c4a0")])
```

* Images are values. Arithmetic is per pixel and broadcasts numbers, colors and images.
* **Layers** are paint targets: `layer L = 0`, then `stamp`, `stroke`, `dot` and `put` paint into them.
* `scatter(n) { r = rand(0.01, 0.03) }` places items with collision radii and custom conflict rules.
* `stamp(x, y, size, layer=L) { ...expression of dx, dy, d... }` paints a wrap-around window.
* Functions, recursion, lambdas, comprehensions, `if`/`for`, records, `include()` of other presets.
* Randomness is deterministic and keyed per statement, so editing one line never reshuffles the others.
* Animation: `canvas frames=64`, then use `t`. Statements that don't depend on `t` run once and are cached.
* Safe by construction: no file, network or system access (only `include()` of `.tex` files).
  Recursion, loops and run time are bounded.

The full reference is in `docs/REFERENCE.md`, or run `texgen doc`.

## Presets (27, most with variants)

Wood (13 species), boiling liquid, tree branches, still water (calm, windy, rain), dirt,
rock (granite, sandstone, basalt, slate), cobblestone, bricks, marble (4), metal (brushed,
scratched, hammered, cast, tread, gold, aluminium), rust, skin (5), flesh (4), scales (4),
bark (oak, pine, birch, beech), fabric (plain, denim, linen, canvas, silk), sand, lava
(animated), clouds (animated), ice, concrete, leather, terrain heightmap, ceramic tiles
(square, checker, hex, subway, terracotta), asphalt, snow. See `docs/PRESETS.md`.

`examples/` shows composition (`mossy_bricks.tex` reuses the bricks preset) and a language tour.

## Notes on the original scripts

* `wood`, `boiling` and `tree_branches` are ports of `woodgrain.py`, `generate_boiling.py`
  and `tree_branches.py`, rewritten in the language. They produce visually equivalent
  results; they are not pixel-identical, because the random streams differ.
* `tree_branches.py` with `PREVENT_OVERLAP = True` stops after the trunk. Each child segment
  starts inside its parent's occupancy footprint, so the overlap check always fails. The
  port's `no_overlap` mode skips the shared fork region (`hits(..., skip=...)`), so overlap-free
  trees grow normally.
* Boiling normal maps use the same DirectX (Unreal, green-down) convention as the original.
  Use `convention="gl"` for OpenGL.

## Layout

```
src/            engine: lexer, parser, interpreter, builtins (noise, image, paint, color...), output
presets/*.tex   built-in materials (embedded into the binary at build time)
examples/       composition and feature examples
docs/           generated reference and preset list
```
