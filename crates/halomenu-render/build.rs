use std::env;
use std::fs;
use std::io::Write;
use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let icon_dir = manifest_dir.join("../../assets/icons/tabler");
    println!("cargo:rerun-if-changed={}", icon_dir.display());

    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    let rd = fs::read_dir(&icon_dir).unwrap_or_else(|e| {
        panic!(
            "Failed to read Tabler icon dir {}: {e}",
            icon_dir.display()
        )
    });
    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("svg") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        entries.push((format!("tb-{stem}"), path));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let out_path = out_dir.join("tabler_icons.rs");
    let mut f = fs::File::create(&out_path).expect("create tabler_icons.rs");

    writeln!(
        f,
        "/// Embedded Tabler Icons v3.61.0 (`assets/icons/tabler`, MIT License, Tabler Icons)."
    )
    .unwrap();
    writeln!(f, "pub const EMBEDDED_ICON_NAMES: &[&str] = &[").unwrap();
    for (name, _) in &entries {
        writeln!(f, "    {name:?},").unwrap();
    }
    writeln!(f, "];\n").unwrap();

    writeln!(
        f,
        "pub(crate) fn lookup_tabler_svg(name: &str) -> Option<&'static [u8]> {{"
    )
    .unwrap();
    writeln!(f, "    match name {{").unwrap();
    for (name, path) in &entries {
        let abs = fs::canonicalize(path).unwrap_or_else(|_| path.clone());
        writeln!(f, "        {name:?} => Some(include_bytes!({abs:?})),").unwrap();
    }
    writeln!(f, "        _ => None,").unwrap();
    writeln!(f, "    }}").unwrap();
    writeln!(f, "}}").unwrap();
}
