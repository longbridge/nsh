// A web view's bridge (`webBridge` in `nsh.js`) as a file: the player's
// page loads it in the web view's HTML by URL (`<script src>`, its token in
// `data-nsh-token`), so a page served with a strict `script-src` ('self'),
// which the web view inherits, runs it.
(() => {
  const token = document.currentScript.dataset.nshToken;
  let port = null;
  const queue = [];
  const text = String, { apply } = Reflect, post = MessagePort.prototype.postMessage;
  const tell = (data) => apply(post, port, [data]);
  window.nsh = { postMessage(data) { port ? tell(text(data)) : queue.push(text(data)); } };
  // What the player cannot hear from this frame goes to it as objects; the
  // page's own messages are strings.
  let closes = false, taken = false;
  addEventListener("pointerdown", (e) => {
    if (e.isTrusted && port) tell({ press: [e.clientX, e.clientY] });
  }, true);
  const escape = (e) => {
    if (!e.isTrusted || e.key !== "Escape") return;
    const down = e.type === "keydown" && !e.repeat;
    if (down) {
      taken = closes && !!port && !e.isComposing && e.keyCode !== 229
        && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey;
    }
    // Its repeats and release are kept from the page with it.
    if (taken) {
      e.preventDefault();
      e.stopImmediatePropagation();
      if (down) tell({ escape: true });
    }
    if (e.type === "keyup") taken = false;
  };
  addEventListener("keydown", escape, true);
  addEventListener("keyup", escape, true);
  addEventListener("message", (e) => {
    if (port || e.source !== parent || e.data !== "nsh:web" || !e.ports[0]) return;
    e.stopImmediatePropagation();
    port = e.ports[0];
    const { origin } = e;
    port.onmessage = (m) => {
      const d = m.data;
      if (d && d.eval != null) { try { (0, eval)(String(d.eval)); } catch (err) { console.error(err); } }
      else if (d && d.go) history.go(d.go);
      else if (d && d.message != null) dispatchEvent(new MessageEvent("message", { data: d.message, origin, source: parent }));
      else if (d && d.closes != null) closes = !!d.closes;
    };
    tell(token);
    for (const data of queue.splice(0)) tell(text(data));
  });
})();
