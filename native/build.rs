use std::{env, fs, path::PathBuf};
fn settings_search() {
    use serde_json::Value;
    use std::fmt::Write;
    let mut table = String::from("&[\n");
    let mut pi_labels = String::from("match (language, key) {\n");
    let mut routing = String::from("match (language, key) {\n");
    let mut extensions = String::from("match (language, key) {\n");
    let mut navigation = String::from("match (language, key) {\n");
    fn strings(table: &mut String, lang: &str, path: &str, value: &Value) {
        if let Some(text) = value.as_str() {
            writeln!(table, "({lang:?}, {path:?}) => {text:?},").unwrap();
        } else if let Some(object) = value.as_object() {
            for (k, v) in object { strings(table, lang, &format!("{path}.{k}"), v); }
        }
    }
    for lang in ["en", "zh", "ru"] {
        let locale = PathBuf::from("src/renderer/src/locales").join(lang);
        let load = |name: &str| -> Value {
            let path = locale.join(name);
            println!("cargo:rerun-if-changed={}", path.display());
            serde_json::from_slice(&fs::read(path).expect("Read upstream translations"))
                .expect("Parse upstream translations")
        };
        let settings = load("settings.json");
        let common = load("common.json");
        for group in ["commandPalette", "shortcuts", "attention", "panel"] {
            strings(&mut navigation, lang, group, &common[group]);
        }
        strings(&mut navigation, lang, "branches.palette", &common["branches"]["palette"]);
        strings(&mut navigation, lang, "sidebar.settings", &common["sidebar"]["settings"]);
        strings(&mut navigation, lang, "sidebar.newSessionDraft", &common["sidebar"]["newSessionDraft"]);
        for (key, value) in load("timeline.json").as_object().expect("Timeline translations") {
            if key.starts_with("tree") || key.starts_with("fork") {
                strings(&mut navigation, lang, key, value);
            }
        }
        for (key, value) in settings["pi"].as_object().expect("Pi settings translations") {
            if let Some(text) = value.as_str() {
                writeln!(pi_labels, "({lang:?}, {key:?}) => {text:?},").unwrap();
            }
        }
        for (key, value) in settings["routing"].as_object().expect("routing translations") {
            writeln!(routing, "({lang:?}, {key:?}) => {:?},", value.as_str().expect("routing label")).unwrap();
        }
        for (key, value) in settings["extensions"].as_object().expect("extension translations") {
            if let Some(text) = value.as_str() {
                writeln!(extensions, "({lang:?}, {key:?}) => {text:?},").unwrap();
            }
        }
        for page in [
            "general",
            "appearance",
            "rightPanels",
            "mobile",
            "usage",
            "pi",
            "models",
            "routing",
            "voice",
            "skills",
            "prompts",
            "extensions",
            "mcp",
            "adapters",
        ] {
            let label = settings["nav"][page]
                .as_str()
                .expect("Translated settings navigation item");
            let mut words = format!("{page} {label} {}", settings[page]).to_lowercase();
            if page == "general" {
                words.push_str(&common["shortcuts"].to_string().to_lowercase());
            }
            let title = settings[page]["title"].as_str().unwrap_or(label);
            let description = match (page, lang) {
                ("mobile", "en") => "Pair your phone on the local network to read saved conversations from the workspaces you share.",
                ("mobile", "zh") => "在同一局域网内配对手机，查看你所共享工作区的已保存会话。",
                ("mobile", "ru") => "Сопрягите телефон в локальной сети, чтобы читать сохранённые чаты выбранных рабочих областей.",
                _ => settings[page]["description"].as_str().unwrap_or(""),
            };
            writeln!(table, "Page {{ lang:{lang:?}, key:{page:?}, label:{label:?}, title:{title:?}, description:{description:?}, terms:{words:?} }},").unwrap();
        }
    }
    pi_labels.push_str("_ => key, }");
    extensions.push_str("_ => key, }");
    fs::write(PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("extension-labels.rs"), extensions)
        .expect("Write extension installer translations");
    navigation.push_str("_ => key,\n}");
    fs::write(PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("navigation-labels.rs"), navigation)
        .expect("Write navigation translations");
    fs::write(PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("pi-settings-labels.rs"), pi_labels)
        .expect("Write native Pi settings translations");
    routing.push_str("_ => key, }");
    fs::write(PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("routing-labels.rs"), routing)
        .expect("Write native model routing translations");
    table.push(']');
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("settings-search.rs"),
        table,
    )
    .expect("Write native settings search index");
}

fn main() {
    settings_search();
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
