// Installed by Limora (limora-resume). Tells the Limora session this Amp
// runs in which thread is open, so it can be resumed in it after a restart.
// Does nothing outside a Limora session.
import { renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export default function (amp: any) {
  const folder = process.env.LIMORA_SESSION;
  if (!folder) return;
  amp.on("session.start", (event: any) => {
    const id = event?.thread?.id;
    // A subagent's thread names its parent; only the thread in the pane counts.
    if (typeof id !== "string" || id.length === 0 || event.thread.parentThreadID) return;
    const body = { agent: "amp", pid: process.pid, thread: "", hook: { session_id: id, cwd: process.cwd() } };
    const temporary = join(folder, `.agent.${process.pid}`);
    try {
      writeFileSync(temporary, JSON.stringify(body) + "\n");
      renameSync(temporary, join(folder, "agent.json"));
    } catch {
      // The session folder may be gone.
    }
  });
}
