use crate::branches::{self, Tree};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

pub(super) fn single(path: PathBuf) -> Tree {
    Tree {
        path,
        branch: String::new(),
        main: true,
        locked: false,
    }
}

pub(crate) struct Group {
    pub repository: Option<PathBuf>,
    pub projects: Vec<Tree>,
}

impl Group {
    pub fn ungrouped(path: &Path) -> Self {
        Self {
            repository: None,
            projects: vec![single(path.into())],
        }
    }
}

// Run on the index worker. Each repository is inspected at most once per refresh.
pub fn discover(recent: &[PathBuf]) -> Vec<Group> {
    let mut result = Vec::new();
    let ranks: HashMap<_, _> = recent
        .iter()
        .enumerate()
        .map(|(i, p)| (super::path_key(p), i))
        .collect();
    let mut seen = HashSet::new();
    for path in recent {
        if seen.contains(&super::path_key(path)) || !path.is_dir() {
            continue;
        }
        let mut trees = if path.join(".git").exists() {
            branches::trees(path).unwrap_or_default()
        } else {
            vec![]
        };
        if trees.len() > 1
            && trees
                .iter()
                .any(|t| super::path_key(&t.path) == super::path_key(path))
        {
            trees.sort_by_key(|t| {
                (
                    !t.main,
                    ranks
                        .get(&super::path_key(&t.path))
                        .copied()
                        .unwrap_or(usize::MAX),
                )
            });
            seen.extend(trees.iter().map(|t| super::path_key(&t.path)));
            result.push(Group {
                repository: Some(trees[0].path.clone()),
                projects: trees,
            });
        } else {
            seen.insert(super::path_key(path));
            result.push(Group::ungrouped(path));
        }
    }
    result
}

pub(crate) fn visible_groups(
    mut groups: Vec<Group>,
    hidden: Option<&serde_json::Value>,
) -> Vec<Group> {
    if let Some(paths) = hidden.and_then(|v| v.as_array()).filter(|v| !v.is_empty()) {
        let hidden: HashSet<_> = paths
            .iter()
            .filter_map(|s| s.as_str())
            .map(|p| super::path_key(Path::new(p)))
            .collect();
        for group in &mut groups {
            group
                .projects
                .retain(|t| !hidden.contains(&super::path_key(&t.path)));
        }
        for group in &mut groups {
            if group.projects.len() == 1 {
                group.repository = None;
            }
        }
        groups.retain(|g| !g.projects.is_empty());
    }
    groups
}
