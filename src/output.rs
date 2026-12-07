// Writing results: PNGs (8/16 bit), derived normal maps, frame folders, flipbook
// atlases, GIF previews, a labelled preview sheet, and quality stats.

use crate::builtins::image_ops::normal_map;
use crate::error::{err, Error, R};
use crate::image::{downscale, quantile_of, Image};
use crate::program::RunResult;
use crate::value::{fmt_num, Value};
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub struct OutCfg {
    pub bits: Option<u8>,
    pub atlas: Option<usize>,
    pub atlas_max: usize,
    pub gif: bool,
    pub preview: bool,
    pub preview_size: usize,
    pub only: Option<Vec<String>>,
    pub frames_dir: bool,
}

struct Processed {
    name: String,
    frames: Vec<Rc<Image>>,
    bits: u8,
    files: Vec<PathBuf>,
}

fn to_image(v: &Value, w: usize, h: usize) -> R<Rc<Image>> {
    match v {
        Value::Img(i) => Ok(i.clone()),
        Value::Num(n) => Ok(Rc::new(Image::filled(w, h, 1, &[*n as f32]))),
        Value::Arr(a) => Ok(Rc::new(Image::filled(w, h, a.len().min(4), &a.iter().map(|&x| x as f32).collect::<Vec<_>>()))),
        v => err(format!("can't output {}", v.describe())),
    }
}

fn opt<'a>(opts: &'a [(Rc<str>, Value)], k: &str) -> Option<&'a Value> {
    opts.iter().find(|(n, _)| &**n == k).map(|(_, v)| v)
}

