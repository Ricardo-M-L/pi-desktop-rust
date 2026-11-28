use eframe::egui::{Pos2, Rect, Vec2, pos2, vec2};
use serde::{Deserialize, Serialize};

pub type PaneId = u32;
pub const MAX_PANES: usize = 4;
const GAP: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}
impl Side {
    fn axis(self) -> Axis {
        match self {
            Self::Left | Self::Right => Axis::Horizontal,
            Self::Top | Self::Bottom => Axis::Vertical,
        }
    }
    pub fn at(area: Rect, pointer: Pos2) -> Option<Self> {
        let x = (pointer.x - area.left()) / area.width().max(1.);
        let y = (pointer.y - area.top()) / area.height().max(1.);
        [
            (Self::Left, x),
            (Self::Right, 1. - x),
            (Self::Top, y),
            (Self::Bottom, 1. - y),
        ]
        .into_iter()
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .and_then(|(side, distance)| (distance < 0.25).then_some(side))
    }
    pub fn highlight(self, mut rect: Rect) -> Rect {
        let center = rect.center();
        match self {
            Self::Left => rect.max.x = center.x,
            Self::Right => rect.min.x = center.x,
            Self::Top => rect.max.y = center.y,
            Self::Bottom => rect.min.y = center.y,
        }
        rect
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    Columns,
    Rows,
    MainLeft,
    MainTop,
    Grid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pane {
    pub id: PaneId,
    #[serde(skip)]
    pub chat: Option<usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
enum Node {
    Pane(Pane),
    Split {
        axis: Axis,
        ratio: f32,
        first: Box<Node>,
        second: Box<Node>,
    },
}
impl Node {
    fn join(axis: Axis, ratio: f32, first: Self, second: Self) -> Self {
        Self::Split {
            axis,
            ratio,
            first: Box::new(first),
            second: Box::new(second),
        }
    }
    fn chain(axis: Axis, panes: &[Pane]) -> Self {
        let first = Self::Pane(panes[0]);
        if panes.len() == 1 {
            return first;
        }
        Self::join(
            axis,
            1.0 / panes.len() as f32,
            first,
            Self::chain(axis, &panes[1..]),
        )
    }
    fn pane_mut(&mut self, id: PaneId) -> Option<&mut Self> {
        match self {
            Self::Pane(p) if p.id == id => Some(self),
            Self::Pane(_) => None,
            Self::Split { first, second, .. } => first.pane_mut(id).or_else(|| second.pane_mut(id)),
        }
    }
    fn insert(&mut self, anchor: PaneId, pane: Pane, side: Side) -> bool {
        let Some(node) = self.pane_mut(anchor) else {
            return false;
        };
        let old = node.clone();
        let new = Self::Pane(pane);
        let (a, b) = if matches!(side, Side::Left | Side::Top) {
            (new, old)
        } else {
            (old, new)
        };
        *node = Self::join(side.axis(), 0.5, a, b);
        true
    }
    fn without(self, id: PaneId) -> Option<Self> {
        match self {
            Self::Pane(p) => (p.id != id).then_some(Self::Pane(p)),
            Self::Split {
                axis,
                ratio,
                first,
                second,
            } => match (first.without(id), second.without(id)) {
                (Some(a), Some(b)) => Some(Self::join(axis, ratio, a, b)),
                (a, b) => a.or(b),
            },
        }
    }
    fn collect(&self, panes: &mut Vec<Pane>) {
        match self {
            Self::Pane(p) => panes.push(*p),
            Self::Split { first, second, .. } => {
                first.collect(panes);
                second.collect(panes);
            }
        }
    }
    fn count(&self) -> usize {
        match self {
            Self::Pane(_) => 1,
            Self::Split { first, second, .. } => first.count() + second.count(),
        }
    }
    fn along(&self, direction: Axis) -> usize {
        match self {
            Self::Split {
                axis,
                first,
                second,
                ..
            } if *axis == direction => first.along(direction) + second.along(direction),
            _ => 1,
        }
    }
    fn equalize(&mut self) {
        if let Self::Split {
            axis,
            ratio,
            first,
            second,
        } = self
        {
            let count = first.along(*axis) as f32;
            *ratio = count / (count + second.along(*axis) as f32);
            first.equalize();
            second.equalize();
        }
    }
    fn place(&self, area: Rect, path: u8, gap: f32, result: &mut Geometry) {
        match self {
            Self::Pane(p) => result.panes.push((*p, area)),
            Self::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let (start, end) = match axis {
                    Axis::Horizontal => (area.left(), area.right()),
                    Axis::Vertical => (area.top(), area.bottom()),
                };
                let gap = gap.min((end - start).max(0.));
                let boundary = start + (end - start - gap) * ratio;
                let (mut a, mut grip, mut b) = (area, area, area);
                match axis {
                    Axis::Horizontal => {
                        a.max.x = boundary;
                        grip.min.x = boundary;
                        grip.max.x = boundary + gap;
                        b.min.x = grip.max.x;
                    }
                    Axis::Vertical => {
                        a.max.y = boundary;
                        grip.min.y = boundary;
                        grip.max.y = boundary + gap;
                        b.min.y = grip.max.y;
                    }
                }
                result.handles.push(Handle {
                    path,
                    axis: *axis,
                    rect: grip,
                    area,
                });
                first.place(a, path * 2, gap, result);
                second.place(b, path * 2 + 1, gap, result);
            }
        }
    }
}

#[derive(Clone, Copy)]
pub struct Handle {
    pub path: u8,
    pub axis: Axis,
    pub rect: Rect,
    pub area: Rect,
}
#[derive(Default)]
pub struct Geometry {
    pub panes: Vec<(Pane, Rect)>,
    pub handles: Vec<Handle>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Layout {
    root: Node,
    pub active: PaneId,
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            root: Node::Pane(Pane { id: 1, chat: None }),
            active: 1,
        }
    }
}
impl Layout {
    pub fn panes(&self) -> Vec<Pane> {
        let mut panes = Vec::with_capacity(MAX_PANES);
        self.root.collect(&mut panes);
        panes
    }
    pub fn count(&self) -> usize {
        self.root.count()
    }
    pub fn valid(&self) -> bool {
        let panes = self.panes();
        let mut ids = std::collections::HashSet::new();
        panes.len() <= MAX_PANES
            && panes.iter().all(|p| ids.insert(p.id))
            && ids.contains(&self.active)
            && {
                fn ratios(n: &Node) -> bool {
                    match n {
                        Node::Pane(_) => true,
                        Node::Split {
                            ratio,
                            first,
                            second,
                            ..
                        } => (0.05..=0.95).contains(ratio) && ratios(first) && ratios(second),
                    }
                }
                ratios(&self.root)
            }
    }
    pub fn geometry(&self, area: Rect) -> Geometry {
        let mut result = Geometry::default();
        self.root.place(area, 1, GAP, &mut result);
        result
    }
    pub fn focus_mode(&self, size: Vec2) -> bool {
        if self.count() < 2 || size.x <= 0. || size.y <= 0. {
            return false;
        }
        self.geometry(Rect::from_min_size(Pos2::ZERO, size))
            .panes
            .iter()
            .find(|(p, _)| p.id == self.active)
            .is_some_and(|(_, r)| r.width() < 320f32.min(size.x) || r.height() < 260f32.min(size.y))
    }
    pub fn pane_for(&self, chat: usize) -> Option<PaneId> {
        self.panes()
            .into_iter()
            .find(|p| p.chat == Some(chat))
            .map(|p| p.id)
    }
    pub fn chat(&self, pane: PaneId) -> Option<usize> {
        self.panes()
            .into_iter()
            .find(|p| p.id == pane)
            .and_then(|p| p.chat)
    }
    pub fn bind(&mut self, pane: PaneId, chat: usize) {
        if let Some(Node::Pane(p)) = self.root.pane_mut(pane) {
            p.chat = Some(chat)
        }
    }
    pub fn assign(&mut self, chat: usize) {
        if let Some(other) = self.pane_for(chat) {
            self.active = other
        } else {
            self.bind(self.active, chat)
        }
    }
    pub fn open(&mut self, anchor: PaneId, side: Side, chat: Option<usize>, size: Vec2) -> bool {
        if let Some(id) = chat.and_then(|chat| self.pane_for(chat)) {
            self.active = id;
            return true;
        }
        let panes = self.panes();
        if panes.len() >= MAX_PANES {
            return false;
        }
        let id = (1..=(MAX_PANES as u32 + 1))
            .find(|id| panes.iter().all(|p| p.id != *id))
            .unwrap();
        let pane = Pane { id, chat };
        let mut preferred = self.clone();
        if !preferred.root.insert(anchor, pane, side) {
            return false;
        }
        preferred.active = id;
        if preferred.focus_mode(size) {
            let mut alt = self.clone();
            let other = match side {
                Side::Left | Side::Right => Side::Bottom,
                Side::Top | Side::Bottom => Side::Right,
            };
            alt.root.insert(anchor, pane, other);
            alt.active = id;
            if !alt.focus_mode(size) {
                *self = alt;
                return true;
            }
            let mut arranged = preferred.clone();
            arranged.preset(match arranged.count() {
                4 => Preset::Grid,
                3 => Preset::MainLeft,
                _ => Preset::Columns,
            });
            if !arranged.focus_mode(size) {
                *self = arranged;
                return true;
            }
        }
        *self = preferred;
        true
    }
    pub fn close(&mut self, id: PaneId) {
        let panes = self.panes();
        let Some(pos) = panes.iter().position(|p| p.id == id) else {
            return;
        };
        if panes.len() < 2 {
            return;
        }
        self.root = self.root.clone().without(id).unwrap();
        if self.active == id {
            self.active = self.panes()[pos.saturating_sub(1)].id
        }
    }
    pub fn relocate(&mut self, id: PaneId, target: PaneId, side: Option<Side>) {
        if id == target {
            return;
        }
        let panes = self.panes();
        let (Some(old), Some(other)) = (
            panes.iter().find(|p| p.id == id),
            panes.iter().find(|p| p.id == target),
        ) else {
            return;
        };
        if let Some(side) = side {
            let mut root = self.root.clone().without(id).unwrap();
            root.insert(target, *old, side);
            self.root = root;
        } else {
            fn swap(node: &mut Node, a: Pane, b: Pane) {
                match node {
                    Node::Pane(p) if p.id == a.id => *p = b,
                    Node::Pane(p) if p.id == b.id => *p = a,
                    Node::Split { first, second, .. } => {
                        swap(first, a, b);
                        swap(second, a, b)
                    }
                    _ => {}
                }
            }
            swap(&mut self.root, *old, *other);
        }
        self.active = id;
    }
    pub fn preset(&mut self, preset: Preset) {
        let mut panes = self.panes();
        if panes.len() < 2 {
            return;
        }
        self.root = match preset {
            Preset::Columns => Node::chain(Axis::Horizontal, &panes),
            Preset::Rows => Node::chain(Axis::Vertical, &panes),
            Preset::MainLeft | Preset::MainTop => {
                let main = panes.remove(panes.iter().position(|p| p.id == self.active).unwrap());
                let (a, b) = if preset == Preset::MainLeft {
                    (Axis::Horizontal, Axis::Vertical)
                } else {
                    (Axis::Vertical, Axis::Horizontal)
                };
                Node::join(a, 0.6, Node::Pane(main), Node::chain(b, &panes))
            }
            Preset::Grid => {
                let (top, bottom) = panes.split_at(panes.len().div_ceil(2));
                Node::join(
                    Axis::Vertical,
                    0.5,
                    Node::chain(Axis::Horizontal, top),
                    Node::chain(Axis::Horizontal, bottom),
                )
            }
        };
    }
    pub fn equalize(&mut self) {
        self.root.equalize()
    }
    pub fn resize(&mut self, handle: Handle, pointer: Pos2) -> Option<&'static str> {
        let (distance, span) = match handle.axis {
            Axis::Horizontal => (pointer.x - handle.area.left(), handle.area.width()),
            Axis::Vertical => (pointer.y - handle.area.top(), handle.area.height()),
        };
        let min = (160. / span.max(1.)).clamp(0.05, 0.5);
        let raw = (distance - GAP / 2.) / (span - GAP).max(1.);
        let snaps = [(1. / 3., "1/3"), (0.5, "1/2"), (2. / 3., "2/3")];
        let snap = snaps.iter().find(|(s, _)| (s - raw).abs() < 0.025);
        let r = snap.map_or(raw, |(s, _)| *s).clamp(min, 1. - min);
        let mut n = &mut self.root;
        for bit in (0..handle.path.ilog2()).rev() {
            let Node::Split { first, second, .. } = n else {
                return None;
            };
            n = if handle.path & (1 << bit) == 0 {
                first
            } else {
                second
            };
        }
        if let Node::Split { ratio, .. } = n {
            *ratio = r;
        }
        snap.filter(|(s, _)| (s - r).abs() < 0.001)
            .map(|(_, label)| *label)
    }
    pub fn neighbour(&self, side: Side) -> Option<PaneId> {
        let mut geometry = Geometry::default();
        self.root.place(
            Rect::from_min_size(pos2(0., 0.), vec2(1000., 1000.)),
            1,
            0.,
            &mut geometry,
        );
        let (_, current) = geometry.panes.iter().find(|(p, _)| p.id == self.active)?;
        geometry
            .panes
            .iter()
            .filter(|(p, r)| {
                p.id != self.active
                    && match side {
                        Side::Left => r.right() <= current.left() + 0.5,
                        Side::Right => r.left() >= current.right() - 0.5,
                        Side::Top => r.bottom() <= current.top() + 0.5,
                        Side::Bottom => r.top() >= current.bottom() - 0.5,
                    }
            })
            .min_by(|a, b| {
                a.1.center()
                    .distance_sq(current.center())
                    .total_cmp(&b.1.center().distance_sq(current.center()))
            })
            .map(|(p, _)| p.id)
    }
}
