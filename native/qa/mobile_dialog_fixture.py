"""A real local extension. Its final notification proves that every reply reached the worker."""
from pathlib import Path

def install(agent: Path):
    directory = agent / "extensions"
    directory.mkdir(exist_ok=True)
    (directory / "remote-dialogs.js").write_text("""export default function (pi) {
      pi.registerCommand("check-plan", {description: "Review the proposed changes", handler: async (args,ctx) => {
        const cn = args.trim() === "zh";
        const t = (en,zh) => cn ? zh : en;
        const target = await ctx.ui.select(t("Choose a workspace","选择工作区"),[t("Preview","预览环境"),t("Release","正式环境")]);
        const ok = await ctx.ui.confirm(t("Apply these changes?","应用这些更改？"),t("Update the selected workspace.","更新选中的工作区。"));
        const label = await ctx.ui.input(t("Name this revision","命名此修订"),t("Revision name","修订名称"));
        const note = await ctx.ui.editor(t("Edit the release note","编辑发布说明"),"Initial draft");
        ctx.ui.notify("Reviewed: " + JSON.stringify([target,ok,label,note]),"info");
      }});
      pi.registerCommand("desktop-plan",{description:"Confirm on the desktop",handler:async (_,ctx)=>{
        ctx.ui.notify("Ready for final review.","info");
        const accepted = await ctx.ui.confirm("Publish release notes?","Share the reviewed changes with your workspace.");
        ctx.ui.notify("Desktop approved: "+accepted,"info");
      }});
      pi.registerCommand("expire-plan", {description: "Expire a pending request",handler: async (_,ctx) => {
        const value = await ctx.ui.confirm("Expiring request","Wait for the timer.",{timeout:1200});
        ctx.ui.notify("Expired: " + value,"info");
      }});
    }""")

def install_read_question(agent: Path):
    directory = agent / "extensions"
    directory.mkdir(exist_ok=True)
    (directory / "approve-read.js").write_text("""export default function (pi) {
      pi.on("tool_call",async (event,ctx) => {
        if (event.toolName !== "read") return;
        const yes = await ctx.ui.confirm("Read workspace file?","Allow the agent to inspect the fixture.");
        if (!yes) return {block:true,reason:"Read declined"};
        ctx.ui.notify("Read approved","info");
      });
    }""")

def install_repeated(agent: Path):
    directory = agent / "extensions"
    directory.mkdir(exist_ok=True)
    (directory / "five-approvals.js").write_text("""export default function (pi) {
      pi.registerCommand("approve-five", {description:"Review five changes",handler:async (_,ctx) => {
        for (let i = 0; i < 5; i++) {
          if (!await ctx.ui.confirm("Review each change","Approve the selected revision?")) return;
        }
        await ctx.ui.confirm("All changes approved","Five replies reached the desktop.");
      }});
    }""")
