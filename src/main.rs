#![allow(dead_code)]
mod ast;
mod builtins;
mod docs;
mod error;
mod image;
mod interp;
mod lexer;
mod noise;
mod output;
mod parser;
mod presets;
mod program;
mod value;
#[cfg(test)]
mod tests;

use error::Error;
use program::{Override, RunConfig};
use std::path::PathBuf;
use std::process::ExitCode;

struct Cli {
    cmd: String,
    target: Option<String>,
    cfg: RunConfig,
    out_dir: Option<PathBuf>,
    out: output::OutCfg,
    count: usize,
}

fn usage_err(msg: &str) -> Error {
    Error::new(msg.to_string()).hint("run `texgen help` for usage")
}

fn parse_args() -> Result<Cli, Error> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut cli = Cli {
        cmd: String::new(),
        target: None,
        cfg: RunConfig { timeout: 600, ..Default::default() },
        out_dir: None,
        out: output::OutCfg { bits: None, atlas: None, atlas_max: 4096, gif: false, preview: true, preview_size: 256, only: None, frames_dir: true },
        count: 1,
    };
    let mut i = 0;
    let need = |i: &mut usize, flag: &str| -> Result<String, Error> {
        *i += 1;
        args.get(*i).cloned().ok_or_else(|| usage_err(&format!("{flag} needs a value")))
    };
    let num = |s: String, flag: &str| -> Result<f64, Error> { s.parse::<f64>().map_err(|_| usage_err(&format!("{flag}: '{s}' is not a number"))) };
    while i < args.len() {
        let a = args[i].clone();
        match a.as_str() {
            "-o" | "--out" => cli.out_dir = Some(PathBuf::from(need(&mut i, &a)?)),
            "--size" | "-s" => cli.cfg.size = Some(num(need(&mut i, &a)?, &a)? as usize),
            "--width" => cli.cfg.width = Some(num(need(&mut i, &a)?, &a)? as usize),
            "--height" => cli.cfg.height = Some(num(need(&mut i, &a)?, &a)? as usize),
            "--seed" => cli.cfg.seed = Some(num(need(&mut i, &a)?, &a)? as u64),
            "-p" | "--param" | "--set" => {
                let kv = need(&mut i, &a)?;
                let (k, v) = kv.split_once('=').ok_or_else(|| usage_err("-p expects name=value"))?;
                cli.cfg.params.push((k.trim().to_string(), Override::Text(v.trim().to_string())));
            }
            "--variant" => cli.cfg.variant = Some(need(&mut i, &a)?),
            "--vary" => cli.cfg.vary = num(need(&mut i, &a)?, &a)?,
            "--frames" => cli.cfg.frames = Some(num(need(&mut i, &a)?, &a)? as usize),
            "--bits" => cli.out.bits = Some(num(need(&mut i, &a)?, &a)? as u8),
            "--atlas" => cli.out.atlas = Some(num(need(&mut i, &a)?, &a)? as usize),
            "--atlas-max" => cli.out.atlas_max = num(need(&mut i, &a)?, &a)? as usize,
            "--gif" => cli.out.gif = true,
            "--no-preview" => cli.out.preview = false,
            "--no-frames" => cli.out.frames_dir = false,
            "--preview-size" => cli.out.preview_size = num(need(&mut i, &a)?, &a)?.clamp(32.0, 1024.0) as usize,
            "--only" => cli.out.only = Some(need(&mut i, &a)?.split(',').map(|s| s.trim().to_string()).collect()),
            "--count" => cli.count = num(need(&mut i, &a)?, &a)?.clamp(1.0, 1000.0) as usize,
            "--timeout" => cli.cfg.timeout = num(need(&mut i, &a)?, &a)? as u64,
            "--profile" => cli.cfg.profile = true,
            "-q" | "--quiet" => cli.cfg.quiet = true,
            "-h" | "--help" => cli.cmd = "help".into(),
            _ if a.starts_with('-') && a.len() > 1 => return Err(usage_err(&format!("unknown option '{a}'"))),
            _ => {
                if cli.cmd.is_empty() {
                    cli.cmd = a;
                } else if cli.target.is_none() {
                    cli.target = Some(a);
                } else {
                    return Err(usage_err(&format!("unexpected argument '{a}'")));
                }
            }
        }
        i += 1;
    }
    Ok(cli)
}

