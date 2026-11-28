use super::*;

type Branches = Vec<(PathBuf, String)>;
type Links = HashMap<String, (u32, String)>;

#[derive(Default)]
pub(super) struct PullRequests {
    worker: Option<Latest<Branches, Links>>,
    branches: Branches,
    last: Option<Instant>,
    pub(super) links: Links,
}
impl PullRequests {
    pub(super) fn update(&mut self, data: &Snapshot, ctx: &egui::Context) {
        let candidates = data
            .repo
            .trees
            .iter()
            .filter(|t| !t.main && !t.branch.is_empty())
            .take(6)
            .map(|t| (t.path.clone(), t.branch.clone()))
            .collect::<Branches>();
        if candidates.is_empty() {
            *self = Self::default();
            return;
        }
        let now = Instant::now();
        if self.branches == candidates
            && self
                .last
                .is_some_and(|at| now.duration_since(at) < Duration::from_secs(45))
        {
            return;
        }
        self.links
            .retain(|name, _| candidates.iter().any(|(_, branch)| branch == name));
        self.branches = candidates.clone();
        self.last = Some(now);
        let worker = self.worker.get_or_insert_with(|| {
            Latest::start(ctx, |list: Branches, cancelled| {
                let mut links = HashMap::new();
                for (root, branch) in list {
                    if cancelled() {
                        break;
                    }
                    if let Ok(Some(pr)) = crate::github::linked_pr(&root, &branch)
                        && let Some(number) =
                            pr["number"].as_u64().and_then(|n| u32::try_from(n).ok())
                    {
                        links.insert(
                            branch,
                            (number, pr["title"].as_str().unwrap_or("").to_owned()),
                        );
                    }
                }
                Ok(links)
            })
        });
        let _ = worker.submit(candidates);
    }
    pub(super) fn poll(&mut self) {
        if let Some(Ok(links)) = self.worker.as_ref().and_then(Latest::take) {
            self.links = links;
        }
    }
}
