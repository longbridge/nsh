// The Stocks demo on a manual clock: the portfolio, its ranges, sorting and
// hidden amounts, a stock beside the watchlist, and orders that change the
// account: one that fills at once, one that waits for its price and is
// cancelled, one the account cannot pay for.
import { type App, expect, open, test } from "nsh/test";

const desktop = { platform: "macos", width: 1440, height: 1000, clock: {} } as const;
const phone = { platform: "ios", width: 390, height: 844, clock: {} } as const;

const start = async (o: typeof desktop | typeof phone) => {
  const app = await open("../App.tsx", o);
  // The desktop's gallery opens on its first demo, this one.
  if (o === phone) await app.press("label:Stocks");
  await app.waitFor("Composite");
  return app;
};

/** The stock codes of the holdings, from the top. */
const held = (app: App) => {
  const texts = app.texts();
  const codes = texts.slice(texts.indexOf("Holdings"), texts.findIndex((t) => /^\d+ stocks?$/.test(t)));
  return codes.filter((t) => /^[A-Z]{4}$/.test(t));
};

test("the portfolio opens first: its value, allocation, holdings and orders", async () => {
  const app = await start(desktop);
  for (const text of ["Total value", "Composition", "Moved most today", "Max drawdown", "Allocation", "Technology", "Holdings", "7 stocks", "Orders", "Sold 20 HLRB", "Today's gain"]) {
    expect(app.texts()).toContain(text);
  }
  expect(app.texts()).toContain("past 3 months");
  await app.press("1D");
  await app.waitFor("today");
  await app.press("Holdings >> nth=0");
  await app.press("Show all 11");
  await app.waitFor("Bought 400 ZNTH");
  await app.press("Show fewer");
  await app.waitFor("Bought 400 ZNTH", { state: "gone" });
});

test("the holdings sort by a title, and turn around with a second press", async () => {
  const app = await start(desktop);
  await app.press("label:Sort by stock");
  const down = held(app);
  expect(down).toEqual([...down].sort());
  await app.press("label:Sort by stock");
  expect(held(app)).toEqual([...down].reverse());
});

test("hidden amounts leave no dollars on the page, and come back", async () => {
  const app = await start(desktop);
  const dollars = () => app.texts().filter((t) => /\$\d/.test(t));
  expect(dollars().length).toBeGreaterThan(10);
  await app.press("label:Hide amounts");
  expect(dollars()).toEqual([]);
  await app.press("label:Show amounts");
  expect(dollars().length).toBeGreaterThan(10);
});

test("a marketable buy fills at once and becomes a position", async () => {
  const app = await start(desktop);
  await app.press("label:Orbex Freight");
  await app.waitFor("Order book");
  expect(app.shows("Your position")).toBe(false);
  await app.press("Buy");
  await app.waitFor("Buy ORBX");
  // Well over the last price: it crosses.
  for (let i = 0; i < 3; i++) await app.press("label:Raise the price");
  await app.press("Review buy");
  await app.press("Place buy order");
  await app.waitFor("Your position");
  await app.press("label:Portfolio");
  await app.waitFor("Bought 100 ORBX");
  expect(held(app)).toContain("ORBX");
  expect(app.texts()).toContain("8 stocks");
});

test("a limit away from the price waits, holds its cash and can be cancelled", async () => {
  const app = await start(desktop);
  await app.press("label:Orbex Freight");
  await app.press("Buy");
  await app.waitFor("Buy ORBX");
  const power = () => app.texts().find((t) => t.endsWith("buying power"))?.replace(/^.* of /, "");
  const before = power();
  for (let i = 0; i < 40; i++) await app.press("label:Lower the price");
  await app.press("Review buy");
  await app.press("Place buy order");
  await app.waitFor("Buy ORBX", { state: "gone" });
  await app.press("Buy");
  await app.waitFor("Buy ORBX");
  expect(power()).not.toBe(before);
  await app.keyboard.press("escape");
  await app.press("label:Portfolio");
  await app.waitFor("Buy 100 ORBX");
  await app.press("label:Cancel the order for ORBX");
  await app.waitFor("Cancelled");
  expect(held(app)).not.toContain("ORBX");
});

test("an order the account cannot cover says why and cannot be reviewed", async () => {
  const app = await start(desktop);
  await app.press("label:Orbex Freight");
  await app.press("Sell");
  await app.waitFor("You hold no ORBX to sell");
  expect(app.enabled("label:Review sell")).toBe(false);
});

test("a phone pushes the portfolio, and a stock over it", async () => {
  const app = await start(phone);
  expect(app.shows("Total value")).toBe(false);
  await app.press("label:Portfolio");
  await app.waitFor("Total value");
  await app.press("label:Open Kelpwise Foods >> nth=0");
  await app.waitFor("Order book");
  await app.waitFor("Your position");
});
