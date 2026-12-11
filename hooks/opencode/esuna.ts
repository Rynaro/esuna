import { execFile } from "node:child_process"

function rewrite(command: string): Promise<string | null> {
  if (process.env.ESUNA_DISABLED === "1") return Promise.resolve(null)
  return new Promise((resolve) => {
    execFile(
      "esuna",
      ["hook", "opencode", "--", command],
      { timeout: 2000 },
      (err, stdout) => {
        if (err) return resolve(null)
        try {
          const parsed = JSON.parse(String(stdout))
          resolve(
            typeof parsed.command === "string" && parsed.command !== command
              ? parsed.command
              : null,
          )
        } catch {
          resolve(null)
        }
      },
    )
  })
}

async function apply(tool: unknown, container: { command?: string } | undefined) {
  if (!container || typeof container.command !== "string") return
  const name = String(tool ?? "").toLowerCase()
  if (name !== "bash" && name !== "shell") return
  const next = await rewrite(container.command)
  if (next) container.command = next
}

const EsunaOpenCodePlugin = {
  id: "esuna",
  async setup(ctx: any) {
    await ctx?.tool?.hook?.("execute.before", (event: any) =>
      apply(event?.tool, event?.input),
    )
  },
  async server() {
    return {
      "tool.execute.before": (input: any, output: any) =>
        apply(input?.tool, output?.args),
    }
  },
}

export default EsunaOpenCodePlugin