fn main() -> ExitCode {
    let cli = match parse_args() {
        Ok(c) => c,
        Err(e) => {
            eprint!("{}", e.render("", "texgen"));
            return ExitCode::from(2);
        }
    };
    match cli.cmd.as_str() {
        "" | "help" => {
            print!("{}", docs::CLI);
            ExitCode::SUCCESS
        }
        "doc" | "docs" => {
            print!("{}", docs::doc(cli.target.as_deref()));
            ExitCode::SUCCESS
        }
        "list" => {
            for (name, src) in presets::PRESETS {
                let mut line = format!("{:<16} {}", name, presets::describe(src));
                if let Ok(prog) = program::load(name, None) {
                    let vs: Vec<String> = prog
                        .stmts
                        .iter()
                        .filter_map(|s| if let ast::StmtKind::Variant { name, .. } = &s.kind { Some(name.to_string()) } else { None })
                        .collect();
                    if !vs.is_empty() {
                        line += &format!("\n{:<16}   variants: {}", "", vs.join(", "));
                    }
                }
                println!("{line}");
            }
            ExitCode::SUCCESS
        }
        "show" => match cli.target.as_deref().and_then(presets::get) {
            Some(src) => {
                print!("{src}");
                ExitCode::SUCCESS
            }
            None => {
                eprintln!("error: unknown preset (see `texgen list`)");
                ExitCode::from(1)
            }
        },
        "params" => with_program(&cli, |prog, cli| {
            let prep = program::prepare(prog, &cli.cfg)?;
            println!("{} ({}x{}, wrap={}, frames={}, seed={})", prog.name, prep.canvas.w, prep.canvas.h, prep.canvas.wrap, prep.canvas.frames, prep.seed);
            for p in &prep.params {
                let mut s = format!("  {:<18} {:<5} = {}", p.name, p.ty, p.value);
                if let (Some(lo), Some(hi)) = (p.lo, p.hi) {
                    s += &format!("  in {}..{}", value::fmt_num(lo), value::fmt_num(hi));
                }
                if let Some(c) = &p.choices {
                    let opts: Vec<String> = c.iter().map(|v| format!("{v}")).collect();
                    s += &format!("  in [{}]", opts.join(", "));
                }
                if p.fixed {
                    s += "  fixed";
                }
                if let Some(d) = &p.doc {
                    s += &format!("  # {d}");
                }
                println!("{s}");
            }
            if !prep.variants.is_empty() {
                println!("variants:");
                for (n, d) in &prep.variants {
                    println!("  {:<18} {}", n, d.as_deref().unwrap_or(""));
                }
            }
            Ok(())
        }),
        "check" => with_program(&cli, |prog, cli| {
            let mut cfg = cli.cfg.clone();
            cfg.size = Some(cfg.size.unwrap_or(96).min(256));
            cfg.width = None;
            cfg.height = None;
            let prep = program::prepare(prog, &cfg)?;
            let mut prep2 = prep;
            prep2.canvas.frames = prep2.canvas.frames.min(2);
            cfg.quiet = true;
            let res = program::run(prog, &prep2, &cfg)?;
            let outs: Vec<String> = res
                .outs
                .iter()
                .map(|o| match &o.frames[0] {
                    value::Value::Img(i) => {
                        let (lo, hi) = i.min_max();
                        format!("{} [{}ch {:.3}..{:.3}{}]", o.name, i.c, lo, hi, if i.has_nan() { " NaN!" } else { "" })
                    }
                    v => format!("{} [{}]", o.name, v),
                })
                .collect();
            println!("ok: {} params, outs: {} ({:.2}s at {}px)", prep2.params.len(), outs.join(", "), res.elapsed.as_secs_f64(), prep2.canvas.w);
            Ok(())
        }),
        "run" | "render" => with_program(&cli, |prog, cli| {
            let base_dir = cli.out_dir.clone().unwrap_or_else(|| PathBuf::from("out").join(&prog.name));
            let base_seed = cli.cfg.seed;
            for k in 0..cli.count {
                let mut cfg = cli.cfg.clone();
                if cli.count > 1 || base_seed.is_some() {
                    let s0 = base_seed.unwrap_or(1);
                    cfg.seed = Some(s0 + k as u64);
                }
                let prep = program::prepare(prog, &cfg)?;
                for w in &prep.warnings {
                    eprintln!("warning: {w}");
                }
                let dir = if cli.count > 1 { base_dir.join(format!("seed_{}", prep.seed)) } else { base_dir.clone() };
                if !cfg.quiet {
                    let vtxt = prep.variant.as_ref().map(|v| format!(" variant={v}")).unwrap_or_default();
                    eprintln!("{} {}x{}{} seed={}{}", prog.name, prep.canvas.w, prep.canvas.h, if prep.canvas.frames > 1 { format!(" frames={}", prep.canvas.frames) } else { String::new() }, prep.seed, vtxt);
                }
                let res = program::run(prog, &prep, &cfg)?;
                let report = output::write_all(&res, &dir, &cli.out, prep.canvas.wrap)?;
                for l in &report {
                    println!("{l}");
                }
                let extra = if prep.canvas.frames > 1 { format!(" ({} of {} statements per frame)", res.td_count, prog.stmts.len()) } else { String::new() };
                println!("done in {:.2}s{} -> {}", res.elapsed.as_secs_f64(), extra, dir.display());
                if cfg.profile {
                    println!("profile (slowest statements):");
                    for (s, d, n) in res.profile.iter().take(12) {
                        println!("  {:>8.3}s  x{:<4} {}", d.as_secs_f64(), n, s);
                    }
                }
            }
            Ok(())
        }),
        other => {
            eprintln!("error: unknown command '{other}'\n");
            print!("{}", docs::CLI);
            ExitCode::from(2)
        }
    }
}

fn with_program(cli: &Cli, f: impl Fn(&program::Program, &Cli) -> Result<(), Error>) -> ExitCode {
    let Some(target) = &cli.target else {
        eprintln!("error: missing file or preset name");
        return ExitCode::from(2);
    };
    let prog = match program::load(target, None) {
        Ok(p) => p,
        Err(e) => {
            let src = std::fs::read_to_string(target).ok().or_else(|| presets::get(target.trim_end_matches(".tex")).map(|s| s.to_string())).unwrap_or_default();
            eprint!("{}", e.render(&src, e.file.as_deref().unwrap_or(target)));
            return ExitCode::from(1);
        }
    };
    match f(&prog, cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let src = if e.file.is_none() || e.file.as_deref() == Some(prog.file.as_str()) { prog.src.as_str() } else { "" };
            eprint!("{}", e.render(src, &prog.file));
            ExitCode::from(1)
        }
    }
}
