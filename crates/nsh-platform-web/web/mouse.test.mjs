import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';

const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
const { Player } = await import('data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player };').toString('base64'));

// A mouse's pointer fields: no tilt, and the pressure the DOM gives a mouse
// (0.5 with a button held, else 0).
const pointer = (pressedButton, atRest = false) =>
  ({ pointerType: 'mouse', pressure: pressedButton ? 0.5 : 0, tiltX: 0, tiltY: 0, atRest });

test('mouse motion visits nested listeners inside out, including with buttons down, with MouseEvent payloads', () => {
  const root = { parentNode: null, contains: (el) => el === child };
  const outer = { _id: 2, parentNode: root, _events: new Set(['onMouseMove']), getBoundingClientRect: () => ({ left: 10, top: 20 }) };
  const child = { _id: 3, parentNode: outer, _events: new Set(['onMouseMove']), getBoundingClientRect: () => ({ left: 30, top: 50 }) };
  globalThis.document = { elementFromPoint: () => child };
  globalThis.getComputedStyle = () => ({ transform: 'none', width: '100px', height: '100px' });
  const player = Object.create(Player.prototype);
  player.root = root;
  player.mouseTracked = new Set([2, 3]);
  const sent = [];
  player.event = (...args) => sent.push(args);
  player.point = (e) => [e.clientX, e.clientY];
  const modifiers = { control: false, alt: false, shift: true, platform: false };
  const mouse = (x, y, pressedButton) => ({ position: { x, y }, pagePosition: { x: 45, y: 75 }, modifiers, pressedButton, ...pointer(pressedButton) });
  const event = { pointerType: 'mouse', clientX: 45, clientY: 75, buttons: 1, shiftKey: true, target: outer };
  player.mouseMoved(event);
  assert.deepEqual(sent, [[3, 'onMouseMove', mouse(15, 25, 'left')], [2, 'onMouseMove', mouse(35, 55, 'left')]]);
  sent.length = 0;
  child._events.clear();
  player.mouseMoved({ ...event, buttons: 0 });
  assert.deepEqual(sent, [[2, 'onMouseMove', mouse(35, 55, null)]]);
  sent.length = 0;
  // The first button held names it: right and middle together are right.
  player.mouseMoved({ ...event, buttons: 6 });
  assert.deepEqual(sent, [[2, 'onMouseMove', mouse(35, 55, 'right')]]);
  sent.length = 0;
  for (const pointerType of ['touch', 'pen']) player.mouseMoved({ ...event, pointerType });
  assert.equal(sent.length, 0);
  player.mouseTracked.clear();
  document.elementFromPoint = () => { throw Error('unneeded hit test'); };
  player.mouseMoved(event);
  player.mouseTracked.add(2);
  document.elementFromPoint = () => null;
  player.mouseMoved(event);
  document.elementFromPoint = () => ({});
  player.mouseMoved(event);
  assert.equal(sent.length, 0, 'capture outside the player dispatches no move');
  delete globalThis.document;
  delete globalThis.getComputedStyle;
});

test('a binding reads mouse positions over a child without sending events or taking the drag', () => {
  const listeners = {};
  const root = { parentNode: null, contains: (el) => el === child };
  const outer = {
    _id: 2, parentNode: root,
    getBoundingClientRect: () => ({ left: 10, top: 20 }),
    addEventListener: (type, f) => (listeners[type] = f),
  };
  const child = { _id: 3, parentNode: outer };
  globalThis.document = { elementFromPoint: () => child };
  globalThis.getComputedStyle = () => ({ transform: 'none', width: '100px', height: '100px' });
  const values = [], events = [];
  const player = Object.assign(Object.create(Player.prototype), {
    root, views: new Map([[2, outer]]), mouseTracked: new Set(), wheelTracked: new Set(),
    updateFocusable() {}, updateTouchAction() {},
    point: (e) => [e.clientX, e.clientY],
    call: (f) => f({ nsh_mouse_values: (...args) => values.push(args) }),
    event: (...args) => events.push(args),
  });
  player.op_e(['e', 2, ['mouseValues']]);
  // A view coming under a still mouse gets an initial position too.
  player.hover = [22, 32];
  const enter = { pointerType: 'mouse', clientX: 22, clientY: 32, buttons: 0, timeStamp: 1 };
  listeners.pointerenter({ ...enter, pointerType: 'touch' });
  listeners.pointerenter(enter);
  listeners.pointerenter(enter); // duplicate over hit slop
  assert.deepEqual(values, [[2, 12, 12]]);
  player.mouseMoved({ ...enter, pointerType: 'touch', clientX: 31 });
  player.mouseMoved({ ...enter, clientX: 42, clientY: 53, buttons: 1 });
  player.hover = [42, 53];
  outer.getBoundingClientRect = () => ({ left: 20, top: 25 });
  player.mouseMoved({ ...enter, clientX: 42, clientY: 53 });
  assert.deepEqual(values, [[2, 12, 12], [2, 32, 33]]);
  player.modifiersChanged({ key: 'Shift', shiftKey: true });
  assert.deepEqual(values[2], [2, 22, 28]);
  assert.deepEqual(events, []);
  // A listener carries the same position in its event. No second write.
  player.op_e(['e', 2, ['mouseValues', 'onMouseMove']]);
  player.mouseMoved({ ...enter, clientX: 42, clientY: 53 });
  player.modifiersChanged({ key: 'Shift', shiftKey: false });
  player.mouseMoved({ ...enter, clientX: 38, clientY: 51 });
  assert.equal(events.length, 3);
  assert.ok(events[0][2].atRest && !events[0][2].modifierChange);
  assert.ok(events[1][2].atRest && events[1][2].modifierChange);
  assert.deepEqual(events[2][2].position, { x: 18, y: 26 });
  listeners.pointerleave({ ...enter, clientX: 180 });
  player.op_e(['e', 2, []]);
  assert.equal(player.mouseTracked.size, 0);
  listeners.pointerenter({ ...enter, timeStamp: 2 });
  assert.equal(values.length, 3);
  delete globalThis.document;
  delete globalThis.getComputedStyle;
});

