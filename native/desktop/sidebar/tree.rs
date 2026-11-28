use crate::sessions::Summary;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

const ROOT_LIMIT: usize = 5;

pub(super) struct Tree {
    pub items: Vec<(PathBuf, Summary)>,
    by_file: HashMap<PathBuf, usize>,
    parent: Vec<Option<usize>>,
    children: Vec<Vec<usize>>,
    roots: Vec<usize>,
    expanded: HashSet<PathBuf>,
    pub all: bool,
    pub visible: Vec<(usize, usize)>,
    pub hidden: usize,
    dirty: bool,
    query: String,
    selected: Option<usize>,
}

impl Tree {
    pub fn new(items: Vec<(PathBuf, Summary)>) -> Self {
        let by_file: HashMap<_, _> = items
            .iter()
            .enumerate()
            .map(|(i, (p, _))| (super::path_key(p), i))
            .collect();
        let mut parent: Vec<_> = items
            .iter()
            .map(|(_, s)| {
                s.parent.as_ref().filter(|_| !s.forked).and_then(|p| {
                    by_file
                        .get(p)
                        .or_else(|| by_file.get(&super::path_key(p)))
                        .copied()
                })
            })
            .collect();
        // Break one edge per cyclic ancestry, in linear time even for deeply nested sessions.
        let mut marks = vec![0usize; items.len()];
        for start in 0..items.len() {
            let mut next = Some(start);
            while let Some(i) = next {
                if marks[i] != 0 {
                    break;
                }
                marks[i] = start + 1;
                if parent[i].is_some_and(|p| marks[p] == start + 1) {
                    parent[i] = None;
                }
                next = parent[i];
            }
        }
        let mut children = vec![vec![]; items.len()];
        let mut roots = vec![];
        for (i, p) in parent.iter().enumerate() {
            if let Some(p) = p {
                children[*p].push(i)
            } else {
                roots.push(i)
            }
        }
        Self {
            items,
            by_file,
            parent,
            children,
            roots,
            expanded: Default::default(),
            all: false,
            visible: vec![],
            hidden: 0,
            dirty: true,
            query: String::new(),
            selected: None,
        }
    }
    pub fn inherit(&mut self, old: Self) {
        self.all = old.all;
        self.expanded = old.expanded;
        self.expanded.retain(|p| self.by_file.contains_key(p));
    }
    pub fn lookup(&self, file: &Path) -> Option<&Summary> {
        self.by_file
            .get(file)
            .or_else(|| self.by_file.get(&super::path_key(file)))
            .map(|&i| &self.items[i].1)
    }
    pub fn has_children(&self, i: usize) -> bool {
        !self.children[i].is_empty()
    }
    pub fn is_open(&self, i: usize) -> bool {
        !self.query.is_empty() || self.expanded.contains(&self.items[i].0)
    }
    pub fn toggle(&mut self, i: usize) {
        let path = &self.items[i].0;
        if !self.expanded.remove(path) {
            self.expanded.insert(path.clone());
        }
        self.dirty = true;
    }
    pub fn show_all(&mut self) {
        self.all = !self.all;
        self.dirty = true;
    }
    pub fn update(&mut self, query: &str, selected: Option<&Path>) {
        let selected = selected.and_then(|p| {
            self.by_file
                .get(p)
                .or_else(|| self.by_file.get(&super::path_key(p)))
                .copied()
        });
        if !self.dirty && self.query == query && self.selected == selected {
            return;
        }
        let changed = self.selected != selected;
        self.selected = selected;
        self.dirty = false;
        self.query.clear();
        self.query.push_str(query);
        let mut selected_root = selected;
        while let Some(p) = selected_root.and_then(|i| self.parent[i]) {
            if changed {
                self.expanded.insert(self.items[p].0.clone());
            }
            selected_root = Some(p);
        }
        let searching = !query.is_empty();
        let mut matched = Vec::new();
        if searching {
            matched.resize(self.items.len(), false);
            for (i, (_, s)) in self.items.iter().enumerate() {
                if s.name.to_lowercase().contains(query)
                    || s.first.to_lowercase().contains(query)
                    || s.id.to_lowercase().contains(query)
                {
                    let mut next = Some(i);
                    while let Some(n) = next {
                        if matched[n] {
                            break;
                        }
                        matched[n] = true;
                        next = self.parent[n];
                    }
                }
            }
        }
        self.hidden = 0;
        self.visible.clear();
        let mut stack = Vec::new();
        for (rank, &i) in self.roots.iter().enumerate().rev() {
            if searching {
                if !matched[i] {
                    continue;
                }
            } else if !self.all && rank >= ROOT_LIMIT && Some(i) != selected_root {
                self.hidden += 1;
                continue;
            }
            stack.push((i, 0));
        }
        while let Some((i, depth)) = stack.pop() {
            self.visible.push((i, depth));
            if self.is_open(i) {
                stack.extend(
                    self.children[i]
                        .iter()
                        .rev()
                        .filter(|&&n| !searching || matched[n])
                        .map(|&n| (n, depth + 1)),
                );
            }
        }
    }
}