pub fn write_png(img: &Image, path: &Path, bits: u8) -> R<()> {
    let f = File::create(path).map_err(|e| Error::new(format!("can't write {}: {e}", path.display())))?;
    let mut enc = png::Encoder::new(BufWriter::new(f), img.w as u32, img.h as u32);
    enc.set_compression(png::Compression::Fast);
    enc.set_color(match img.c {
        1 => png::ColorType::Grayscale,
        2 => png::ColorType::GrayscaleAlpha,
        3 => png::ColorType::Rgb,
        _ => png::ColorType::Rgba,
    });
    let data: Vec<u8> = if bits == 16 {
        enc.set_depth(png::BitDepth::Sixteen);
        let mut d = Vec::with_capacity(img.data.len() * 2);
        for &v in &img.data {
            let q = (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
            d.extend_from_slice(&q.to_be_bytes());
        }
        d
    } else {
        enc.set_depth(png::BitDepth::Eight);
        img.data.iter().map(|&v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect()
    };
    let mut wr = enc.write_header().map_err(|e| Error::new(format!("png: {e}")))?;
    wr.write_image_data(&data).map_err(|e| Error::new(format!("png: {e}")))?;
    Ok(())
}

/// Edge discontinuity relative to the 99th percentile of interior neighbour
/// differences (<= ~1.2 means the wrap edge looks like any other pixel step).
fn seam_ratio(img: &Image) -> f64 {
    let (w, h, c) = (img.w, img.h, img.c);
    if w < 8 || h < 8 {
        return 1.0;
    }
    let g = |x: usize, y: usize| -> f64 { (0..c.min(3)).map(|k| img.at(x, y, k) as f64).sum::<f64>() };
    let col = |a: usize, b: usize| -> f64 { (0..h).map(|y| (g(a, y) - g(b, y)).abs()).sum::<f64>() / h as f64 };
    let row = |a: usize, b: usize| -> f64 { (0..w).map(|x| (g(x, a) - g(x, b)).abs()).sum::<f64>() / w as f64 };
    let p99 = |mut v: Vec<f64>| -> f64 {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[((v.len() - 1) as f64 * 0.99) as usize]
    };
    let ix = p99((0..w - 1).map(|x| col(x, x + 1)).collect());
    let iy = p99((0..h - 1).map(|y| row(y, y + 1)).collect());
    let ex = col(w - 1, 0);
    let ey = row(h - 1, 0);
    let r = |e: f64, i: f64| if i > 1e-9 { e / i } else if e > 1e-6 { 99.0 } else { 0.0 };
    r(ex, ix).max(r(ey, iy))
}

fn frame_diff(a: &Image, b: &Image) -> f64 {
    a.data.iter().zip(b.data.iter()).map(|(p, q)| (p - q).abs() as f64).sum::<f64>() / a.data.len().max(1) as f64
}

pub fn write_all(res: &RunResult, dir: &Path, cfg: &OutCfg, wrap: bool) -> R<Vec<String>> {
    std::fs::create_dir_all(dir).map_err(|e| Error::new(format!("can't create {}: {e}", dir.display())))?;
    let (w, h) = (res.canvas.w, res.canvas.h);
    let animated = res.canvas.frames > 1;
    let mut report = Vec::new();
    let mut processed: Vec<Processed> = Vec::new();
    for s in &res.outs {
        if let Some(only) = &cfg.only {
            if !only.iter().any(|o| o == &*s.name) {
                continue;
            }
        }
        let mut frames: Vec<Rc<Image>> = s.frames.iter().map(|v| to_image(v, w, h)).collect::<R<_>>()?;
        let nan = frames.iter().any(|f| f.has_nan());
        if nan {
            report.push(format!("warning: out '{}' contains NaN/inf values (check divisions, sqrt/pow of negatives); they are written as 0", s.name));
            for f in frames.iter_mut() {
                let mut g = (**f).clone();
                g.data.iter_mut().for_each(|v| if !v.is_finite() { *v = 0.0 });
                *f = Rc::new(g);
            }
        }
        // value mapping (shared across frames -> no flicker)
        let mut lohi: Option<(f32, f32)> = None;
        if let Some(n) = opt(&s.opts, "normalize") {
            let (ql, qh) = match n {
                Value::Bool(true) => (0.0, 1.0),
                Value::Bool(false) => (-1.0, -1.0),
                Value::Arr(a) if a.len() == 2 => (a[0], a[1]),
                Value::Num(q) => (*q, 1.0 - *q),
                v => return err(format!("out {}: normalize must be true or [lo, hi] quantiles, got {}", s.name, v.describe())),
            };
            if ql >= 0.0 {
                let mut sample: Vec<f32> = Vec::new();
                let per = (2_000_000 / frames.len().max(1)).max(1000);
                for f in &frames {
                    let stride = (f.data.len() / per).max(1);
                    sample.extend(f.data.iter().step_by(stride));
                }
                let (lo, hi) = if ql <= 0.0 && qh >= 1.0 {
                    let lo = frames.iter().map(|f| f.min_max().0).fold(f32::INFINITY, f32::min);
                    let hi = frames.iter().map(|f| f.min_max().1).fold(f32::NEG_INFINITY, f32::max);
                    (lo, hi)
                } else {
                    (quantile_of(&sample, ql), quantile_of(&sample, qh))
                };
                lohi = Some((lo, hi));
            }
        }
        if let Some(r) = opt(&s.opts, "range") {
            let a = r.to_arr()?;
            if a.len() != 2 {
                return err(format!("out {}: range must be [lo, hi]", s.name));
            }
            lohi = Some((a[0] as f32, a[1] as f32));
        }
        let invert = opt(&s.opts, "invert").map(|v| v.truthy()).transpose()?.unwrap_or(false);
        let gamma = opt(&s.opts, "gamma").map(|v| v.num()).transpose()?.unwrap_or(1.0) as f32;
        if lohi.is_some() || invert || gamma != 1.0 {
            let (lo, hi) = lohi.unwrap_or((0.0, 1.0));
            let d = (hi - lo).max(1e-9);
            frames = frames
                .iter()
                .map(|f| {
                    Rc::new(f.map(|v| {
                        let mut x = ((v - lo) / d).clamp(0.0, 1.0);
                        if gamma != 1.0 {
                            x = x.powf(1.0 / gamma);
                        }
                        if invert {
                            1.0 - x
                        } else {
                            x
                        }
                    }))
                })
                .collect();
        }
        let bits = cfg.bits.unwrap_or(opt(&s.opts, "bits").map(|v| v.num()).transpose()?.unwrap_or(8.0) as u8);
        let bits = if bits == 16 { 16 } else { 8 };
        // stats
        let f0 = &frames[0];
        let (mn, mx) = f0.min_max();
        let clip_lo = f0.data.iter().filter(|v| **v <= 0.0).count() as f64 / f0.data.len() as f64;
        let clip_hi = f0.data.iter().filter(|v| **v >= 1.0).count() as f64 / f0.data.len() as f64;
        let mut line = format!(
            "{:<10} {}x{}x{}{}  min {:.3} max {:.3} mean {:.3} std {:.3}",
            s.name, w, h, f0.c, if animated { format!(" x{}f", frames.len()) } else { String::new() }, mn, mx, f0.mean(), f0.std()
        );
        if clip_lo > 0.02 || clip_hi > 0.02 {
            line += &format!("  clipped {:.0}%/{:.0}%", clip_lo * 100.0, clip_hi * 100.0);
        }
        if wrap {
            let sr = seam_ratio(f0);
            line += &format!("  seam {:.2}{}", sr, if sr > 1.3 { " (VISIBLE SEAM?)" } else { "" });
        }
        if animated && frames.len() > 2 {
            let n = frames.len();
            let avg: f64 = (0..n - 1).map(|i| frame_diff(&frames[i], &frames[i + 1])).sum::<f64>() / (n - 1) as f64;
            let lp = frame_diff(&frames[n - 1], &frames[0]);
            let r = if avg > 1e-9 { lp / avg } else { 1.0 };
            line += &format!("  loop {:.2}{}", r, if r > 1.8 { " (LOOP POP?)" } else if avg < 1e-6 { " (STATIC)" } else { "" });
        }
        let mut files = Vec::new();
        // write main frames
        if animated && cfg.frames_dir {
            let fd = dir.join(&*s.name);
            std::fs::create_dir_all(&fd).map_err(|e| Error::new(format!("{e}")))?;
            write_frames(&frames, &fd, &s.name, bits)?;
            files.push(fd.clone());
        } else if !animated {
            let p = dir.join(format!("{}.png", s.name));
            write_png(f0, &p, bits)?;
            files.push(p);
        }
        processed.push(Processed { name: s.name.to_string(), frames: frames.clone(), bits, files: vec![] });
        // derived normal map
        if let Some(ns) = opt(&s.opts, "normal") {
            let strength = ns.num().map_err(|e| Error::new(format!("out {}: normal=strength must be a number ({})", s.name, e.msg)))? as f32;
            let gl = match opt(&s.opts, "convention") {
                Some(Value::Str(c)) if &**c == "gl" || &**c == "opengl" => true,
                Some(Value::Str(c)) if &**c == "dx" || &**c == "directx" => false,
                None => false,
                Some(v) => return err(format!("out {}: convention must be \"dx\" or \"gl\", got {v}", s.name)),
            };
            let nframes: Vec<Rc<Image>> = frames.iter().map(|f| Rc::new(normal_map(&if f.c == 1 { (**f).clone() } else { f.channel(0) }, strength, gl, wrap, w))).collect();
            let nname = format!("{}_normal", s.name);
            if animated && cfg.frames_dir {
                let fd = dir.join(&nname);
                std::fs::create_dir_all(&fd).map_err(|e| Error::new(format!("{e}")))?;
                write_frames(&nframes, &fd, &nname, 8)?;
                files.push(fd);
            } else if !animated {
                let p = dir.join(format!("{nname}.png"));
                write_png(&nframes[0], &p, 8)?;
                files.push(p);
            }
            processed.push(Processed { name: nname, frames: nframes, bits: 8, files: vec![] });
        }
        let names: Vec<String> = files.iter().map(|p| p.file_name().unwrap().to_string_lossy().to_string()).collect();
        if !names.is_empty() {
            line += &format!("  -> {}", names.join(", "));
        }
        report.push(line);
    }
    // atlases and gifs
    if animated {
        for p in processed.iter_mut() {
            if let Some(cols) = cfg.atlas {
                let n = p.frames.len();
                let cols = cols.max(1).min(n);
                let rows = n.div_ceil(cols);
                let mut cw = w;
                let mut ch = h;
                while cw * cols > cfg.atlas_max || ch * rows > cfg.atlas_max {
                    cw /= 2;
                    ch /= 2;
                }
                let c = p.frames[0].c;
                let mut at = Image::new(cw * cols, ch * rows, c);
                for (i, f) in p.frames.iter().enumerate() {
                    let small = downscale(f, cw, ch);
                    let (r, cc) = (i / cols, i % cols);
                    for y in 0..ch {
                        for x in 0..cw {
                            for k in 0..c {
                                at.data[(((r * ch + y) * at.w) + cc * cw + x) * c + k] = small.at(x, y, k);
                            }
                        }
                    }
                }
                let path = dir.join(format!("{}_atlas_{}x{}.png", p.name, cols, rows));
                write_png(&at, &path, p.bits)?;
                p.files.push(path.clone());
                report.push(format!("{:<10} atlas {}x{} cells of {}px -> {}", p.name, cols, rows, cw, path.file_name().unwrap().to_string_lossy()));
            }
            if cfg.gif {
                let path = dir.join(format!("{}.gif", p.name));
                write_gif(&p.frames, &path, wrap)?;
                report.push(format!("{:<10} gif preview -> {}", p.name, path.file_name().unwrap().to_string_lossy()));
            }
        }
    }
    if cfg.preview {
        let path = dir.join("preview.png");
        let refs: Vec<(&str, &Vec<Rc<Image>>)> = processed.iter().map(|p| (p.name.as_str(), &p.frames)).collect();
        write_preview(&refs, &path, cfg.preview_size, wrap)?;
        report.push(format!("preview    -> {}", path.display()));
    }
    Ok(report)
}

fn write_frames(frames: &[Rc<Image>], dir: &Path, name: &str, bits: u8) -> R<()> {
    use rayon::prelude::*;
    let refs: Vec<&Image> = frames.iter().map(|f| &**f).collect();
    refs.par_iter().enumerate().try_for_each(|(i, f)| write_png(f, &dir.join(format!("{}_{:03}.png", name, i)), bits))
}

fn to_rgb8(img: &Image) -> Vec<u8> {
    let mut out = Vec::with_capacity(img.w * img.h * 3);
    for p in 0..img.w * img.h {
        for k in 0..3 {
            let v = if img.c >= 3 { img.data[p * img.c + k] } else { img.data[p * img.c] };
            out.push((v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
        }
    }
    out
}

fn tiled2(img: &Image) -> Image {
    let (w, h, c) = (img.w, img.h, img.c);
    Image::from_fn_c(w * 2, h * 2, c, |x, y, out| {
        for k in 0..c {
            out[k] = img.at(x % w, y % h, k);
        }
    })
}

fn write_gif(frames: &[Rc<Image>], path: &Path, wrap: bool) -> R<()> {
    let side = 256usize;
    let (w0, h0) = (frames[0].w, frames[0].h);
    let s = (side as f64 / w0.max(h0) as f64).min(1.0);
    let (cw, ch) = (((w0 as f64 * s) as usize).max(1), ((h0 as f64 * s) as usize).max(1));
    let (gw, gh) = if wrap { (cw * 2, ch * 2) } else { (cw, ch) };
    let f = File::create(path).map_err(|e| Error::new(format!("can't write {}: {e}", path.display())))?;
    let mut enc = gif::Encoder::new(BufWriter::new(f), gw as u16, gh as u16, &[]).map_err(|e| Error::new(format!("gif: {e}")))?;
    enc.set_repeat(gif::Repeat::Infinite).map_err(|e| Error::new(format!("gif: {e}")))?;
    let gray = frames[0].c == 1;
    let pal: Vec<u8> = (0..=255u8).flat_map(|v| [v, v, v]).collect();
    for fr in frames {
        let small = downscale(fr, cw, ch);
        let img = if wrap { tiled2(&small) } else { small };
        let mut frame = if gray {
            let idx: Vec<u8> = img.data.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect();
            let mut f = gif::Frame::from_indexed_pixels(gw as u16, gh as u16, idx, None);
            f.palette = Some(pal.clone());
            f
        } else {
            let rgb = to_rgb8(&img);
            gif::Frame::from_rgb_speed(gw as u16, gh as u16, &rgb, 20)
        };
        frame.delay = 4;
        enc.write_frame(&frame).map_err(|e| Error::new(format!("gif: {e}")))?;
    }
    Ok(())
}

// ----------------------------------------------------------------------------- preview sheet

const FONT: &[(char, [u8; 7])] = &[
    ('0', [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E]), ('1', [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E]),
    ('2', [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F]), ('3', [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E]),
    ('4', [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02]), ('5', [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E]),
    ('6', [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E]), ('7', [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08]),
    ('8', [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E]), ('9', [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C]),
    ('A', [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11]), ('B', [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E]),
    ('C', [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E]), ('D', [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C]),
    ('E', [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F]), ('F', [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10]),
    ('G', [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F]), ('H', [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11]),
    ('I', [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E]), ('J', [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C]),
    ('K', [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11]), ('L', [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F]),
    ('M', [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11]), ('N', [0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11]),
    ('O', [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E]), ('P', [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10]),
    ('Q', [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D]), ('R', [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11]),
    ('S', [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E]), ('T', [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04]),
    ('U', [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E]), ('V', [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04]),
    ('W', [0x11, 0x11, 0x11, 0x15, 0x15, 0x15, 0x0A]), ('X', [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11]),
    ('Y', [0x11, 0x11, 0x11, 0x0A, 0x04, 0x04, 0x04]), ('Z', [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F]),
    ('_', [0, 0, 0, 0, 0, 0, 0x1F]), ('-', [0, 0, 0, 0x1F, 0, 0, 0]), ('.', [0, 0, 0, 0, 0, 0x0C, 0x0C]),
    (':', [0, 0x0C, 0x0C, 0, 0x0C, 0x0C, 0]), ('/', [0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x10]),
    ('=', [0, 0, 0x1F, 0, 0x1F, 0, 0]), ('(', [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02]), (')', [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08]),
];

fn draw_text(img: &mut Image, x0: usize, y0: usize, text: &str, val: f32) {
    let mut x = x0;
    for ch in text.chars() {
        let up = ch.to_ascii_uppercase();
        if let Some((_, g)) = FONT.iter().find(|(c, _)| *c == up) {
            for (row, bits) in g.iter().enumerate() {
                for col in 0..5 {
                    if bits & (0x10 >> col) != 0 {
                        let (px, py) = (x + col, y0 + row);
                        if px < img.w && py < img.h {
                            for k in 0..img.c {
                                img.data[(py * img.w + px) * img.c + k] = val;
                            }
                        }
                    }
                }
            }
        }
        x += 6;
    }
}

fn blit(dst: &mut Image, src: &Image, x0: usize, y0: usize) {
    for y in 0..src.h {
        for x in 0..src.w {
            let (dx, dy) = (x0 + x, y0 + y);
            if dx >= dst.w || dy >= dst.h {
                continue;
            }
            for k in 0..3 {
                let v = if src.c >= 3 { src.at(x, y, k) } else { src.at(x, y, 0) };
                dst.data[(dy * dst.w + dx) * 3 + k] = v;
            }
        }
    }
}

pub fn write_preview(items: &[(&str, &Vec<Rc<Image>>)], path: &Path, cell: usize, wrap: bool) -> R<()> {
    let label_h = 11;
    let pad = 4;
    let (w0, h0) = (items[0].1[0].w, items[0].1[0].h);
    let s = cell as f64 / w0.max(h0) as f64;
    let (cw, ch) = (((w0 as f64 * s) as usize).max(1), ((h0 as f64 * s) as usize).max(1));
    let animated = items[0].1.len() > 1;
    // columns per row: static -> image + 2x2 tiled (if wrap); animated -> 4 frames
    let ncols = if animated { 4 } else if wrap { 2 } else { 1 };
    // put two static outs per row when there are several, to keep the sheet compact
    let per_row = if !animated && items.len() > 1 { 2 } else { 1 };
    let rows = items.len().div_ceil(per_row);
    let row_w = ncols * (cw + pad);
    let sheet_w = per_row * row_w + pad;
    let sheet_h = rows * (ch + label_h + pad) + pad;
    let mut sheet = Image::filled(sheet_w, sheet_h, 3, &[0.12, 0.12, 0.13]);
    for (idx, (name, frames)) in items.iter().enumerate() {
        let r = idx / per_row;
        let cbase = (idx % per_row) * row_w + pad;
        let y0 = pad + r * (ch + label_h + pad);
        let label = if animated { format!("{name} (frames 0, 1/4, 1/2, 3/4)") } else if wrap { format!("{name}   + 2x2 tiled") } else { name.to_string() };
        draw_text(&mut sheet, cbase, y0 + 1, &label, 0.92);
        let yi = y0 + label_h;
        if animated {
            let n = frames.len();
            for k in 0..4 {
                let f = &frames[(k * n / 4).min(n - 1)];
                let small = downscale(f, cw, ch);
                blit(&mut sheet, &small, cbase + k * (cw + pad), yi);
            }
        } else {
            let small = downscale(&frames[0], cw, ch);
            blit(&mut sheet, &small, cbase, yi);
            if wrap {
                let half = downscale(&frames[0], cw / 2, ch / 2);
                let t = tiled2(&half);
                blit(&mut sheet, &t, cbase + cw + pad, yi);
            }
        }
    }
    write_png(&sheet, path, 8)
}

pub fn describe_value_line(name: &str, v: &Value) -> String {
    match v {
        Value::Img(i) => {
            let (lo, hi) = i.min_max();
            format!("{name}: {}x{}x{} min {} max {} mean {}", i.w, i.h, i.c, fmt_num(lo as f64), fmt_num(hi as f64), fmt_num(i.mean()))
        }
        v => format!("{name}: {v}"),
    }
}