test('a move that enters a view moved by its own binding takes one position', () => {
  const listeners = {};
  let left = 40;
  const root = { parentNode: null, contains: (el) => el === view };
  const view = {
    _id: 2, parentNode: root,
    getBoundingClientRect: () => ({ left, top: 0 }),
    addEventListener: (type, f) => (listeners[type] = f),
  };
  globalThis.document = { elementFromPoint: () => view };
  globalThis.getComputedStyle = () => ({ transform: 'none', width: '200px', height: '40px' });
  const values = [];
  const player = Object.assign(Object.create(Player.prototype), {
    root, views: new Map([[2, view]]), mouseTracked: new Set(), wheelTracked: new Set(),
    updateFocusable() {}, updateTouchAction() {},
    point: (e) => [e.clientX, e.clientY],
    // Its x drives its own translateX as soon as WASM returns.
    call: (f) => f({ nsh_mouse_values: (_, x) => { values.push(x); left = 40 + x; } }),
  });
  player.op_e(['e', 2, ['mouseValues']]);
  player.hover = [5, 5];
  const at = { pointerType: 'mouse', clientX: 60, clientY: 10, buttons: 0, timeStamp: 1 };
  listeners.pointerenter(at);
  player.mouseMoved(at);
  assert.deepEqual(values, [20]);
  delete globalThis.document;
  delete globalThis.getComputedStyle;
});

test('a child moving its parent cannot change the parent position in the same mouse move', () => {
  let shift = 0, picks = 0;
  const root = { parentNode: null, contains: (el) => el === child };
  const outer = {
    _id: 2, parentNode: root, _hoverIn: true, _events: new Set(['mouseValues', 'onMouseMove']),
    getBoundingClientRect: () => ({ left: shift, top: 10 }),
  };
  const child = {
    _id: 3, parentNode: outer, _hoverIn: true, _events: new Set(['mouseValues']),
    getBoundingClientRect: () => ({ left: shift, top: 20 }),
  };
  globalThis.document = { elementFromPoint() { picks++; return child; } };
  globalThis.getComputedStyle = () => ({ transform: 'none', width: '100px', height: '100px' });
  const samples = [];
  const write = (id, x, y) => {
    samples.push([id, x, y]);
    // The child's x drives the parent's translateX as soon as WASM returns.
    if (id === 3) shift = x;
  };
  const player = Object.assign(Object.create(Player.prototype), {
    root, mouseTracked: new Set([2, 3]),
    point: (e) => [e.clientX, e.clientY],
    call: (f) => f({ nsh_mouse_values: write }),
    event: (id, kind, { position }) => write(id, position.x, position.y),
  });
  player.mouseMoved({ pointerType: 'mouse', clientX: 40, clientY: 30, buttons: 0 });
  assert.deepEqual(samples, [[3, 40, 10], [2, 40, 20]]);
  assert.equal(picks, 1);
  // The key makes a fresh sample, this time with the listener on the child.
  samples.length = 0;
  player.hover = [40, 30];
  outer._events.delete('onMouseMove');
  child._events.add('onMouseMove');
  player.modifiersChanged({ key: 'Shift', shiftKey: true });
  assert.deepEqual(samples, [[3, 0, 10], [2, 0, 20]]);
  assert.equal(picks, 2);
  delete globalThis.document;
  delete globalThis.getComputedStyle;
});

