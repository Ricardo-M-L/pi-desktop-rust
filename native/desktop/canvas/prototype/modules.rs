use super::Input;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use oxc_allocator::Allocator;
use oxc_codegen::Codegen;
use oxc_diagnostics::Diagnostics;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::{SourceType, Span};
use oxc_syntax::module_record::ImportImportName;
use oxc_transformer::{TransformOptions, Transformer};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

fn normalize(path: &str) -> Result<String> {
    let unix = path.replace('\\', "/");
    let mut parts = Vec::new();
    for part in unix.split('/') {
        match part {
            "" | "." => (),
            ".." => {
                ensure!(
                    parts.pop().is_some(),
                    "Virtual import leaves the prototype: {path}"
                );
            }
            _ => parts.push(part),
        }
    }
    Ok(parts.join("/"))
}

fn error_at(diags: &Diagnostics, file: &str, source: &str) -> Result<()> {
    if let Some(d) = diags.errors().next() {
        let pos = d
            .labels
            .first()
            .map(|l| l.offset() as usize)
            .unwrap_or(0)
            .min(source.len());
        let before = &source[..source.floor_char_boundary(pos)];
        let line = before.bytes().filter(|b| *b == b'\n').count() + 1;
        let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
        bail!("{file}:{line}:{column}: {}", d.message);
    }
    Ok(())
}

struct Bundle {
    paths: BTreeMap<String, String>,
    imports: BTreeMap<String, String>,
    icons: BTreeSet<String>,
    all_icons: bool,
}

impl Bundle {
    fn resolve(&self, file: &str, spec: &str) -> Result<String> {
        if !spec.starts_with('.') && !spec.starts_with('/') {
            ensure!(
                spec == "lucide-react" || self.imports.contains_key(spec),
                "{file}: unsupported offline import {spec:?}"
            );
            return Ok(spec.into());
        }
        let parent = file.rsplit_once('/').map_or("", |(dir, _)| dir);
        let path = if spec.starts_with('/') || parent.is_empty() {
            normalize(spec)?
        } else {
            normalize(&format!("{parent}/{spec}"))?
        };
        for base in [&path[..], &format!("{path}/index")] {
            for ext in ["", ".tsx", ".ts", ".jsx", ".js", ".mjs", ".css", ".json"] {
                if let Some(id) = self.paths.get(&format!("{base}{ext}")) {
                    return Ok(id.clone());
                }
            }
        }
        bail!("{file}: cannot find virtual module {spec:?}")
    }

    fn compile(&mut self, file: &str, src: &str) -> Result<String> {
        if file.ends_with(".css") {
            return Ok(format!(
                "const s=document.createElement('style');s.textContent={};document.head.append(s);",
                serde_json::to_string(src)?
            ));
        }
        if file.ends_with(".json") {
            let value: serde_json::Value =
                serde_json::from_str(src).with_context(|| format!("{file}: invalid JSON"))?;
            return Ok(format!("export default {value};"));
        }
        let alloc = Allocator::default();
        let ty = match file.rsplit('.').next() {
            Some("ts") => SourceType::ts(),
            Some("jsx" | "js" | "mjs") => SourceType::jsx(),
            _ => SourceType::tsx(),
        };
        let parsed = Parser::new(&alloc, src, ty).parse();
        error_at(&parsed.diagnostics, file, src)?;
        let mut program = parsed.program;
        let semantic = SemanticBuilder::new().with_enum_eval(true).build(&program);
        error_at(&semantic.diagnostics, file, src)?;
        let options = TransformOptions::default();
        let transformed = Transformer::new(&alloc, Path::new(file), &options)
            .build_with_scoping(semantic.semantic.into_scoping(), &mut program);
        error_at(&transformed.diagnostics, file, src)?;
        let mut code = Codegen::new().build(&program).code;
        // Resolve the actual emitted imports after Oxc has erased type-only dependencies
        // and inserted the JSX runtime. Native ESM preserves cycles and live bindings.
        let output = Parser::new(&alloc, &code, SourceType::mjs()).parse();
        error_at(&output.diagnostics, file, &code)?;
        let rec = output.module_record;
        let mut edits = Vec::<(Span, String)>::new();
        for (name, refs) in &rec.requested_modules {
            let id = self.resolve(file, name.as_str())?;
            if id != name.as_str() {
                for item in refs {
                    edits.push((item.span, serde_json::to_string(&id)?));
                }
            }
        }
        for dynamic in &rec.dynamic_imports {
            let literal = dynamic.module_request.source_text(&code);
            // Codegen emits JSON-compatible double quotes for ordinary import strings.
            let spec: String = serde_json::from_str(literal).with_context(|| {
                format!("{file}: dynamic import needs a literal offline module name")
            })?;
            let resolved = self.resolve(file, &spec)?;
            edits.push((dynamic.module_request, serde_json::to_string(&resolved)?));
        }
        for item in &rec.import_entries {
            if item.module_request.name.as_str() == "lucide-react" {
                match &item.import_name {
                    ImportImportName::Name(n) => {
                        self.icons.insert(n.name.as_str().to_owned());
                    }
                    _ => self.all_icons = true,
                }
            }
        }
        for item in &rec.indirect_export_entries {
            if item
                .module_request
                .as_ref()
                .is_some_and(|m| m.name == "lucide-react")
            {
                self.all_icons = true;
            }
        }
        if rec.star_export_entries.iter().any(|e| {
            e.module_request
                .as_ref()
                .is_some_and(|m| m.name == "lucide-react")
        }) {
            self.all_icons = true;
        }
        edits.sort_unstable_by_key(|(s, _)| std::cmp::Reverse(s.start));
        for (span, to) in edits {
            code.replace_range(span.start as usize..span.end as usize, &to);
        }
        Ok(code)
    }

