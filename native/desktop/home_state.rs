//! Display state for unbound conversations. Reading a preference never starts the SDK.
use crate::storage;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct HomeState {
    last_model: String,
    pub(crate) temp_chats_open: bool,
    #[serde(skip)]
    default_model: String,
    #[serde(skip)]
    thinking_bindings: serde_json::Map<String, Value>,
    #[serde(skip)]
    catalog: Option<crate::latest::Latest<usize, (usize, Vec<(String, String)>)>>,
}

fn model(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty()
        && !["undefined", "null", "none"]
            .iter()
            .any(|v| value.eq_ignore_ascii_case(v)))
    .then_some(value)
}

fn chip(value: &str) -> &str {
    match value.split_once('/') {
        Some((provider, "" | "undefined")) => provider,
        Some((_, id)) => id,
        None => value,
    }
}

impl HomeState {
    pub(crate) fn imported(shell: &Value, temp_chats_open: bool) -> Self {
        Self {
            last_model: shell["state"]["lastModel"]
                .as_str()
                .and_then(model)
                .unwrap_or_default()
                .into(),
            temp_chats_open,
            ..Default::default()
        }
    }

    pub(crate) fn reload(&mut self, path: &Path) {
        let mut settings = storage::read_object(path).unwrap_or_default();
        self.thinking_bindings = settings
            .remove("modelThinkingLevels")
            .and_then(|v| match v {
                Value::Object(bindings) => Some(bindings),
                _ => None,
            })
            .unwrap_or_default();
        self.catalog = None;
        let selected = settings
            .get("defaultModel")
            .and_then(Value::as_str)
            .and_then(model);
        let provider = settings
            .get("defaultProvider")
            .and_then(Value::as_str)
            .and_then(model);
        // The model id itself can include slashes (e.g. OpenRouter). Only strip a provider
        // prefix when the original settings stored a full key without a separate provider.
        self.default_model = match (provider, selected) {
            (Some(provider), Some(id)) => format!("{provider}/{id}"),
            (None, Some(key)) if key.contains('/') => key.to_owned(),
            _ => String::new(),
        };
    }

    pub(crate) fn request_models(
        &mut self,
        chat: usize,
        paths: &storage::Paths,
        ctx: &eframe::egui::Context,
    ) -> anyhow::Result<()> {
        let catalog = self.catalog.get_or_insert_with(|| {
            let paths = paths.clone();
            crate::latest::Latest::start(ctx, move |chat, cancelled| {
                #[derive(Deserialize)]
                struct Row {
                    provider: String,
                    id: String,
                }
                #[derive(Deserialize)]
                struct Reply {
                    models: Vec<Row>,
                }
                let reply: Reply = crate::model_settings::service::invoke(
                    &paths,
                    &serde_json::json!({"operation":"list","scope":"available"}),
                    cancelled,
                )?;
                Ok((
                    chat,
                    reply
                        .models
                        .into_iter()
                        .map(|r| (r.provider, r.id))
                        .collect(),
                ))
            })
        });
        catalog.submit(chat)?;
        Ok(())
    }

    pub(crate) fn poll_models(
        &self,
        chats: &mut [crate::conversation::Chat],
    ) -> anyhow::Result<()> {
        if let Some(reply) = self.catalog.as_ref().and_then(|task| task.take()) {
            let (index, rows) = reply?;
            if let Some(chat) = chats.get_mut(index)
                && chat.file.is_none()
                && chat.worker.is_none()
            {
                chat.models = rows;
            }
        }
        Ok(())
    }

    pub(crate) fn bound_thinking(&self, provider: &str, id: &str) -> Option<&str> {
        self.thinking_bindings
            .get(&format!("{provider}/{id}"))
            .and_then(Value::as_str)
    }

    pub(crate) fn remember(&mut self, provider: &str, id: &str) -> bool {
        if self.last_model.split_once('/') == Some((provider, id))
            || provider.is_empty()
            || model(id).is_none()
        {
            return false;
        }
        self.last_model.clear();
        self.last_model.push_str(provider);
        self.last_model.push('/');
        self.last_model.push_str(id);
        true
    }

    pub(crate) fn remembered_for_new_turn(&self) -> Option<(&str, &str)> {
        // A configured SDK default already applies when the worker starts. A remembered
        // Electron or native choice must be bound explicitly if there is no Pi default.
        if self.default_model.is_empty() {
            self.last_model
                .split_once('/')
                .filter(|(p, id)| !p.is_empty() && !id.is_empty())
        } else {
            None
        }
    }

    pub(crate) fn model_label<'a>(
        &'a self,
        current: &'a str,
        bound: bool,
        fallback: &'a str,
    ) -> &'a str {
        if !current.is_empty() {
            return current;
        }
        if bound {
            return fallback;
        }
        if !self.default_model.is_empty() {
            return chip(&self.default_model);
        }
        if !self.last_model.is_empty() {
            return chip(&self.last_model);
        }
        fallback
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn configured_default_precedes_the_remembered_chip_but_never_overrides_a_bound_worker() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("settings.json");
        let mut state =
            HomeState::imported(&json!({"state":{"lastModel":"older/org/model"}}), true);
        assert_eq!(state.model_label("", false, "select"), "org/model");
        assert_eq!(
            state.remembered_for_new_turn(),
            Some(("older", "org/model"))
        );
        std::fs::write(&file,json!({"defaultProvider":"openrouter","defaultModel":"another/model","modelThinkingLevels":{"openrouter/another/model":"high"}}).to_string()).unwrap();
        state.reload(&file);
        assert_eq!(state.model_label("", false, "select"), "another/model");
        assert_eq!(
            state.bound_thinking("openrouter", "another/model"),
            Some("high")
        );
        assert_eq!(state.model_label("live", true, "select"), "live");
        assert_eq!(state.model_label("", true, "select"), "select");
        std::fs::write(&file, r#"{"defaultModel":"standalone"}"#).unwrap();
        state.reload(&file);
        assert_eq!(state.model_label("", false, "select"), "org/model");
        std::fs::write(&file, r#"{"defaultModel":"provider/new/variant"}"#).unwrap();
        state.reload(&file);
        assert_eq!(state.model_label("", false, "select"), "new/variant");
        let restored: HomeState =
            serde_json::from_value(serde_json::to_value(&state).unwrap()).unwrap();
        assert!(restored.temp_chats_open);
        assert_eq!(restored.model_label("", false, "select"), "org/model");
    }
}
