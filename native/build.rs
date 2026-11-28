use std::{env, fs, path::PathBuf};
fn main() {
    let source = PathBuf::from("src/extension-compat/builtin");
    println!("cargo:rerun-if-changed={}", source.display());
    let mut files = fs::read_dir(&source)
        .expect("Pi adapter declarations")
        .map(|e| e.expect("adapter file").path())
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().ends_with(".adapter.json"))
        })
        .collect::<Vec<_>>();
    files.sort();
    let declarations = files
        .iter()
        .map(|p| fs::read_to_string(p).expect("Read adapter"))
        .collect::<Vec<_>>()
        .join(",\n");
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("pi-desktop-adapters.json"),
        format!("[{declarations}]"),
    )
    .expect("Embed Pi adapters");
}
