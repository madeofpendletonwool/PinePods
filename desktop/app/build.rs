//! Embeds every `translations/<lang>.json`, so adding a language is adding a file.

use std::env;
use std::fs;
use std::path::Path;

fn main() {
    let dir = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("translations");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut langs: Vec<_> = fs::read_dir(&dir)
        .expect("translations directory")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    langs.sort();
    let mut out = String::from("pub static LANGUAGES: &[(&str, &str)] = &[\n");
    for path in langs {
        let code = path.file_stem().unwrap().to_string_lossy();
        out.push_str(&format!(
            "    ({code:?}, include_str!({:?})),\n",
            path.display().to_string()
        ));
    }
    out.push_str("];\n");
    fs::write(
        Path::new(&env::var("OUT_DIR").unwrap()).join("translations.rs"),
        out,
    )
    .unwrap();
}
