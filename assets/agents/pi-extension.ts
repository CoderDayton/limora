// Installed by Limora (limora-resume). Tells the Limora session this pi or
// omp runs in which conversation is open, so it can be resumed in it after
// a restart. Does nothing outside a Limora session.
import { renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";

// Limora puts the agent's name here when it installs the file.
const AGENT = "__AGENT__";

export default function (pi: any) {
  const folder = process.env.LIMORA_SESSION;
  if (!folder) return;

  function report(ctx: any) {
    // Subagents run without a UI; only the conversation in the pane counts.
    if (ctx?.hasUI !== true) return;
    let id: unknown;
    try {
      id = ctx.sessionManager?.getSessionId?.();
    } catch {
      return;
    }
    if (typeof id !== "string" || id.length === 0) return;
    const body = { agent: AGENT, pid: process.pid, thread: "", hook: { session_id: id, cwd: process.cwd() } };
    const temporary = join(folder!, `.agent.${process.pid}`);
    try {
      writeFileSync(temporary, JSON.stringify(body) + "\n");
      renameSync(temporary, join(folder!, "agent.json"));
    } catch {
      // The session folder may be gone.
    }
  }

  pi.on("session_start", (_event: unknown, ctx: any) => report(ctx));
  pi.on("session_switch", (_event: unknown, ctx: any) => report(ctx));
}
