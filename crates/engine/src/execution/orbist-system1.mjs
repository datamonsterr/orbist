import { spawnSync } from "node:child_process"

const binary = "orbist"

function after(ctx, input, output) {
  if (!output || output.error != null || typeof output.output !== "string") return
  const session_id = input.sessionID ?? input.sessionId ?? input.session?.id ?? process.env.ORBIST_SYSTEM1_SESSION
  const call_id = input.callID ?? input.callId ?? input.id
  const cwd = input.cwd ?? ctx.directory ?? ctx.worktree ?? process.cwd()
  if (!session_id || !call_id) return
  try {
    const child = spawnSync(binary, ["hook", "opencode", "execute.after"], {
      input: JSON.stringify({ session_id, call_id, cwd, result: output.output }),
      encoding: "utf8",
      timeout: 2000,
      stdio: ["pipe", "pipe", "ignore"]
    })
    if (child.error || child.status !== 0 || !child.stdout) return
    const { result } = JSON.parse(child.stdout)
    if (typeof result === "string") output.output = result
  } catch {}
}

export default {
  id: "orbist-system1",
  async setup(ctx) {
    await ctx.tool.hook("execute.after", event => {
      if (event.status === "completed") after(ctx, event, event.result)
    })
  },
  async server(ctx) {
    return { "tool.execute.after": async (input, output) => after(ctx, input, output) }
  }
}