test('entering and leaving carry the mouse where it is, and a modifier key moves the mouse where it rests', () => {
  const root = { parentNode: null, contains: () => true };
  const listeners = {};
  const view = {
    _id: 4, parentNode: root, _events: new Set(['onMouseEnter', 'onMouseLeave', 'onMouseMove']),
    getBoundingClientRect: () => ({ left: 10, top: 20 }),
    addEventListener: (type, f) => (listeners[type] = f),
  };
  globalThis.document = { elementFromPoint: () => view };
  globalThis.getComputedStyle = () => ({ transform: 'none', width: '100px', height: '100px' });
  const player = Object.create(Player.prototype);
  player.root = root;
  player.mouseTracked = new Set([4]);
  const sent = [];
  player.event = (...args) => sent.push(args);
  player.point = (e) => [e.clientX, e.clientY];
  const none = { control: false, alt: false, shift: false, platform: false };
  const mouse = (x, y, modifiers = none, pressedButton = null, atRest = false) =>
    ({ position: { x: x - 10, y: y - 20 }, pagePosition: { x, y }, modifiers, pressedButton, ...pointer(pressedButton, atRest) });
  player.installMouse(view);
  // Touches neither enter nor leave.
  listeners.pointerenter({ pointerType: 'touch', clientX: 15, clientY: 25, buttons: 1 });
  listeners.pointerleave({ pointerType: 'touch', clientX: 15, clientY: 25, buttons: 0 });
  assert.equal(sent.length, 0);
  listeners.pointerenter({ pointerType: 'mouse', clientX: 15, clientY: 25, buttons: 4 });
  assert.deepEqual(sent, [[4, 'onMouseEnter', mouse(15, 25, none, 'middle')]]);
  sent.length = 0;
  // Resting there, Shift goes down: a move where it is, with Shift.
  player.hover = [30, 40];
  player.hoverButtons = 0;
  player.modifiersChanged({ key: 'Shift', shiftKey: true });
  assert.deepEqual(sent, [[4, 'onMouseMove', mouse(30, 40, { ...none, shift: true }, null, true)]]);
  sent.length = 0;
  // Not while a button is down, nor for other keys or repeats.
  player.hoverButtons = 1;
  player.modifiersChanged({ key: 'Shift', shiftKey: true });
  player.hoverButtons = 0;
  player.modifiersChanged({ key: 'a' });
  player.modifiersChanged({ key: 'Shift', shiftKey: true, repeat: true });
  assert.equal(sent.length, 0);
  listeners.pointerleave({ pointerType: 'mouse', clientX: 5, clientY: 50, buttons: 0 });
  assert.deepEqual(sent, [[4, 'onMouseLeave', mouse(5, 50)]]);
  sent.length = 0;
  // Once it left, a modifier key moves nothing there.
  player.modifiersChanged({ key: 'Shift', shiftKey: false });
  assert.equal(sent.length, 0);
  // A scroll or an update brings the view under the mouse where it rests: with
  // a tooltip it hears the mouse's first move, listening or not.
  view._events.delete('onMouseMove');
  player.mouseTracked.clear();
  let x = 30;
  for (const tooltip of [false, true]) {
    if (tooltip) view._events.add('firstMove');
    listeners.pointerenter({ pointerType: 'mouse', clientX: x, clientY: 40, buttons: 0 });
    assert.deepEqual(sent, [[4, 'onMouseEnter', mouse(x, 40, none, null, true)]]);
    sent.length = 0;
    for (const clientX of [x, x + 1, x + 2]) player.mouseMoved({ pointerType: 'mouse', clientX, clientY: 40, buttons: 0 });
    assert.deepEqual(sent, tooltip ? [[4, 'onMouseMove', mouse(x + 1, 40)]] : []);
    sent.length = 0;
    listeners.pointerleave({ pointerType: 'mouse', clientX: 5, clientY: 50, buttons: 0 });
    sent.length = 0;
    player.hover = [x, 40];
  }
  delete globalThis.document;
  delete globalThis.getComputedStyle;
});

