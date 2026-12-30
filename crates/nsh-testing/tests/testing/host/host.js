// The page's host of the tests: answers `echo` with its argument, throws
// for `fail`, returns what is not JSON for `big`, never answers `slow`,
// answers `later` after 500 ms of its timers, and sends two events before
// the app starts. Of the URLs the app opens it takes `lb:`'s, `lb://quote`
// by a promise, `lb://busy` after 250 ms of work and `lb://later` after 500 ms
// of its timers, and throws for `lb://fail`.
export function createHost(player) {
  player.hostEvent("tick", 1);
  player.hostEvent("tick", 2);
  return {
    async call(name, args) {
      if (name === "note") player.hostEvent("noted", args);
      if (name === "fail") throw new Error("boom");
      if (name === "big") return 1n;
      if (name === "slow") return new Promise(() => {});
      if (name === "later") return new Promise((resolve) => setTimeout(() => resolve("late"), 500));
      return args;
    },
    openUrl(url) {
      if (url === "lb://quote") return Promise.resolve(true);
      if (url === "lb://busy") {
        const started = Date.now();
        while (Date.now() - started < 250);
      }
      if (url === "lb://later") return new Promise((resolve) => setTimeout(() => resolve(true), 500));
      if (url === "lb://fail") throw new Error("boom");
      return url.startsWith("lb:");
    },
  };
}
