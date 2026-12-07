// cargo test --release
use crate::program::{self, RunConfig};
use crate::value::Value;

fn run_src(src: &str, size: usize) -> program::RunResult {
    let stmts = crate::parser::parse(src).expect("parse");
    let prog = program::Program { name: "t".into(), file: "t".into(), src: src.into(), stmts, base_dir: None };
    let cfg = RunConfig { size: Some(size), quiet: true, timeout: 60, ..Default::default() };
    let prep = program::prepare(&prog, &cfg).expect("prepare");
    program::run(&prog, &prep, &cfg).expect("run")
}

fn num_out(r: &program::RunResult, name: &str) -> f64 {
    match &r.outs.iter().find(|o| &*o.name == name).unwrap().frames[0] {
        Value::Num(n) => *n,
        v => panic!("expected number, got {}", v.describe()),
    }
}

#[test]
fn precedence() {
    let r = run_src("out a = 1 + 2 * 3 - 2 ^ 3 ^ 0 * 4 / 2\nout b = -2 ^ 2\nout c = 7 % 3 + (1 < 2 and 3 > 2)", 16);
    assert_eq!(num_out(&r, "a"), 1.0 + 6.0 - 4.0); // 2^(3^0) = 2
    assert_eq!(num_out(&r, "b"), -4.0);
    assert_eq!(num_out(&r, "c"), 2.0);
}

#[test]
fn noise_is_periodic() {
    // sampling at u and u + 1 must give identical values for every noise type
    // (each call draws its own seed unless pinned, so pin seed=1)
    let src = "out a = fbm(0.3, 0.7, freq=[5, 3], octaves=4, seed=1) - fbm(1.3, 1.7, freq=[5, 3], octaves=4, seed=1)
out b = voronoi(0.21, 0.9, freq=7, seed=1).f1 - voronoi(1.21, 0.9, freq=7, seed=1).f1
out c = fbm(0.4, 0.2, freq=4, z=0.25, zfreq=2, seed=1) - fbm(0.4, 0.2, freq=4, z=1.25, zfreq=2, seed=1)
out d = fbm(0.4, 0.2, freq=6, kind=\"ridged\", seed=1) - fbm(-0.6, 2.2, freq=6, kind=\"ridged\", seed=1)";
    let r = run_src(src, 64);
    for n in ["a", "b", "c", "d"] {
        assert!(num_out(&r, n).abs() < 1e-5, "{n} not periodic: {}", num_out(&r, n));
    }
}

#[test]
fn all_presets_render() {
    for (name, _) in crate::presets::PRESETS {
        let prog = program::load(name, None).unwrap();
        let cfg = RunConfig { size: Some(64), frames: Some(2), quiet: true, timeout: 60, ..Default::default() };
        let prep = program::prepare(&prog, &cfg).unwrap_or_else(|e| panic!("{name}: {e}"));
        let res = program::run(&prog, &prep, &cfg).unwrap_or_else(|e| panic!("{name}: {e}"));
        for o in &res.outs {
            if let Value::Img(i) = &o.frames[0] {
                assert!(!i.has_nan(), "{name}.{} has NaN", o.name);
            }
        }
    }
}

#[test]
fn errors_point_at_source() {
    let stmts = crate::parser::parse("h = fbm(freq=4, octavs=3)\nout h = h").unwrap();
    let prog = program::Program { name: "t".into(), file: "t".into(), src: String::new(), stmts, base_dir: None };
    let cfg = RunConfig { size: Some(16), quiet: true, timeout: 10, ..Default::default() };
    let prep = program::prepare(&prog, &cfg).unwrap();
    let e = program::run(&prog, &prep, &cfg).err().expect("should fail");
    assert!(e.msg.contains("octavs"));
    assert_eq!(e.span.unwrap().line, 1);
}