test('the mouse through the slop of a view enters and leaves it once, and the view stays hovered over its child', () => {
  // The events Chromium sends a view with `hitSlop` while an ancestor listens to them in the capture phase: the
  // slop's `::before` hears them too, as a child of the view, retargeted to it.
  const root = { parentNode: null, contains: () => true };
  const outside = {};
  const icon = {};
  const listeners = { pointerenter: [], pointerleave: [] };
  const view = {
    _id: 4, parentNode: root, _events: new Set(['onMouseEnter', 'onMouseLeave']), _tracked: 2,
    contains: (node) => node === view || node === icon,
    getBoundingClientRect: () => ({ left: 10, top: 20 }),
    addEventListener: (type, f) => listeners[type].push(f),
  };
  globalThis.document = { elementFromPoint: () => view };
  globalThis.getComputedStyle = () => ({ transform: 'none', width: '100px', height: '100px' });
  const player = Object.create(Player.prototype);
  player.root = root;
  const sent = [];
  player.event = (id, kind) => sent.push([id, kind]);
  player.point = (e) => [e.clientX, e.clientY];
  const states = [];
  player.call = (f) => f({ nsh_states: (id, next) => states.push([id, next]) });
  player.installMouse(view);
  player.installHover(view);
  const fire = (type, relatedTarget, timeStamp) => {
    for (const f of listeners[type]) f({ pointerType: 'mouse', clientX: 15, clientY: 25, buttons: 0, relatedTarget, timeStamp });
  };
  // Coming in onto the slop: the view enters, then its `::before`, in one input.
  fire('pointerenter', outside, 100);
  fire('pointerenter', outside, 100);
  assert.deepEqual(sent, [[4, 'onMouseEnter']]);
  assert.deepEqual(states, [[4, 2]]);
  // From the slop onto the icon, and back: the `::before` leaves, then enters again.
  fire('pointerleave', icon, 200);
  fire('pointerenter', icon, 300);
  assert.deepEqual(sent, [[4, 'onMouseEnter']]);
  assert.deepEqual(states, [[4, 2]]);
  // Going out: the `::before` leaves, then the view.
  fire('pointerleave', outside, 400);
  fire('pointerleave', outside, 400);
  assert.deepEqual(sent, [[4, 'onMouseEnter'], [4, 'onMouseLeave']]);
  assert.deepEqual(states, [[4, 2], [4, 0]]);
  // A view taken out from under the mouse hears no leave: the mouse coming back in later enters it all the same.
  fire('pointerenter', outside, 500);
  fire('pointerenter', outside, 600);
  assert.deepEqual(sent, [[4, 'onMouseEnter'], [4, 'onMouseLeave'], [4, 'onMouseEnter'], [4, 'onMouseEnter']]);
  delete globalThis.document;
  delete globalThis.getComputedStyle;
});

test('mouse up names the released button, and a number no button has reports nothing', () => {
  const root = { parentNode: null, contains: (el) => el === child };
  const outer = { _id: 2, parentNode: root, _events: new Set(['onMouseUp']), getBoundingClientRect: () => ({ left: 10, top: 20 }) };
  const child = { _id: 3, parentNode: outer, _events: new Set(['onMouseUp']), getBoundingClientRect: () => ({ left: 30, top: 50 }) };
  globalThis.document = { elementFromPoint: () => child };
  globalThis.getComputedStyle = () => ({ transform: 'none', width: '100px', height: '100px' });
  const player = Object.create(Player.prototype);
  player.root = root;
  const sent = [];
  player.event = (...args) => sent.push(args);
  player.point = (e) => [e.clientX, e.clientY];
  const modifiers = { control: false, alt: false, shift: false, platform: false };
  const mouse = (x, y, button) => ({ position: { x, y }, pagePosition: { x: 45, y: 75 }, modifiers, pressedButton: null, ...pointer(null), button });
  const event = { pointerType: 'mouse', clientX: 45, clientY: 75, buttons: 0, button: 2 };
  // Both listeners around the hit, inside out, hear the right button's release.
  player.mouseUp(event);
  assert.deepEqual(sent, [[3, 'onMouseUp', mouse(15, 25, 'right')], [2, 'onMouseUp', mouse(35, 55, 'right')]]);
  sent.length = 0;
  player.mouseUp({ ...event, button: 5 });
  assert.equal(sent.length, 0, 'a button number the map does not know reports nothing');
  delete globalThis.document;
  delete globalThis.getComputedStyle;
});

