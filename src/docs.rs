use crate::builtins::{self, signature};

pub const LANG: &str = r##"TEXGEN LANGUAGE (.tex) - quick reference
========================================
A program paints grayscale/color images from math. Every built-in is tileable on a
wrap=true canvas (default) and loops over time when frames > 1.

COORDINATES & UNITS
  x, y      image of tile coords 0..1 (pixel centers). y grows downward.
  t         animation time 0..1 (frame/frames); exactly periodic.
  frame, frames, W, H, aspect (=H/W), px (=1/W), pi, tau, wrap
  lengths   radii, widths, blur sizes are in WIDTH UNITS (1.0 = canvas width).
            Write pixels with the px suffix: 3px. Angles: 45deg (or radians).
            50pct = 0.5.
            0.01 scales with --size (same look at any resolution); 8px is always
            8 pixels (use px for antialiasing widths and pixel-exact details).

VALUES
  number 1.5 | string "a" | bool true/false | none
  array  [0.8, 0.5, 0.2]   numeric list = point / color / table; arithmetic is elementwise
  list   [a, b, "c"]       mixed list
  record {r: 0.1, n: 3}    access rec.r ; records come back from voronoi(), tiles(), scatter()
  image  full-canvas float field, 1-4 channels; arithmetic is per pixel
  Broadcasting: number op image, color op image (-> 3 channels), image op image.
  Indexing: a[i] (negative from end), table[img] = per-pixel lookup (wraps),
  img[0] / img.r = channel, color.x/.y/.z or .r/.g/.b

OPERATORS   + - * / % (wrapped mod)  ^ (power)  == != < <= > >=  and or not
  comparisons on images give 0/1 images; and/or on images = min/max
  a |> f(b)  ==  f(a, b)          ranges: 0..n (end exclusive)
  if cond { a } else { b }  is an expression (cond must be a number/bool;
  for per-pixel choice use select(mask, a, b) or lerp(b, a, mask))

STATEMENTS
  name = expr        (also += -= *= /=)      a[i] = v
  layer name = expr  canvas-sized paint target (default 0). Paint functions write
                     into layers; reading a layer gives its current image.
  out name = expr [, normalize=true|[lo_q, hi_q]] [, range=[lo, hi]] [, normal=strength]
                  [, convention="dx"|"gl"] [, bits=16] [, invert=true] [, gamma=g]
                     declares an output image -> name.png (+ name_normal.png).
                     normalize maps quantiles (shared by all frames) to 0..1.
                     Without normalize/range, values are clamped to 0..1.
  fn name(a, b=2) { ...; return v }     last expression is the return value too
  |a, b| expr   or   fn(a) { ... }      lambdas
  if c { } else if c2 { } else { }      for v in list { }   for i, v in list { }
  break / continue / return
  [expr for v in list if cond]          comprehension
  # comment          newlines end statements (not inside () or [] or after an operator)

HEADER (all optional, any order)
  canvas size=1024, wrap=true, frames=1   (also width=, height=). CLI flags override.
  seed 7                                   default seed (CLI --seed overrides)
  param rings: int = 24 in 4..80 "doc"     tunable parameter: type num|int|bool|str|color,
  param kind: str = "oak" in ["oak", "ash"]   range or choice list, doc string.
  param gamma = 1.0 fixed                  'fixed' = not changed by --vary
  variant oak "doc" { rings = 18, pores = 0.7 }   named preset of param values

RANDOMNESS (deterministic)
  Every top-level statement gets its own random stream keyed by the variable it
  assigns (or its text), so editing one line never reshuffles the others.
  rand(), rand(a, b), randn(), randi(a, b), chance(p), pick(list) draw from it.
  Noise functions draw their seed from it too; pass seed=5 or seed="name" to pin.

TRAILING BLOCKS
  Some functions take a { block } after the call:
  stamp(x, y, size, layer=L, mode="add") { ...value... }
      block runs on a small window; sees dx, dy, d, wx, wy, x, y; last value is
      blended into L. Inside, put(L2, v, mode) writes other layers, get(L) reads.
  items = scatter(n, tries=30) { r = rand(0.01, 0.05); birth = rand() }
      x, y preset to random; all assigned vars become record fields; r = collision
      radius; reject = true retries; collide=|a, b| bool refines conflicts.
  cells = grid(cols, rows, jitter=0.3) { size = rand() }

ANIMATION
  canvas frames=64 (or --frames 64). The program re-runs per frame with t = f/frames;
  statements that don't depend on t (directly or through layers/vars) run once and
  are cached. To loop perfectly use only periodic time: fbm(..., z=t, zfreq=k),
  waves(..., speed=k), sin(tau*(k*t + phase)), fract(t - birth), voronoi(move=...).

SAFETY / LIMITS
  No file or network access (except include() of other .tex files/presets).
  Loops, recursion (256 deep), list sizes and run time (--timeout) are bounded.

