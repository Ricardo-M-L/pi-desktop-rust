use crate::storage;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Kind {
    Markdown,
    Image,
    Diagram,
    UiBlock,
    DelegationTree,
    Html,
    DeviceStream,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Surface {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub subtitle: Option<String>,
    pub kind: Kind,
    pub payload: Value,
    pub source: String,
    #[serde(default)]
    pub pinned: bool,
    pub session_file: Option<PathBuf>,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(skip)]
    pub interaction: Option<Value>,
}

impl Surface {
    fn belongs(&self, session: Option<&Path>) -> bool {
        self.session_file.as_deref().is_none_or(|owner| {
            session.is_some_and(|s| crate::sidebar::path_key(s) == crate::sidebar::path_key(owner))
        })
    }

    pub fn visible(&self, session: Option<&Path>) -> bool {
        self.pinned || self.belongs(session)
    }

    pub(super) fn persisted(&self) -> Self {
        // Exclude frame bytes before cloning. Opening a second window must not resurrect
        // an expired device frame or a large data URL from disk.
        let mut payload = serde_json::Map::new();
        for (key, value) in self.payload.as_object().into_iter().flatten() {
            if self.kind == Kind::DeviceStream && key == "frameDataUrl" {
                continue;
            }
            if self.kind == Kind::DeviceStream
                && key == "status"
                && matches!(value.as_str(), Some("connected" | "connecting"))
            {
                payload.insert(key.clone(), json!("disconnected"));
                continue;
            }
            if self.kind == Kind::Image {
                if matches!(key.as_str(), "src" | "compareSrc") && large_image(value) {
                    continue;
                }
                if key == "images"
                    && let Some(rows) = value.as_array()
                {
                    let rows = rows
                        .iter()
                        .map(|r| match r.as_object() {
                            Some(o) => Value::Object(
                                o.iter()
                                    .filter(|(k, v)| k.as_str() != "src" || !large_image(v))
                                    .map(|(k, v)| (k.clone(), v.clone()))
                                    .collect(),
                            ),
                            None => r.clone(),
                        })
                        .collect();
                    payload.insert(key.clone(), Value::Array(rows));
                    continue;
                }
            }
            payload.insert(key.clone(), value.clone());
        }
        Self {
            id: self.id.clone(),
            title: self.title.clone(),
            subtitle: self.subtitle.clone(),
            kind: self.kind,
            payload: Value::Object(payload),
            source: self.source.clone(),
            pinned: self.pinned,
            session_file: self.session_file.clone(),
            created_at: self.created_at,
            updated_at: self.updated_at,
            interaction: None,
        }
    }
}
fn large_image(v: &Value) -> bool {
    v.as_str()
        .is_some_and(|s| s.starts_with("data:") && s.len() > 96_000)
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Store {
    pub surfaces: Vec<Surface>,
    pub active_surface_id: Option<String>,
    pub grid: bool,
}
#[derive(Default)]
struct Change {
    upsert: Option<Surface>,
    remove: Vec<String>,
    selection: Option<Option<String>>,
    grid: Option<bool>,
}
impl Change {
    fn apply(self, state: &mut Store) {
        if !self.remove.is_empty() {
            state.surfaces.retain(|s| !self.remove.contains(&s.id));
        }
        if let Some(s) = self.upsert {
            if let Some(old) = state.surfaces.iter_mut().find(|v| v.id == s.id) {
                *old = s;
            } else {
                state.surfaces.push(s);
            }
        }
        if let Some(active) = self.selection {
            state.active_surface_id = active;
        }
        if let Some(grid) = self.grid {
            state.grid = grid;
        }
    }
}

pub(super) fn file(desktop: &Path) -> PathBuf {
    desktop.join("native-canvas-state.json")
}
impl Store {
    pub fn get(&self, id: &str) -> Option<&Surface> {
        self.surfaces.iter().find(|s| s.id == id)
    }
    fn commit(&mut self, path: &Path, change: Change) -> Result<()> {
        let saved = Change {
            upsert: change.upsert.as_ref().map(Surface::persisted),
            remove: change.remove.clone(),
            selection: change.selection.clone(),
            grid: change.grid,
        };
        // Merge only this operation into the current profile so other windows' surfaces survive.
        storage::edit_json(path, |disk: &mut Self| {
            saved.apply(disk);
            if disk.surfaces.len() > 24 {
                disk.surfaces.drain(..disk.surfaces.len() - 24);
            }
            Ok(())
        })?;
        change.apply(self);
        Ok(())
    }
    pub fn select(&mut self, path: &Path, id: &str) -> Result<()> {
        ensure!(self.get(id).is_some(), "Unknown canvas surface");
        self.commit(
            path,
            Change {
                selection: Some(Some(id.to_owned())),
                ..Default::default()
            },
        )
    }
    pub fn layout(&mut self, path: &Path, grid: bool) -> Result<()> {
        self.commit(
            path,
            Change {
                grid: Some(grid),
                ..Default::default()
            },
        )
    }
    pub fn pin(&mut self, path: &Path, id: &str) -> Result<()> {
        let mut s = self.get(id).context("Unknown canvas surface")?.clone();
        s.pinned = !s.pinned;
        self.commit(
            path,
            Change {
                upsert: Some(s),
                ..Default::default()
            },
        )
    }
    pub fn mount_device(
        &mut self,
        path: &Path,
        device: &super::device::Device,
        session: Option<&Path>,
    ) -> Result<()> {
        self.present(path,&json!({"id":format!("adb-{}",device.serial),"kind":"device-stream","title":device.name,
            "subtitle":device.serial,"pin":true,"payload":{"deviceName":device.name,"serial":device.serial,
            "platform":"android","streamMode":"adb-screencap","controlMode":"annotate","status":"disconnected"}}),
            session,true,"user").map(|_|())
    }
    pub fn mount_tree(&mut self, path: &Path, session: Option<&Path>) -> Result<()> {
        self.present(
            path,
            &json!({"id":"live-delegation-tree","title":"实时委派树","kind":"delegation-tree",
            "payload":{"source":"live","title":"实时委派树"}}),
            session,
            true,
            "user",
        )
        .map(|_| ())
    }
    fn present(
        &mut self,
        path: &Path,
        args: &Value,
        session: Option<&Path>,
        focus: bool,
        source: &str,
    ) -> Result<Value> {
        let id = nonempty(args, "id")?;
        let title = nonempty(args, "title")?;
        let kind: Kind = serde_json::from_value(args["kind"].clone())
            .context("canvas_invalid_args: unsupported surface kind")?;
        let prev = self.get(id);
        let now = chrono::Utc::now().timestamp_millis();
        let surface = Surface {
            id: id.into(),
            title: title.into(),
            subtitle: args["subtitle"].as_str().map(str::to_owned),
            kind,
            payload: args["payload"]
                .as_object()
                .map(|m| Value::Object(m.clone()))
                .unwrap_or_else(|| json!({})),
            source: source.into(),
            pinned: args["pin"].as_bool().unwrap_or(false),
            session_file: session.map(Path::to_owned),
            created_at: prev.map_or(now, |s| s.created_at),
            updated_at: prev.map_or(now, |s| now.max(s.updated_at.saturating_add(1))),
            interaction: prev
                .filter(|old| {
                    old.kind == kind
                        && (kind != Kind::UiBlock
                            || old.payload["component"] == args["payload"]["component"])
                })
                .and_then(|old| old.interaction.clone()),
        };
        self.commit(
            path,
            Change {
                upsert: Some(surface),
                selection: (focus || self.active_surface_id.is_none()).then(|| Some(id.into())),
                ..Default::default()
            },
        )?;
        Ok(
            json!({"ok":true,"id":id,"kind":kind,"title":title,"focused":focus,
            "backgrounded":args["focus"] != false && !focus}),
        )
    }
    fn update(&mut self, path: &Path, args: &Value, focus: bool) -> Result<Value> {
        let id = nonempty(args, "id")?;
        let mut s = self
            .get(id)
            .with_context(|| format!("canvas_not_found: {id}"))?
            .clone();
        if let Some(title) = args["title"].as_str() {
            s.title = title.into();
        }
        if let Some(subtitle) = args["subtitle"].as_str() {
            s.subtitle = Some(subtitle.into());
        }
        if args["clearMarkers"] == true {
            s.payload["markers"] = json!([]);
        }
        if args["payloadPatch"].is_object() {
            merge(
                &mut s.payload,
                &args["payloadPatch"],
                if args["mergeMode"] == "deep" { 8 } else { 0 },
            );
        }
        if let Some(markers) = args["appendMarkers"].as_array().filter(|m| !m.is_empty()) {
            if !s.payload["markers"].is_array() {
                s.payload["markers"] = json!([]);
            }
            let current = s.payload["markers"].as_array_mut().unwrap();
            for marker in markers {
                let Some(mid) = marker["id"].as_str().filter(|s| !s.trim().is_empty()) else {
                    continue;
                };
                if let Some(old) = current.iter_mut().find(|m| m["id"] == mid) {
                    merge(old, marker, 0);
                } else {
                    current.push(marker.clone());
                }
            }
        }
        s.updated_at = chrono::Utc::now()
            .timestamp_millis()
            .max(s.updated_at.saturating_add(1));
        let reply = json!({"ok":true,"id":id,"updatedAt":s.updated_at});
        self.commit(
            path,
            Change {
                upsert: Some(s),
                selection: focus.then(|| Some(id.into())),
                ..Default::default()
            },
        )?;
        Ok(reply)
    }
    pub fn close(&mut self, path: &Path, args: &Value, session: Option<&Path>) -> Result<Value> {
        let all = args["all"] == true;
        let ids: Vec<_> = if all {
            self.surfaces
                .iter()
                .filter(|s| !s.pinned && s.belongs(session))
                .map(|s| s.id.clone())
                .collect()
        } else {
            let id = nonempty(args, "id")?;
            self.get(id).map(|s| s.id.clone()).into_iter().collect()
        };
        let count = ids.len();
        if count > 0 {
            let active_removed = self
                .active_surface_id
                .as_ref()
                .is_none_or(|id| ids.contains(id));
            let mut kept = self.surfaces.iter().filter(|s| !ids.contains(&s.id));
            let selection = active_removed
                .then(|| if all { kept.next() } else { kept.next_back() }.map(|s| s.id.clone()));
            self.commit(
                path,
                Change {
                    remove: ids,
                    selection,
                    ..Default::default()
                },
            )?;
        }
        Ok(if all {
            json!({"ok":true,"removed":count})
        } else {
            json!({"ok": count>0,"id":args["id"].as_str().unwrap_or("").trim()})
        })
    }
    pub fn tool(
        &mut self,
        path: &Path,
        tool: &str,
        args: &Value,
        session: Option<&Path>,
        foreground: bool,
    ) -> Result<(Value, bool)> {
        let focus = foreground
            && match tool {
                "canvas_present" => args["focus"] != false,
                "canvas_update" => args["focus"] == true,
                _ => false,
            };
        let result = match tool {
            "canvas_present" => self.present(path, args, session, focus, "ai")?,
            "canvas_update" => self.update(path, args, focus)?,
            "canvas_close" => self.close(path, args, session)?,
            "canvas_read" => {
                let all = args["allSessions"] == true;
                let id = args["id"].as_str().unwrap_or("").trim();
                let rows=self.surfaces.iter().filter(|s|(all||s.visible(session))&&(id.is_empty()||s.id==id)).map(|s|json!({
                    "id":s.id,"title":s.title,"kind":s.kind,"source":s.source,"pinned":s.pinned,"sessionFile":s.session_file,
                    "active":self.active_surface_id.as_ref()==Some(&s.id),"interactionState":s.interaction,"updatedAt":s.updated_at})).collect::<Vec<_>>();
                json!({"activeSurfaceId":self.active_surface_id,"scopedSession":if all{json!("all")}else{json!(session)},"surfaces":rows})
            }
            _ => bail!("canvas_unknown_tool: {tool}"),
        };
        Ok((result, focus))
    }
}
fn nonempty<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .with_context(|| format!("canvas_invalid_args: {key} is required"))
}
fn merge(out: &mut Value, patch: &Value, depth: usize) {
    if let (Some(dest), Some(source)) = (out.as_object_mut(), patch.as_object()) {
        for (k, v) in source {
            if depth > 0
                && v.is_object()
                && let Some(old) = dest.get_mut(k).filter(|a| a.is_object())
            {
                merge(old, v, depth - 1);
            } else {
                dest.insert(k.clone(), v.clone());
            }
        }
    } else {
        *out = patch.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn present(
        s: &mut Store,
        path: &Path,
        id: &str,
        kind: &str,
        payload: Value,
        owner: Option<&Path>,
    ) {
        let args = json!({"id":id,"title":id,"kind":kind,"payload":payload});
        s.tool(path, "canvas_present", &args, owner, true).unwrap();
    }

    #[test]
    fn scopes_reads_and_clear_preserves_pins_and_other_windows() {
        let dir = tempfile::tempdir().unwrap();
        let path = file(dir.path());
        let a = Some(Path::new("/sessions/a.jsonl"));
        let b = Some(Path::new("/sessions/b.jsonl"));
        let (mut m, mut other) = (Store::default(), Store::default());
        present(&mut m, &path, "one", "markdown", json!({"markdown":"A"}), a);
        present(
            &mut other,
            &path,
            "two",
            "markdown",
            json!({"markdown":"B"}),
            b,
        );
        m.pin(&path, "one").unwrap();
        let mut restored: Store = storage::read_json(&path).unwrap();
        let (result, _) = restored
            .tool(&path, "canvas_read", &json!({}), a, true)
            .unwrap();
        assert_eq!(result["surfaces"].as_array().unwrap().len(), 1);
        let (r, _) = restored
            .tool(&path, "canvas_read", &json!({}), b, true)
            .unwrap();
        assert_eq!(r["surfaces"].as_array().unwrap().len(), 2);
        assert_eq!(
            restored.close(&path, &json!({"all":true}), a).unwrap()["removed"],
            0
        );
        assert_eq!(
            restored.close(&path, &json!({"all":true}), b).unwrap()["removed"],
            1
        );
        assert!(
            storage::read_json::<Store>(&path)
                .unwrap()
                .get("one")
                .unwrap()
                .pinned
        );
    }

    #[test]
    fn nested_updates_merge_markers_and_replace_arrays_without_reordering() {
        let dir = tempfile::tempdir().unwrap();
        let path = file(dir.path());
        let mut m = Store::default();
        present(
            &mut m,
            &path,
            "device",
            "device-stream",
            json!({"resolution":{"width":800,"height":600},"markers":[{"id":"tap","x":0.5}],"extra":[1,2]}),
            None,
        );
        m.tool(&path,"canvas_update",&json!({"id":"device","payloadPatch":{"resolution":{"height":720},"extra":[3]},"mergeMode":"deep","appendMarkers":[{"id":"tap","label":"Done"},{"id":"box","unit":"px"}]}),None,true).unwrap();
        let p = &m.get("device").unwrap().payload;
        assert_eq!(p["resolution"], json!({"width":800,"height":720}));
        assert_eq!(p["extra"], json!([3]));
        assert_eq!(
            p["markers"],
            json!([{"id":"tap","x":0.5,"label":"Done"},{"id":"box","unit":"px"}])
        );
        m.tool(
            &path,
            "canvas_update",
            &json!({"id":"device","clearMarkers":true,"appendMarkers":[{"id":"next","x":0.1}]}),
            None,
            true,
        )
        .unwrap();
        assert_eq!(
            m.get("device").unwrap().payload["markers"],
            json!([{"id":"next","x":0.1}])
        );
    }

    #[test]
    fn snapshot_caps_persisted_surfaces_omits_frames_large_images_and_transient_interactions() {
        let dir = tempfile::tempdir().unwrap();
        let path = file(dir.path());
        let mut m = Store::default();
        for idx in 0..25 {
            present(
                &mut m,
                &path,
                &format!("m{idx}"),
                "markdown",
                json!({}),
                None,
            );
        }
        let giant = format!("data:image/png;base64,{}", "a".repeat(97_000));
        present(
            &mut m,
            &path,
            "photos",
            "image",
            json!({"src":giant,"images":[{"src":giant,"label":"saved title"}]}),
            None,
        );
        present(
            &mut m,
            &path,
            "dev",
            "device-stream",
            json!({"frameDataUrl":giant,"status":"connected"}),
            None,
        );
        let transient = m.surfaces.last_mut().unwrap();
        transient.interaction = Some(json!({"lastTap":"center"}));
        m.pin(&path, "dev").unwrap();
        let saved: Store = storage::read_json(&path).unwrap();
        assert_eq!(saved.surfaces.len(), 24);
        assert!(saved.get("m0").is_none());
        let photos = &saved.get("photos").unwrap().payload;
        assert!(photos.get("src").is_none());
        assert_eq!(photos["images"], json!([{"label":"saved title"}]));
        let device = saved.get("dev").unwrap();
        assert!(device.interaction.is_none());
        assert_eq!(device.payload, json!({"status":"disconnected"}));
        assert_eq!(m.get("dev").unwrap().payload["status"], "connected");
        assert!(std::fs::metadata(path).unwrap().len() < 24_000);
    }
}