test('a view that heard a button go down hears it released anywhere, once', () => {
  const root = { parentNode: null, contains: (el) => [outer, child, other].includes(el) };
  const mkView = (_id, parentNode, events) => ({ _id, parentNode, _events: new Set(events), getBoundingClientRect: () => ({ left: 0, top: 0 }) });
  const outer = mkView(2, root, ['onMouseUp']);
  const child = mkView(3, outer, ['onMouseDown', 'onMouseUp']);
  const other = mkView(4, root, ['onMouseUp']);
  globalThis.getComputedStyle = () => ({ transform: 'none', width: '100px', height: '100px' });
  const player = Object.create(Player.prototype);
  player.root = root;
  let sent = [];
  player.event = (id, kind, e) => sent.push([id, kind, e.button, e.pressedButton]);
  player.point = (e) => [e.clientX, e.clientY];
  const over = (el) => (globalThis.document = { elementFromPoint: () => el });
  const event = (button, buttons, target) => ({ pointerType: 'mouse', pointerId: 1, clientX: 5, clientY: 5, button, buttons, target });
  const take = () => { const all = sent; sent = []; return all; };

  over(child);
  player.buttonDown(event(1, 4, child));
  assert.deepEqual(take(), [[3, 'onMouseDown', 'middle', 'middle']]);
  // Over the view: once, as without the press.
  player.mouseUp(event(1, 0, child));
  assert.deepEqual(take(), [[3, 'onMouseUp', 'middle', null], [2, 'onMouseUp', 'middle', null]]);

  // Two buttons, one released over another view, one outside the app.
  player.buttonDown(event(0, 1, child));
  player.buttonDown(event(2, 3, child));
  take();
  over(other);
  player.mouseUp(event(2, 1, child));
  assert.deepEqual(take(), [[3, 'onMouseUp', 'right', 'left'], [4, 'onMouseUp', 'right', 'left']]);
  over(null);
  player.mouseUp(event(0, 0, null));
  assert.deepEqual(take(), [[3, 'onMouseUp', 'left', null]]);
  player.mouseUp(event(0, 0, null));
  assert.deepEqual(take(), []);

  // Two held, one let go where no event came: the next move tells.
  player.buttonDown(event(1, 4, child));
  player.buttonDown(event(2, 6, child));
  take();
  player.buttonsLost(event(-1, 4, null));
  assert.deepEqual(take(), [[3, 'onMouseUp', 'right', 'middle']]);
  player.buttonsLost(event(-1, 4, null));
  assert.deepEqual(take(), []);

  // The browser takes the mouse; a removed view hears nothing.
  player.buttonDown(event(1, 4, child));
  take();
  player.buttonsLost(event(-1, 0, null));
  assert.deepEqual(take(), [[3, 'onMouseUp', 'middle', null]]);
  // The browser kept a release, and the next press comes before any move.
  player.buttonDown(event(2, 2, child));
  take();
  over(other);
  player.buttonDown(event(2, 2, other));
  assert.deepEqual(take(), [[3, 'onMouseUp', 'right', 'right']]);
  over(null);
  player.buttonDown(event(1, 4, child));
  take();
  child._removing = true;
  player.mouseUp(event(1, 0, null));
  assert.deepEqual(take(), []);
  delete globalThis.document;
  delete globalThis.getComputedStyle;
});

