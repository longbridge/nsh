import { spawn } from "process";

export type Provider = "Claude" | "Codex";

/** Why a local reply failed: one plain sentence, and what the CLI said. */
export type Failure = { text: string; detail: string };

/** The sentence for what went wrong, from what the CLI printed. */
export function explain(provider: Provider, said: string): string {
  const command = provider.toLowerCase();
  if (/ENOENT|not found|No such file/i.test(said)) return `The ${command} CLI is not installed here, or not on the app's PATH.`;
  if (/unexpected argument|unknown option|unrecognized/i.test(said)) return `This ${command} CLI is too old for the gallery. Update it, then retry.`;
  if (/log ?in|sign ?in|auth|credential|api key|401/i.test(said)) return `The ${command} CLI is not signed in. Run ${command} in a terminal once, then retry.`;
  return `The ${command} CLI stopped before it answered.`;
}

/** Runs one local CLI turn. Credentials stay in the CLI's own login store. */
export function localReply(provider: Provider, prompt: string, text: (chunk: string) => void, done: (failure?: Failure) => void): () => void {
  const command = provider === "Claude" ? "claude" : "codex";
  const args = provider === "Claude"
    ? ["--print", "--verbose", "--output-format", "stream-json", "--include-partial-messages", "--tools", "", "--strict-mcp-config", "--no-session-persistence"]
    : ["exec", "--json", "--skip-git-repo-check", "--ephemeral", "--sandbox", "read-only", "-"];
  let stopped = false;
  let output = false;
  let stderr = "";
  let failure = "";
  const child = spawn(command, args, { stdin: "pipe", lines: true, timeoutMs: 120000 });
  child.on("stdout", (line) => {
    if (stopped) return;
    let event;
    try { event = JSON.parse(line); } catch { return; }
    let chunk = "";
    if (provider === "Claude") {
      const delta = event.type === "stream_event" ? event.event?.delta : undefined;
      if (delta?.type === "text_delta") chunk = delta.text ?? "";
      if (event.type === "result") {
        if (event.is_error) failure = event.result || event.errors?.join("\n") || "is_error";
        else if (!output) chunk = event.result ?? "";
      }
    } else {
      if (event.type === "item.completed" && event.item?.type === "agent_message") chunk = event.item.text ?? "";
      if (event.type === "error" || event.type === "turn.failed") failure = event.message || event.error?.message || event.type;
    }
    if (chunk) { output = true; text(chunk); }
  });
  child.on("stderr", (chunk) => { stderr = (stderr + chunk + "\n").slice(-3000); });
  child.on("exit", (result) => {
    if (stopped) return;
    if (result.code !== 0 || result.error || failure || !output) {
      const said = [result.error, failure, stderr.trim()].filter(Boolean).join("\n") || `${command} exited with ${result.code ?? result.signal ?? "no reply"}`;
      done({ text: explain(provider, said), detail: said });
    } else done();
  });
  child.write(prompt);
  child.end();
  return () => { stopped = true; child.kill(); };
}