    fn icons(&self) -> String {
        let mut code = String::from(include_str!("icon.js"));
        let mut missing = self.icons.clone();
        for line in include_str!("vendor/icons.txt").lines() {
            let Some((aliases, nodes)) = line.split_once('\t') else {
                continue;
            };
            let mut first = None;
            for name in aliases
                .split(',')
                .filter(|n| self.all_icons || self.icons.contains(*n))
            {
                missing.remove(name);
                if let Some(existing) = first {
                    code.push_str(&format!("export {{ {existing} as {name} }};\n"));
                } else {
                    code.push_str(&format!("export const {name}=icon('{name}',{nodes});\n"));
                    first = Some(name);
                }
            }
        }
        for name in missing {
            if name.starts_with(|c: char| c.is_ascii_uppercase())
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                code.push_str(&format!(
                    "export const {name}=icon('{name}',[['circle',{{cx:12,cy:12,r:9}}]]);\n"
                ));
            }
        }
        code
    }
}

fn url(js: &str) -> String {
    format!("data:text/javascript;base64,{}", STANDARD.encode(js))
}

pub(super) fn append(input: &Input, doc: &mut String) -> Result<()> {
    let builtins: BTreeMap<String, String> =
        serde_json::from_str(include_str!("vendor/packages.json"))?;
    let mut bundle = Bundle {
        paths: BTreeMap::new(),
        imports: builtins
            .into_iter()
            .map(|(name, js)| (name, url(&js)))
            .collect(),
        icons: BTreeSet::new(),
        all_icons: false,
    };
    // filePath identifies a monitored project file. The files map is rooted at the main
    // module's directory, and never resolves against the process filesystem.
    let main = input
        .file
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("App.tsx");
    let mut inputs = Vec::new();
    for (i, (path, src)) in input.files.iter().enumerate() {
        let path = normalize(path)?;
        ensure!(
            path != main && !path.is_empty() && !bundle.paths.contains_key(&path),
            "Duplicate or empty virtual module: {path}"
        );
        let id = format!("pi-local-{i}");
        bundle.paths.insert(path.clone(), id.clone());
        inputs.push((path, id, src.as_str()));
    }
    bundle.paths.insert(main.into(), "pi-prototype-main".into());
    inputs.push((
        main.into(),
        "pi-prototype-main".into(),
        input.source.as_str(),
    ));
    for (path, id, src) in inputs {
        let code = bundle.compile(&path, src)?;
        bundle.imports.insert(id, url(&code));
    }
    if !bundle.icons.is_empty() || bundle.all_icons {
        bundle
            .imports
            .insert("lucide-react".into(), url(&bundle.icons()));
    }
    doc.push_str("<script>");
    doc.push_str(include_str!("vendor/runtime.js"));
    doc.push_str("</script><script type=\"importmap\">");
    doc.push_str(
        &serde_json::to_string(&serde_json::json!({"imports":bundle.imports}))?
            .replace('<', "\\u003c"),
    );
    doc.push_str("</script><script type=\"module\">");
    doc.push_str(include_str!("mount.js"));
    doc.push_str("</script>");
    Ok(())
}
