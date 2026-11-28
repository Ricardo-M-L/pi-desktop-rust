use super::{Adapter, Catalog, panel::ConfigPanel, strings};
use crate::{
    app::{App, Dock},
    preferences::Section,
};
use anyhow::{Context, Result};
use eframe::egui;
use serde_json::json;

struct Declaration<'a> {
    adapter: &'a Adapter,
    command: &'a str,
    behavior: &'a str,
}

impl Catalog {
    fn resolve(&self, token: &str) -> Option<Declaration<'_>> {
        let mut best: Option<Declaration<'_>> = None;
        for adapter in &self.items {
            let slash = adapter.data["slash"].as_object();
            for cmd in strings(&adapter.data["match"]["commands"])
                .chain(slash.into_iter().flat_map(|m| m.keys().map(String::as_str)))
            {
                let behavior = slash
                    .and_then(|m| m.get(cmd))
                    .and_then(|v| v.as_str())
                    .unwrap_or("notify");
                if token == cmd {
                    return Some(Declaration {
                        adapter,
                        command: cmd,
                        behavior,
                    });
                }
                let sticky = token
                    .strip_prefix(cmd)
                    .and_then(|s| s.as_bytes().first())
                    .is_some_and(|&b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
                if sticky && best.as_ref().is_none_or(|r| r.command.len() < cmd.len()) {
                    best = Some(Declaration {
                        adapter,
                        command: cmd,
                        behavior,
                    });
                }
            }
        }
        best
    }
}

impl App {
    pub(crate) fn adapter_slash(
        &mut self,
        chat: usize,
        line: &str,
        ctx: &egui::Context,
    ) -> Result<bool> {
        let (token, args) = line
            .split_once(char::is_whitespace)
            .map(|(t, a)| (t, a.trim()))
            .unwrap_or((line, ""));
        let Some(route) = self.adapters.resolve(token) else {
            return Ok(false);
        };
        match route.behavior {
            "config-page" if args.is_empty() => {
                self.preferences.adapter = Some(ConfigPanel::open(
                    route.adapter.clone(),
                    &self.paths,
                    &self.chats[chat].root,
                ));
                self.preferences.section = Section::Adapters;
                self.settings = true;
            }
            "open-panel" => {
                let panel = route.adapter.data["slashPanels"][route.command]
                    .as_str()
                    .or(route.adapter.data["sidePanel"]["panelId"].as_str())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("adapter:{}", route.adapter.id()));
                match Dock::from_panel_id(&panel) {
                    Dock::Adapter(_) => self.open_adapter_panel(&panel)?,
                    dock => self.open_dock(dock)?,
                }
            }
            "notify" | "execute" | "config-page" => {
                let name = token.strip_prefix('/').context("Invalid slash command")?;
                let payload = self.chats[chat].composer_payload(&self.paths)?;
                let expanded_args = payload
                    .trim()
                    .split_once(char::is_whitespace)
                    .map(|(_, args)| args.trim())
                    .unwrap_or("");
                self.command(
                    json!({"type":"desktop_invoke_extension","name":name,"args":expanded_args}),
                    ctx,
                )?;
                self.chats[chat].sent.push(payload);
                self.chats[chat].history_input = None;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn adapter_routes_prefer_exact_then_longest_sticky_and_preserve_skill_namespaces() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::load(dir.path(), None);
        let r = catalog.resolve("/quality").unwrap();
        assert_eq!(r.behavior, "config-page");
        assert_eq!(r.adapter.id(), "pi-quality");
        assert_eq!(
            catalog.resolve("/context").unwrap().adapter.data["slashPanels"]["/context"],
            "context"
        );
        assert_eq!(catalog.resolve("/goalABC").unwrap().command, "/goal");
        assert!(catalog.resolve("/goal:other").is_none());
        assert!(catalog.resolve("/skill:custom").is_none());
        assert_eq!(
            catalog.resolve("/skill:enable").unwrap().command,
            "/skill:enable"
        );
        assert_eq!(
            catalog.resolve("/search-model2").unwrap().command,
            "/search-model"
        );
        assert!(catalog.resolve("/nothing-at-all").is_none());
    }
}
