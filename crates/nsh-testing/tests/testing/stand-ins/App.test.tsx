import { expect, open, test } from "nsh/test";

test("a function stands in for an export that answers at once", async () => {
  const asked: string[] = [];
  const answer = (action: string) => {
    asked.push(action);
    return { installed: true };
  };
  const app = await open("./App.tsx", {
    modules: { "test/agents": { "Agents.ask": answer, "Agent.find": answer } },
  });
  for (const button of ["Ask", "Find"]) {
    await app.press(button);
    await app.waitFor("text:installed true");
    await app.press("Quit");
    await app.waitFor("text:quit");
  }
  expect(asked).toEqual(["setup", "rex"]);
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
  const quits: string[] = [];
  const app = await open("./App.tsx", {
    modules: {
      "test/agents": {
        "Agents.quit": () => void quits.push("quit"),
        "Agent.forget": () => void quits.push("forget"),
      },
    },
  });
  await app.press("Quit");
  await app.waitFor("text:quit");
  expect(quits).toEqual(["quit", "forget"]);
});

// On QuickJS the app gets the promise; on nshs its type has no room for one.
test("a function for an export of a type of its own gives no value of it", async () => {
  const calls: string[] = [];
  const app = await open("./App.tsx", {
    modules: {
      "test/agents": {
        "Agents.name": () => void calls.push("name"),
        "Agent.count": () => void calls.push("count"),
      },
    },
  });
  await app.press("Name");
  await app.waitFor("text:/^name .object Promise.$|^threw `name` gives a `string` at once/");
  await app.press("Count");
  await app.waitFor("text:/^count .object Promise.$|^threw `count` gives a `number` at once/");
  const threw = app.shows("text:/^threw/");
  expect(calls).toEqual(threw ? [] : ["name", "count"]);
});

test("a value the test works out stands in", async () => {
  const granted: (boolean | null)[] = [true, null];
  for (const allowed of granted) {
    const app = await open("./App.tsx", { modules: { "test/agents": { "Agents.allowed": allowed } } });
    expect(app.shows(`text:allowed ${allowed}`)).toBe(true);
  }
});

test("values of each kind stand in", async () => {
  const app = await open("./App.tsx", {
    modules: {
      "test/agents": { "Agents.name": "rex", "Agent.count": 2, "Agents.allowed": true, "Agents.ask": { installed: false } },
    },
  });
  expect(app.shows("text:allowed true")).toBe(true);
  await app.press("Name");
  expect(app.shows("text:name rex")).toBe(true);
  await app.press("Count");
  expect(app.shows("text:count 2")).toBe(true);
  await app.press("Ask");
  await app.waitFor("text:installed false");
});