WORKFLOW (for an LLM driving the tool)
  texgen list / texgen show <preset>    start from the closest preset; copy it into a .tex file
  texgen check file.tex                 ~0.05s run on a tiny canvas: catches every error
  texgen run file.tex --size 512        writes outs + preview.png (each out + a 2x2 tiled view)
                                        and prints per-out stats: value range, "seam" (<1.3 = tiles
                                        cleanly) and for animations "loop" (~1 = no pop at the loop)
  texgen run file.tex --profile         per-statement timings when something is slow

GOTCHAS
  * Tiling needs integer frequencies and integer direction mixes: fbm(x + 2*y, ...) tiles,
    fbm(x + 0.3*y, ...) does not. A tilted pattern that indexes per-layer tables can't tile.
  * Two noise calls in one statement get different seeds unless you pass seed=.
  * if/and/or on images: use select(mask, a, b) or lerp(b, a, mask) for per-pixel choices.
  * include() returns RAW out values (out options like normalize= are applied only when files
    are written) - normalize() them yourself if you need 0..1.
  * Reading a layer into a variable and then painting that layer in a loop forces a full copy per
    paint call (copy-on-write). Read layers after painting.
  * stamp() blocks see window-sized images; full-canvas images can't be mixed in - use get(layer).

TYPICAL PROGRAM
  param scale = 6 "feature count"
  n = fbm(x, y, freq=scale, octaves=6)
  cells = voronoi(freq=scale)
  h = 0.6 * smoothstep(0, 0.02, cells.edge) + 0.4 * (n * 0.5 + 0.5)
  out height = h, normalize=true, normal=2
  out albedo = ramp(h, [hex("#3b2a1e"), hex("#8b6a4e"), hex("#d9c4a0")])
"##;

pub const CLI: &str = r##"TEXGEN - procedural texture painter (CLI)
usage:
  texgen run <file.tex|preset> [options]    render (default output dir: out/<name>)
  texgen check <file.tex|preset> [-p ...]   fast syntax+runtime check on a tiny canvas
  texgen list                               built-in presets (with variants)
  texgen show <preset>                      print a preset's source (copy & modify it)
  texgen params <file|preset>               parameters, ranges, variants
  texgen doc [lang|<category>|<function>]   language reference / function docs
run options:
  -o DIR          output directory            --size N (also --width/--height)
  --seed S        random seed                 -p name=value  (repeatable; value is an
  --variant V     named param set or 'random'     expression: 3, true, [1,0,0], "oak")
  --vary F        random jitter of params, e.g. 0.2 (log-normal)
  --frames N      animation frames            --atlas COLS   flipbook atlas
  --atlas-max N   max atlas side in px (default 4096; cells shrink to fit)
  --gif           animated preview gif        --bits 16      16-bit PNGs
  --count N       N seeds (seed, seed+1, ...) into DIR/seed_<s>/
  --only a,b      write only these outs       --no-preview   skip preview.png
  --preview-size N  preview cell size (default 256)
  --no-frames     animated: skip per-frame PNGs (atlas/gif only)
  --timeout SEC   (default 600)   --profile  per-statement timing   -q  quiet
"##;

pub fn functions_by_category(filter: Option<&str>) -> String {
    let mut defs = builtins::all();
    let order = ["math", "random", "stats", "noise", "image", "color", "paint", "list", "misc"];
    defs.sort_by_key(|d| (order.iter().position(|c| *c == d.cat).unwrap_or(99), d.name));
    let mut s = String::new();
    let mut cur = "";
    for d in defs {
        if let Some(f) = filter {
            if d.cat != f {
                continue;
            }
        }
        if d.cat != cur {
            cur = d.cat;
            s += &format!("\n[{}]\n", cur);
        }
        if filter.is_some() {
            s += &format!("  {}\n      {}\n", signature(d), d.doc);
        } else {
            s += &format!("  {:<52} {}\n", signature(d), first_clause(d.doc));
        }
    }
    s
}

fn first_clause(doc: &str) -> String {
    let cut = doc.find(". ").map(|i| &doc[..i]).unwrap_or(doc);
    if cut.chars().count() > 70 {
        format!("{}...", cut.chars().take(67).collect::<String>())
    } else {
        cut.to_string()
    }
}

pub fn doc(topic: Option<&str>) -> String {
    match topic {
        None => format!(
            "{}\nFUNCTIONS (texgen doc <category> or <name> for details)\n{}",
            LANG,
            functions_by_category(None)
        ),
        Some("lang") | Some("language") => LANG.to_string(),
        Some("cli") => CLI.to_string(),
        Some("funcs") | Some("functions") => functions_by_category(None),
        Some(t) => {
            let cats = ["math", "random", "stats", "noise", "image", "color", "paint", "list", "misc"];
            if cats.contains(&t) {
                return functions_by_category(Some(t));
            }
            match builtins::get(t) {
                Some(d) => format!("{}\n  [{}] {}\n", signature(d), d.cat, d.doc),
                None => {
                    let mut s = format!("no function or topic '{t}'.");
                    if let Some(sg) = crate::error::suggest(t, builtins::names()) {
                        s += &format!(" did you mean {sg}?");
                    }
                    s + "\ntopics: lang, cli, funcs, math, random, stats, noise, image, color, paint, list, misc\n"
                }
            }
        }
    }
}
