// Built-in presets, embedded in the binary.
macro_rules! presets {
    ($($name:literal),* $(,)?) => {
        pub const PRESETS: &[(&str, &str)] = &[
            $(($name, include_str!(concat!("../presets/", $name, ".tex")))),*
        ];
    };
}

presets!("example", "boiling", "wood", "tree_branches", "water", "dirt", "rock", "cobblestone", "bricks", "marble", "metal", "rust", "skin", "flesh", "scales", "bark", "fabric", "sand", "lava", "clouds", "ice", "concrete", "leather", "terrain", "tiles", "asphalt", "snow");

pub fn get(name: &str) -> Option<&'static str> {
    PRESETS.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
}

pub fn names() -> Vec<&'static str> {
    PRESETS.iter().map(|(n, _)| *n).collect()
}

/// First comment line of a preset = its one-line description.
pub fn describe(src: &str) -> String {
    src.lines()
        .find(|l| l.trim_start().starts_with('#'))
        .map(|l| l.trim_start().trim_start_matches('#').trim().to_string())
        .unwrap_or_default()
}
