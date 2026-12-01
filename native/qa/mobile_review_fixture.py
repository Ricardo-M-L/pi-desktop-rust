"""Seed a working tree with both staged and unstaged changes for phone review."""
from pathlib import Path
import subprocess


def seed_review(root):
    def git(*args):
        subprocess.run(["git", "-C", root, "-c", "user.name=Fixture", "-c", "user.email=qa@invalid", *args],
                       check=True, capture_output=True)
    git("init", "-b", "main")
    src = root / "src"
    src.mkdir(exist_ok=True)
    module = src / "settings.rs"
    module.write_text("pub struct Settings {\n    pub retries: usize,\n}\n\nimpl Default for Settings {\n    fn default() -> Self {\n        Self { retries: 1 }\n    }\n}\n")
    guide = root / "setup.md"
    guide.write_text("# Setup\n")
    git("add", "src/settings.rs", "setup.md")
    git("commit", "-m", "Track retry defaults and setup guide")
    module.write_text(module.read_text().replace("retries: 1", "retries: 2"))
    git("add", "src/settings.rs")
    module.write_text(module.read_text().replace("retries: 2", "retries: 3"))
    guide.unlink()
    docs = root / "docs"
    docs.mkdir(exist_ok=True)
    (docs / "retry-policy.md").write_text("# Retry policy\n\nRetry a failed connection three times.\n")
