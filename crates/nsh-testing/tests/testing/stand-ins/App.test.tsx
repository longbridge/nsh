// The app awaits `ask`, which answers at once, as any export may be awaited.
import { expect, open, test } from "nsh/test";

test("a function stands in for an export that answers at once", async () => {
  const asked: string[] = [];
  const app = await open("./App.tsx", {
    modules: {
      "test/agents": {
        "Agents.ask": (action: string) => {
          asked.push(action);
          return { installed: true };
        },
      },
    },
  });
  await app.press("Ask");
  await app.waitFor("text:installed true");
  expect(asked).toEqual(["setup"]);
});

test("what it throws rejects the app's promise", async () => {
  const app = await open("./App.tsx", {
    modules: {
      "test/agents": {
        "Agents.ask": () => {
          throw new Error("no agents");
        },
      },
    },
  });
  await app.press("Ask");
  await app.waitFor("text:rejected no agents");
});

test("a function stands in for an export that returns nothing", async () => {
  const quits: number[] = [];
  const app = await open("./App.tsx", {
    modules: { "test/agents": { "Agents.quit": () => void quits.push(1) } },
  });
  await app.press("Quit");
  await app.waitFor("text:quit");
  expect(quits).toEqual([1]);
});

test("a value the test works out stands in", async () => {
  const granted: (boolean | null)[] = [true, false, null];
  for (const allowed of granted) {
    const app = await open("./App.tsx", { modules: { "test/agents": { "Agents.allowed": allowed } } });
    expect(app.shows(`text:allowed ${allowed}`)).toBe(true);
  }
});

test("values of each kind stand in", async () => {
  const app = await open("./App.tsx", {
    modules: { "test/agents": { "Agents.name": "rex", "Agents.allowed": true, "Agents.ask": { installed: false } } },
  });
  expect(app.shows("text:allowed true")).toBe(true);
  await app.press("Name");
  expect(app.shows("text:name rex")).toBe(true);
  await app.press("Ask");
  await app.waitFor("text:installed false");
});