test('auxClick tracks non-primary buttons, chorded transitions, slop, consumption, removal and common ancestors', () => {
  const mkView = (id, parentNode, events, left = 0, top = 0, extra = {}) => ({
    _id: id,
    parentNode,
    _events: new Set(events),
    getBoundingClientRect: () => ({ left, top, right: left + 100, bottom: top + 40 }),
    ...extra,
  });
  const root = {
    _id: 1,
    parentNode: null,
    _events: new Set(),
    contains(el) {
      for (let p = el; p; p = p.parentNode) if (p === this) return true;
      return false;
    },
  };
  const strip = mkView(2, root, ['onMouseUp', 'onAuxClick'], 10, 20);
  const tabA = mkView(3, strip, ['onMouseUp', 'onAuxClick'], 10, 20);
  const tabB = mkView(4, strip, ['onMouseUp', 'onAuxClick'], 14, 20);
  let hit = tabA;
  globalThis.document = { elementFromPoint: () => hit };
  globalThis.getComputedStyle = () => ({ transform: 'none', width: '100px', height: '40px' });

  const player = Object.create(Player.prototype);
  player.root = root;
  player.pointers = new Map();
  const sent = [];
  player.event = (...args) => sent.push(args);
  player.point = (e) => [e.clientX, e.clientY];
  player.windowLayer = () => null;

  // 1. Middle click fires onMouseUp first, then onAuxClick inside out, omitting nativeButton.
  hit = tabA;
  player.pointerDown({ pointerType: 'mouse', pointerId: 1, button: 1, buttons: 4, clientX: 20, clientY: 30, target: tabA });
  player.pointerUp({ pointerType: 'mouse', pointerId: 1, button: 1, buttons: 0, clientX: 20, clientY: 30, shiftKey: true }, false);
  assert.deepEqual(
    sent.map(([id, kind, payload]) => [id, kind, payload.button, 'nativeButton' in payload, payload.modifiers.shift]),
    [
      [3, 'onMouseUp', 'middle', false, true],
      [2, 'onMouseUp', 'middle', false, true],
      [3, 'onAuxClick', 'middle', false, true],
      [2, 'onAuxClick', 'middle', false, true],
    ],
  );
  assert.deepEqual(sent[2][2].position, { x: 10, y: 10 });
  assert.deepEqual(sent[2][2].pagePosition, { x: 20, y: 30 });
  sent.length = 0;

  // 2. Extra button >= 5 omits onMouseUp and emits { button: 'other', nativeButton }.
  player.pointerDown({ pointerType: 'mouse', pointerId: 1, button: 5, buttons: 32, clientX: 20, clientY: 30, target: tabA });
  player.pointerUp({ pointerType: 'mouse', pointerId: 1, button: 5, buttons: 0, clientX: 20, clientY: 30 }, false);
  assert.deepEqual(
    sent.map(([id, kind, payload]) => [id, kind, payload.button, payload.nativeButton]),
    [
      [3, 'onAuxClick', 'other', 5],
      [2, 'onAuxClick', 'other', 5],
    ],
  );
  sent.length = 0;

  // 3. Press on Tab A, release on sibling Tab B within Euclidean 10pt slop (hypot(6, 8) === 10):
  // Tab A and Tab B do not hear onAuxClick; shared ancestor strip does.
  hit = tabA;
  player.pointerDown({ pointerType: 'mouse', pointerId: 1, button: 1, buttons: 4, clientX: 20, clientY: 25, target: tabA });
  hit = tabB;
  player.pointerUp({ pointerType: 'mouse', pointerId: 1, button: 1, buttons: 0, clientX: 26, clientY: 33 }, false);
  assert.deepEqual(
    sent.map(([id, kind]) => [id, kind]),
    [
      [4, 'onMouseUp'],
      [2, 'onMouseUp'],
      [2, 'onAuxClick'],
    ],
  );
  sent.length = 0;

  // 4. Crossing PRESS_SLOP (> 10pt) irreversibly cancels even after moving back to origin.
  hit = tabA;
  player.pointerDown({ pointerType: 'mouse', pointerId: 1, button: 1, buttons: 4, clientX: 20, clientY: 25, target: tabA });
  player.pointerMove({ pointerType: 'mouse', pointerId: 1, button: -1, buttons: 4, clientX: 26.1, clientY: 33 });
  player.pointerMove({ pointerType: 'mouse', pointerId: 1, button: -1, buttons: 4, clientX: 20, clientY: 25 });
  player.pointerUp({ pointerType: 'mouse', pointerId: 1, button: 1, buttons: 0, clientX: 20, clientY: 25 }, false);
  assert.deepEqual(sent.map(([id, kind]) => [id, kind]), [[3, 'onMouseUp'], [2, 'onMouseUp']]);
  sent.length = 0;

  // 5. Overlapping / W3C chorded buttons (middle held while button 5 is pressed and released via pointermove).
  hit = tabA;
  player.pointerDown({ pointerType: 'mouse', pointerId: 1, button: 1, buttons: 4, clientX: 20, clientY: 25, target: tabA });
  // Chorded press of button 5 on root pointermove:
  player.auxDown({ pointerType: 'mouse', pointerId: 1, button: 5, buttons: 36, clientX: 20, clientY: 25, target: tabA });
  assert.equal(player.isMouseButtonHeld({ pointerId: 1, button: 5, buttons: 36 }), true);
  assert.equal(player.isMouseButtonHeld({ pointerId: 1, button: 5, buttons: 4 }), false);
  // Chorded release of button 5 while middle (bit 4) stays held:
  const chordRelease = { pointerType: 'mouse', pointerId: 1, button: 5, buttons: 4, clientX: 21, clientY: 26 };
  player.mouseUp(chordRelease);
  player.auxUp(chordRelease);
  // Final release of middle:
  player.pointerUp({ pointerType: 'mouse', pointerId: 1, button: 1, buttons: 0, clientX: 21, clientY: 26 }, false);
  assert.deepEqual(
    sent.filter(([, kind]) => kind === 'onAuxClick').map(([id, , p]) => [id, p.button, p.nativeButton]),
    [
      [3, 'other', 5],
      [2, 'other', 5],
      [3, 'middle', undefined],
      [2, 'middle', undefined],
    ],
  );
  sent.length = 0;

  // 6. Context menu, link middle-click, and back-navigation priority.
  // Unconsumed right-click emits onAuxClick:
  player.pointerDown({ pointerType: 'mouse', pointerId: 1, button: 2, buttons: 2, clientX: 20, clientY: 25, target: tabA });
  player.pointerUp({ pointerType: 'mouse', pointerId: 1, button: 2, buttons: 0, clientX: 20, clientY: 25 }, false);
  assert.deepEqual(sent.filter(([, k]) => k === 'onAuxClick').map(([id, , p]) => [id, p.button]), [[3, 'right'], [2, 'right']]);
  sent.length = 0;

  // Consumed right-click (ancestor listens to onContextMenu) emits no onAuxClick:
  strip._events.add('onContextMenu');
  player.pointerDown({ pointerType: 'mouse', pointerId: 1, button: 2, buttons: 2, clientX: 20, clientY: 25, target: tabA });
  player.pointerUp({ pointerType: 'mouse', pointerId: 1, button: 2, buttons: 0, clientX: 20, clientY: 25 }, false);
  assert.equal(sent.filter(([, k]) => k === 'onAuxClick').length, 0);
  strip._events.delete('onContextMenu');
  sent.length = 0;

  // Middle-click on a link is the browser's and emits no onAuxClick:
  const linkView = mkView(5, strip, ['onAuxClick'], 10, 20, {
    localName: 'a',
    hasAttribute: (n) => n === 'href',
    closest: (sel) => (sel.includes('a.nsh-v[href]') ? linkView : null),
  });
  hit = linkView;
  player.pointerDown({ pointerType: 'mouse', pointerId: 1, button: 1, buttons: 4, clientX: 20, clientY: 25, target: linkView });
  player.pointerUp({ pointerType: 'mouse', pointerId: 1, button: 1, buttons: 0, clientX: 20, clientY: 25 }, false);
  assert.equal(sent.filter(([, k]) => k === 'onAuxClick').length, 0);
  sent.length = 0;

  // Back button (3): unconsumed emits onAuxClick; consumed by root onBackPress does not.
  hit = tabA;
  player.pointerDown({ pointerType: 'mouse', pointerId: 1, button: 3, buttons: 8, clientX: 20, clientY: 25, target: tabA });
  player.pointerUp({ pointerType: 'mouse', pointerId: 1, button: 3, buttons: 0, clientX: 20, clientY: 25 }, false);
  assert.deepEqual(sent.filter(([, k]) => k === 'onAuxClick').map(([id, , p]) => [id, p.button]), [[3, 'back'], [2, 'back']]);
  sent.length = 0;
  root._events.add('onBackPress');
  player.pointerDown({ pointerType: 'mouse', pointerId: 1, button: 3, buttons: 8, clientX: 20, clientY: 25, target: tabA });
  player.pointerUp({ pointerType: 'mouse', pointerId: 1, button: 3, buttons: 0, clientX: 20, clientY: 25 }, false);
  assert.equal(sent.filter(([, k]) => k === 'onAuxClick').length, 0);
  root._events.delete('onBackPress');
  sent.length = 0;

  // Browser history mode (`this.history`): back (3) and forward (4) are consumed when browser
  // history has an entry in that direction (including earlier entries before `historyIndex === 0`).
  player.history = true;
  player.historyIndex = 0;
  player.historyUrls = ['https://app.test/a'];
  player.pointerDown({ pointerType: 'mouse', pointerId: 1, button: 4, buttons: 16, clientX: 20, clientY: 25, target: tabA });
  player.pointerUp({ pointerType: 'mouse', pointerId: 1, button: 4, buttons: 0, clientX: 20, clientY: 25 }, false);
  assert.deepEqual(sent.filter(([, k]) => k === 'onAuxClick').map(([id, , p]) => [id, p.button]), [[3, 'forward'], [2, 'forward']]);
  sent.length = 0;

  player.historyUrls = ['https://app.test/a', 'https://app.test/b'];
  player.pointerDown({ pointerType: 'mouse', pointerId: 1, button: 4, buttons: 16, clientX: 20, clientY: 25, target: tabA });
  player.pointerUp({ pointerType: 'mouse', pointerId: 1, button: 4, buttons: 0, clientX: 20, clientY: 25 }, false);
  assert.equal(sent.filter(([, k]) => k === 'onAuxClick').length, 0);
  player.historyUrls = ['https://app.test/a'];
  sent.length = 0;

  globalThis.navigation = { canGoBack: true, canGoForward: true, currentEntry: { index: 1 } };
  player.pointerDown({ pointerType: 'mouse', pointerId: 1, button: 3, buttons: 8, clientX: 20, clientY: 25, target: tabA });
  player.pointerUp({ pointerType: 'mouse', pointerId: 1, button: 3, buttons: 0, clientX: 20, clientY: 25 }, false);
  player.pointerDown({ pointerType: 'mouse', pointerId: 1, button: 4, buttons: 16, clientX: 20, clientY: 25, target: tabA });
  player.pointerUp({ pointerType: 'mouse', pointerId: 1, button: 4, buttons: 0, clientX: 20, clientY: 25 }, false);
  assert.equal(sent.filter(([, k]) => k === 'onAuxClick').length, 0);
  delete globalThis.navigation;
  player.history = false;
  sent.length = 0;

  // 7. Cancellations: pointercancel, blur (cancelAllAux), target removed during onMouseUp, and disabled child.
  player.pointerDown({ pointerType: 'mouse', pointerId: 1, button: 1, buttons: 4, clientX: 20, clientY: 25, target: tabA });
  player.pointerUp({ pointerType: 'mouse', pointerId: 1, button: 1, buttons: 0, clientX: 20, clientY: 25 }, true);
  assert.equal(sent.length, 0);

  player.pointerDown({ pointerType: 'mouse', pointerId: 1, button: 1, buttons: 4, clientX: 20, clientY: 25, target: tabA });
  player.cancelAllAux();
  player.pointerUp({ pointerType: 'mouse', pointerId: 1, button: 1, buttons: 0, clientX: 20, clientY: 25 }, false);
  assert.equal(sent.filter(([, k]) => k === 'onAuxClick').length, 0);
  sent.length = 0;

  // Disabled child does not hear onAuxClick, but its enabled ancestor still does.
  tabA._props = { disabled: true };
  player.pointerDown({ pointerType: 'mouse', pointerId: 1, button: 1, buttons: 4, clientX: 20, clientY: 25, target: tabA });
  player.pointerUp({ pointerType: 'mouse', pointerId: 1, button: 1, buttons: 0, clientX: 20, clientY: 25 }, false);
  assert.deepEqual(sent.filter(([, k]) => k === 'onAuxClick').map(([id]) => id), [2]);
  tabA._props = {};
  sent.length = 0;

  // Target marked removing during onMouseUp cancels onAuxClick even for live ancestor strip.
  player.event = (id, kind, payload) => {
    sent.push([id, kind, payload]);
    if (id === 3 && kind === 'onMouseUp') tabA._removing = true;
  };
  player.pointerDown({ pointerType: 'mouse', pointerId: 1, button: 1, buttons: 4, clientX: 20, clientY: 25, target: tabA });
  player.pointerUp({ pointerType: 'mouse', pointerId: 1, button: 1, buttons: 0, clientX: 20, clientY: 25 }, false);
  assert.equal(sent.filter(([, k]) => k === 'onAuxClick').length, 0);

  delete globalThis.document;
  delete globalThis.getComputedStyle;
});

