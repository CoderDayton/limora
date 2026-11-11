// Installed by Limora (limora-resume). Tells the Limora session this
// OpenCode runs in which conversation is open, so it can be resumed in it
// after a restart. Does nothing outside a Limora session.
import { renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const POLL_MS = 250;

function setup(api) {
  const folder = process.env.LIMORA_SESSION;
  if (!folder) return;
  // Sessions seen created, for subagents the cache does not hold yet.
  const parents = new Map();
  let reported;

  // The conversation a subagent belongs to, so a subagent never takes the pane.
  function root(id) {
    const seen = new Set();
    while (typeof id === "string" && !seen.has(id)) {
      seen.add(id);
      const session = api.data.session.get(id) ?? parents.get(id);
      if (!session) return undefined;
      if (!session.parentID) return id;
      id = session.parentID;
    }
    return undefined;
  }

  function sync() {
    const route = api.ui.router.current();
    const id = route?.type === "session" ? root(route.sessionID) : undefined;
    if (!id || id === reported) return;
    const report = {
      agent: "opencode",
      pid: process.pid,
      thread: "",
      hook: { session_id: id, cwd: process.cwd() },
    };
    const temporary = join(folder, `.agent.${process.pid}`);
    try {
      writeFileSync(temporary, JSON.stringify(report) + "\n");
      renameSync(temporary, join(folder, "agent.json"));
      reported = id;
    } catch {
      // The session folder may be gone; try again on the next poll.
    }
  }

  const unsubscribe = api.data.listen(({ details: event }) => {
    if (event?.type === "session.created" && event.data?.sessionID) {
      parents.set(event.data.sessionID, { parentID: event.data.parentID });
    }
  });
  sync();
  // The router has no change event.
  const timer = setInterval(sync, POLL_MS);
  timer.unref?.();
  return () => {
    clearInterval(timer);
    unsubscribe();
  };
}

export default { id: "limora-resume", setup };
