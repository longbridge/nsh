import { mount, signal, Text } from "nsh";

// `fetch` through the engine on ts-lite: one request the capabilities
// grant, one they do not.
const granted = signal("loading");
const denied = signal("loading");
fetch("https://api.example.com/hello")
  .then((r: Response): Promise<string> => r.text())
  .then((t: string): void => granted.set(`granted: ${t}`));
fetch("https://other.example/").then(
  (): void => denied.set("denied: resolved"),
  (e: Error): void => denied.set(`denied: ${(e as Error & { code: string }).code}`),
);
mount(() => (
  <>
    <Text>{granted()}</Text>
    <Text>{denied()}</Text>
  </>
));