test('a view whose tracked states change under the mouse reports the end of those it still tracks', () => {
  const listeners = {};
  const view = { _id: 4, contains: () => false, addEventListener: (type, f) => { listeners[type] = f; } };
  const player = Object.create(Player.prototype);
  player.view = () => view;
  const states = [];
  player.call = (f) => f({ nsh_states: (id, next) => states.push([id, next]) });
  const PRESSED = 1, HOVERED = 2, FOCUSED = 4;
  player.op_ts([, 4, HOVERED]);
  listeners.pointerenter({ pointerType: 'mouse' });
  // A click gives it an `active:` style: the core keeps the hover, so its end is told.
  player.op_ts([, 4, PRESSED | HOVERED]);
  listeners.pointerleave({ pointerType: 'mouse' });
  assert.deepEqual(states, [[4, HOVERED], [4, 0]]);
  // Its `hover:` style goes while it is pressed and focused: the hover is forgotten, the rest stays.
  listeners.pointerenter({ pointerType: 'mouse' });
  player.setState(view, PRESSED, true);
  player.setState(view, FOCUSED, true);
  player.op_ts([, 4, PRESSED]);
  states.length = 0;
  player.setState(view, PRESSED, false);
  assert.deepEqual(states, [[4, FOCUSED]]);
});

test('a press that has its view drawn as another element ends on that one', () => {
  const player = Object.create(Player.prototype);
  const PRESSED = 1, HOVERED = 2;
  const link = { _id: 4, _tracked: PRESSED | HOVERED }, plain = { _id: 4 };
  player.views = new Map([[4, link]]);
  const states = [];
  player.call = (f) => f({ nsh_states: (id, next) => states.push([id, next]) });
  player.setState(link, PRESSED, true);
  player.keyPress = { states: [link] };
  // `onPress` takes the `href` away: `retag` copies the view's fields.
  player.pressOut = () => { player.views.set(4, Object.assign(plain, link)); };
  player.keyPressEnd(true);
  player.setState(plain, HOVERED, true);
  assert.deepEqual(states, [[4, PRESSED], [4, 0], [4, HOVERED]]);
});
