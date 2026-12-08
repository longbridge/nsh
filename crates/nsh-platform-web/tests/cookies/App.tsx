// What the app's own server saw of the page's cookies, reached through the
// dev server's `web.proxy` (`backend.py`), and what the page's scripts see
// of them. `App.test.tsx` runs it in Chrome
// (`nsh test crates/nsh-platform-web/tests/cookies --target web`).
import { mount, signal, Text, View } from "nsh";

function App() {
  const server = signal("waiting");
  fetch("/api/whoami")
    .then((response) => response.text())
    .then(
      (text) => server.set(text),
      (error) => server.set(`failed: ${error}`),
    );
  // The page's `document` when the app's realm has one: its `cookie` is what
  // the page's scripts can read.
  const page: unknown = Reflect.get(globalThis, "document");
  const cookie = page && typeof page === "object" && "cookie" in page ? String(page.cookie) : null;
  return (
    <View style={{ flex: 1, padding: 16, gap: 12 }}>
      <Text>{`Server saw: ${server()}`}</Text>
      <Text>{`Script sees: ${cookie === null ? "no document" : cookie || "none"}`}</Text>
    </View>
  );
}

mount(App);
