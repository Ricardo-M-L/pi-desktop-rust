"""Project and user command declarations for catalog tests."""
def install(project):
    for subdir, name, content in (
        ("prompts", "brief.md", "---\ndescription: Prepare a project brief\n---\nSummarize $1 with one example.\n"),
        ("skills/pdf", "SKILL.md", "---\nname: pdf\ndescription: Check a PDF document\n---\nRead the document.\n"),
        ("extensions", "handbook.js", 'export default function(pi) { pi.registerCommand("handbook", {handler: async () => {}}) }'),
    ):
        path = project / ".pi" / subdir / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content)
