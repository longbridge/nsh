import { spawn } from "process";

export type Provider = "Claude" | "Codex";

/** Why a local reply failed: one plain sentence, and what the CLI said. */
export type Failure = { text: string; detail: string };

/** Runs one turn of `provider`: gives its text as it comes, then `done`; the function given back ends it. */
export type Ask = (provider: Provider, prompt: string, text: (chunk: string) => void, done: (failure?: Failure) => void) => () => void;

/** The sentence for what went wrong once the CLI ran, from what it printed. */
export function explain(provider: Provider, said: string): string {
  const command = provider.toLowerCase();
  if (/unexpected argument|unknown option|unrecognized (option|argument)/i.test(said)) return `This ${command} CLI is too old for the gallery. Update it, then retry.`;
  if (/\b(log(ged)? ?in|sign(ed)? ?in|auth|authenticat(e|ed|ion)|unauthori[sz]ed|credentials?|api key|401)\b/i.test(said)) return `The ${command} CLI is not signed in. Run ${command} in a terminal once, then retry.`;
  return `The ${command} CLI stopped before it answered.`;
}

/** Why the CLI never ran: only here can it be missing. What it prints itself may say "not found" of anything. */
export function notStarted(provider: Provider, error: unknown): Failure {
  const command = provider.toLowerCase();
  const detail = error instanceof Error ? error.message : String(error);
  const missing = (error as { code?: string } | null)?.code === "ENOENT" || /ENOENT|No such file/i.test(detail);
  return { text: missing ? `The ${command} CLI is not installed here, or not on the app's PATH.` : `The ${command} CLI could not be started.`, detail };
}

/** Runs one local CLI turn. Credentials stay in the CLI's own login store. */
export const localReply: Ask = (provider, prompt, text, done) => {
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
    stopped = true;
    if (result.errorCode === "ENOENT") return done(notStarted(provider, new Error(`ENOENT: ${result.error}`)));
    if (result.code !== 0 || result.error || failure || !output) {
      const said = [result.error, failure, stderr.trim()].filter(Boolean).join("\n") || `${command} exited with ${result.code ?? result.signal ?? "no reply"}`;
      done({ text: explain(provider, said), detail: said });
    } else done();
  });
  child.write(prompt);
  child.end();
  return () => {
    if (stopped) return;
    stopped = true;
    child.kill();
  };
};
