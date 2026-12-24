// The features' moving parts: glass that bends what is behind it, typing with an input method, a
// selection under a loupe, components that work, and a word filled by a shader.
(() => {
  const root = document.documentElement, calm = matchMedia("(prefers-reduced-motion: reduce)");
  const wait = (ms) => new Promise((done) => setTimeout(done, ms));

  // Glass. Only Chromium runs an SVG filter on what is behind an element; elsewhere the pieces keep the plain blur.
  // The map says for each point how far it looks toward the middle of the piece: most at the edge, nothing past the rim.
  function lens(piece, filter, rim) {
    const w = Math.round(piece.offsetWidth), h = Math.round(piece.offsetHeight);
    if (!w || !h) return;
    const map = document.createElement("canvas"), r = Math.min(parseFloat(getComputedStyle(piece).borderRadius) || 0, h / 2, w / 2);
    map.width = w; map.height = h;
    const paper = map.getContext("2d"), image = paper.createImageData(w, h);
    for (let y = 0, at = 0; y < h; y++) for (let x = 0; x < w; x++, at += 4) {
      const px = x + 0.5 - w / 2, py = y + 0.5 - h / 2, qx = Math.abs(px) - w / 2 + r, qy = Math.abs(py) - h / 2 + r;
      const ox = Math.max(qx, 0), oy = Math.max(qy, 0), out = Math.hypot(ox, oy), deep = r - out - Math.min(Math.max(qx, qy), 0);
      const nx = out ? ox / out : qx > qy ? 1 : 0, ny = out ? oy / out : qx > qy ? 0 : 1;
      const bend = Math.max(0, 1 - Math.max(deep, 0) / rim) ** 2;
      image.data[at] = 127.5 - 127.5 * bend * nx * Math.sign(px);
      image.data[at + 1] = 127.5 - 127.5 * bend * ny * Math.sign(py);
      image.data[at + 2] = 128; image.data[at + 3] = 255;
    }
    paper.putImageData(image, 0, 0);
    const source = filter.querySelector("feImage");
    source.setAttribute("href", map.toDataURL());
    source.setAttribute("width", w); source.setAttribute("height", h);
  }
  if (navigator.userAgentData?.brands.some((b) => b.brand === "Chromium")) {
    const defs = document.body.appendChild(document.createElementNS("http://www.w3.org/2000/svg", "svg"));
    defs.setAttribute("aria-hidden", "true");
    defs.style.cssText = "position:absolute;width:0;height:0";
    document.querySelectorAll(".f-all [data-lens]").forEach((piece, i) => {
      const [rim, pull, soft] = piece.dataset.lens.split(",").map(Number), id = `f-lens-${i}`;
      defs.insertAdjacentHTML("beforeend", `<filter id="${id}" x="0" y="0" width="100%" height="100%" color-interpolation-filters="sRGB"><feImage x="0" y="0" preserveAspectRatio="none" result="rim"/><feGaussianBlur in="SourceGraphic" stdDeviation="${soft}" result="soft"/><feDisplacementMap in="soft" in2="rim" scale="${pull * 2}" xChannelSelector="R" yChannelSelector="G"/><feColorMatrix type="saturate" values="1.3"/></filter>`);
      piece.style.setProperty("--lens", `url(#${id})`);
      new ResizeObserver(() => lens(piece, defs.querySelector(`#${id}`), rim)).observe(piece);
    });
  }

  // A sample plays only while it is on screen, and rests at its last picture when motion is not wanted.
  function play(sample, round, rest) {
    let seen = false, busy = false;
    async function run() {
      if (busy) return;
      busy = true;
      while (seen && !calm.matches) await round();
      busy = false;
    }
    rest();
    new IntersectionObserver(([entry]) => { seen = entry.isIntersecting; if (seen) run(); }, { threshold: 0.6 }).observe(sample);
    document.addEventListener("visibilitychange", () => { if (seen && !document.hidden) run(); });
  }

  const chat = document.querySelector(".f-chat"), steps = JSON.parse(chat.dataset.steps), typed = chat.querySelector("u"), bar = chat.querySelector("ol"), words = [...bar.children], keys = [...chat.querySelectorAll("kbd")];
  const offer = ([letters, picks]) => {
    typed.textContent = letters; typed.className = ""; bar.classList.remove("off");
    keys.forEach((key) => key.classList.toggle("on", key.textContent === letters.at(-1)));
    words.forEach((word, i) => { word.textContent = picks[i]; word.className = i ? "" : "on"; });
  };
  play(chat, async () => {
    typed.textContent = ""; bar.classList.add("off");
    await wait(900);
    for (const step of steps) { offer(step); await wait(300); }
    keys.forEach((key) => key.classList.remove("on"));
    await wait(900);
    words[0].className = "hit";
    await wait(220);
    typed.textContent = words[0].textContent; typed.className = "done"; bar.classList.add("off");
    await wait(2000);
  }, () => { offer(steps.at(-1)); keys.forEach((key) => key.classList.remove("on")); });

  const note = document.querySelector(".f-note"), pick = note.dataset.pick, line = [...note.querySelectorAll(":scope > p")].find((p) => p.textContent.includes(pick));
  const mark = note.querySelector(".f-mark"), loupe = note.querySelector(".f-loupe"), menu = note.querySelector(".f-edit"), glyphs = loupe.querySelector("p");
  const knobs = [0, 1].map(() => note.appendChild(document.createElement("i"))), from = line.textContent.indexOf(pick), ZOOM = 1.25;
  // where the letters stand, in the note's own pixels
  function edges() {
    const text = line.firstChild, range = document.createRange(), base = note.getBoundingClientRect(), list = [];
    for (let i = 0; i <= pick.length; i++) { range.setStart(text, from); range.setEnd(text, from + i); list.push(i ? range.getBoundingClientRect().right - base.left : 0); }
    range.setStart(text, from); range.setEnd(text, from + 1);
    list[0] = range.getBoundingClientRect().left - base.left;
    return list;
  }
  let at = edges();
  document.fonts.ready.then(() => { at = edges(); });
  function select(x, count) {
    const top = line.offsetTop + 3, tall = line.offsetHeight - 6, left = at[0], wide = loupe.offsetWidth;
    mark.style.cssText = `translate:${left}px ${top}px;width:${x - left}px;height:${tall}px`;
    knobs[0].style.translate = `${left - 5}px ${top - 8}px`;
    knobs[1].style.translate = `${x - 4}px ${top + tall - 1}px`;
    const place = Math.max(14, Math.min(note.clientWidth - wide - 14, x - wide / 2)), middle = place + wide / 2 - x;
    loupe.style.translate = `${place}px ${top - loupe.offsetHeight - 10}px`;
    glyphs.style.cssText = `transform:translate(${(line.offsetLeft - x) * ZOOM - middle}px,-50%) scale(${ZOOM})`;
    loupe.querySelector("i").style.marginLeft = `${-middle}px`;
    const text = line.textContent;
    if (glyphs.dataset.count !== String(count)) {
      glyphs.dataset.count = count;
      const chosen = document.createElement("mark");
      chosen.textContent = text.slice(from, from + count);
      glyphs.replaceChildren(text.slice(0, from), chosen, text.slice(from + count));
    }
  }
  function open() {
    const middle = (at[0] + at.at(-1)) / 2, room = note.clientWidth - menu.offsetWidth;
    menu.style.translate = `${Math.max(14, Math.min(room - 14, middle - menu.offsetWidth / 2))}px ${line.offsetTop - menu.offsetHeight - 9}px`;
    menu.classList.remove("off"); loupe.classList.add("off");
  }
  const drag = (first, last, ms) => new Promise((done) => {
    const start = performance.now();
    (function move(now) {
      const k = Math.min(1, Math.max(0, now - start) / ms), e = k < 0.5 ? 2 * k * k : 1 - (2 - 2 * k) ** 2 / 2, x = at[first] + (at[last] - at[first]) * e;
      let count = first;
      while (count < last && x >= (at[count] + at[count + 1]) / 2) count++;
      select(x, count);
      if (k < 1) requestAnimationFrame(move); else done();
    })(start);
  });
  play(note, async () => {
    at = edges();
    menu.classList.add("off"); select(at[1], 1);
    await wait(500);
    loupe.classList.remove("off");
    await wait(320);
    await drag(1, pick.length, 1700);
    await wait(260);
    open();
    await wait(2600);
  }, () => { select(at.at(-1), pick.length); open(); });

  // The components. Continue fills the progress and ends in the toast.
  const parts = document.querySelector(".f-parts"), part = (name) => parts.querySelector(`.p-${name}`), go = part("button"), meter = part("progress"), toast = part("toast"), tip = part("tip"), says = tip.querySelector("em"), slide = parts.querySelector("[type=range]");
  const pop = async () => { toast.classList.add("off"); await wait(260); toast.classList.remove("off"); };
  // The bar is on a spring that is pulled on in steps, as [when, how far]; a new run ends the one before it.
  let full = 64, turn = 0, still = 0;
  function show(speed) {
    const now = Math.round(full);
    meter.style.setProperty("--done", full.toFixed(2)); meter.style.setProperty("--lean", `${Math.max(-26, Math.min(26, speed * -0.16)).toFixed(1)}deg`);
    meter.setAttribute("aria-valuenow", now); meter.querySelector("b").textContent = now;
  }
  const load = (steps, anew) => new Promise((done) => {
    const mine = ++turn, end = steps.at(-1)[1], stop = () => { full = end; still = performance.now(); show(0); meter.classList.toggle("full", end === 100); done(); };
    still = Infinity;
    meter.classList.remove("full");
    if (anew) full = 0;
    if (calm.matches) { stop(); return; }
    let speed = 0, last = performance.now();
    const start = last;
    (function pull(now) {
      if (mine !== turn) { done(); return; }
      const goal = steps.findLast(([when]) => now - start >= when)?.[1] ?? full;
      // small, even steps keep the spring the same at every frame rate
      for (let left = Math.min(0.05, Math.max(0, now - last) / 1000); left > 0; left -= 0.004) { speed += ((goal - full) * 130 - speed * 17) * 0.004; full += speed * 0.004; }
      last = now; full = Math.min(100, Math.max(0, full));
      if (goal === end && Math.abs(end - full) < 0.4) { stop(); return; }
      show(speed);
      requestAnimationFrame(pull);
    })(start);
  });
  const story = [[200, 12], [700, 38], [1500, 46], [2100, 79], [2900, 87], [3500, 100]];
  // it plays by itself once whatever was started by hand has ended and been seen
  play(meter, async () => {
    if (performance.now() - still < (full === 100 ? 2200 : 500)) { await wait(100); return; }
    await (full === 100 ? load([[0, 0]]) : load(story, true));
  }, () => show(0));
  meter.onclick = () => { if (!go.dataset.state) load(story, true); };
  parts.onsubmit = async (e) => {
    e.preventDefault();
    if (go.dataset.state) return;
    go.dataset.state = "busy"; toast.classList.add("off");
    await load([[0, 34], [320, 71], [760, 100]], true);
    go.dataset.state = "done"; toast.classList.remove("off");
    await wait(1100);
    delete go.dataset.state;
  };
  toast.onclick = pop;
  slide.oninput = () => { slide.parentNode.style.setProperty("--at", slide.value / 100); slide.nextElementSibling.value = slide.value; };
  slide.oninput();
  const offerCopy = says.textContent;
  tip.onclick = async () => {
    try { await navigator.clipboard.writeText(location.href); } catch { return; }
    says.textContent = says.dataset.done; tip.classList.add("done");
    await wait(1300);
    tip.classList.remove("done"); await wait(160); says.textContent = offerCopy;
  };

  // The to-do list: tasks are checked off and added, and the count follows.
  const todo = document.querySelector(".f-todo"), left = todo.querySelector("output"), task = todo.elements.task;
  const count = () => { left.textContent = todo.dataset.left.replace("{n}", todo.querySelectorAll("[type=checkbox]:not(:checked)").length); };
  todo.onchange = count;
  todo.onsubmit = (e) => {
    e.preventDefault();
    const name = task.value.trim(), last = todo.querySelector("fieldset label:last-of-type");
    if (!name) return;
    const row = last.cloneNode(true);
    row.querySelector("input").checked = false; row.querySelector("span").textContent = name; row.querySelector("small").textContent = "";
    last.after(row); row.scrollIntoView({ block: "nearest" }); task.value = ""; count();
  };
  count();

  // The price chart: a line at the pointer, and that moment's price above.
  const chart = document.querySelector(".f-line"), day = chart.dataset.day.split(",").map((moment) => moment.split(" ")), cross = chart.querySelector(".cross"), dot = chart.querySelector("circle"), moment = document.querySelector(".f-trade output");
  const point = ([x, y]) => { dot.setAttribute("cx", x); dot.setAttribute("cy", y); };
  chart.addEventListener("pointermove", (e) => {
    const box = chart.getBoundingClientRect(), view = chart.viewBox.baseVal, x = (e.clientX - box.left) / box.width * view.width;
    const near = day.reduce((best, one) => (Math.abs(one[0] - x) < Math.abs(best[0] - x) ? one : best));
    point(near); cross.setAttribute("d", `M${near[0]} 0V${view.height - 20}`); moment.textContent = `${near[3]}  ${near[2]}`;
  });
  chart.addEventListener("pointerleave", () => { point(day.at(-1)); cross.setAttribute("d", ""); moment.textContent = ""; });

  // A word whose letters are filled by a shader, as a gradient fills text: colors that flow, and part where the pointer goes.
  const canvas = document.querySelector(".f-s-shader canvas"), gl = canvas.getContext("webgl", { antialias: false });
  if (!gl) return;
  const program = gl.createProgram();
  for (const [kind, source] of [[gl.VERTEX_SHADER, "attribute vec2 p;void main(){gl_Position=vec4(p,0.,1.);}"], [gl.FRAGMENT_SHADER, `precision highp float;
uniform sampler2D word;uniform vec2 size;uniform float t;uniform vec3 drop[10];
const vec3 LIME=vec3(.45,.88,.16),MINT=vec3(.04,.78,.60),SKY=vec3(.08,.62,.98),IRIS=vec3(.40,.34,.98),ROSE=vec3(.98,.36,.80),SUN=vec3(1.,.80,.22);
float blob(vec2 p,vec2 at,float r){p-=at;return exp(-dot(p,p)/(r*r));}
vec3 flow(vec2 p,float wide){
  p+=.09*vec2(sin(p.y*4.2+t*.55),cos(p.x*3.1-t*.45));
  p+=.05*vec2(sin(p.y*8.+p.x*3.-t*.7),sin(p.x*7.-p.y*4.+t*.6));
  float x=p.x/wide+.10*sin(p.y*3.+t*.35);
  vec3 c=mix(LIME,MINT,smoothstep(.08,.36,x));
  c=mix(c,SKY,smoothstep(.32,.58,x));c=mix(c,IRIS,smoothstep(.58,.80,x));
  c=mix(c,SUN,.85*blob(p,vec2(wide*(.17+.05*sin(t*.4)),.62+.10*cos(t*.5)),.17));
  c=mix(c,ROSE,.85*blob(p,vec2(wide*(.88+.04*cos(t*.37)),.40+.10*sin(t*.46)),.22));
  return c;
}
void main(){
  vec2 p=gl_FragCoord.xy/size.y,push=vec2(0.);float shine=0.;
  for(int i=0;i<10;i++){
    float age=t-drop[i].z;if(age<0.||age>2.6)continue;
    vec2 off=p-drop[i].xy;float far=length(off),ring=exp(-pow((far-age*.34)*7.,2.))*exp(-age*1.5)*smoothstep(0.,.12,age);
    push+=off/(far+.02)*ring;shine+=ring;
  }
  vec3 color=flow(p-push*.55,size.x/size.y);
  color+=(1.-color)*min(shine*.5,.6);
  float ink=texture2D(word,gl_FragCoord.xy/size).r;
  gl_FragColor=vec4(color*ink,ink);
}`]]) {
    const shader = gl.createShader(kind);
    gl.shaderSource(shader, source); gl.compileShader(shader); gl.attachShader(program, shader);
  }
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return;
  gl.useProgram(program);
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  const corner = gl.getAttribLocation(program, "p"), at2 = (name) => gl.getUniformLocation(program, name);
  gl.enableVertexAttribArray(corner);
  gl.vertexAttribPointer(corner, 2, gl.FLOAT, false, 0, 0);
  gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
  gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, true);
  for (const [name, value] of [[gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE], [gl.TEXTURE_MIN_FILTER, gl.LINEAR]]) gl.texParameteri(gl.TEXTURE_2D, name, value);
  const size = at2("size"), time = at2("t"), dropsAt = at2("drop"), drops = new Float32Array(30).fill(-9), now = () => performance.now() / 1000;
  let frame = 0, seen = false, next = 0, last = 0;
  function drip(x, y) { last = now(); drops.set([x, y, last], next * 3); next = (next + 1) % 10; }
  function draw() {
    frame = 0;
    if (!canvas.width) return;
    // left alone, a ring still runs through the colors now and then
    if (now() - last > 3.4) drip((0.2 + Math.random() * 0.6) * canvas.width / canvas.height, 0.25 + Math.random() * 0.5);
    gl.uniform2f(size, canvas.width, canvas.height);
    gl.uniform1f(time, calm.matches ? 0 : now());
    gl.uniform3fv(dropsAt, drops);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    if (seen && !calm.matches) frame = requestAnimationFrame(draw);
  }
  const wake = () => { if (!frame) frame = requestAnimationFrame(draw); };
  function print() {
    if (!canvas.width) return;
    const sheet = document.createElement("canvas"), w = sheet.width = canvas.width, h = sheet.height = canvas.height, ink = sheet.getContext("2d"), font = getComputedStyle(document.querySelector(".home") ?? root).fontFamily, word = canvas.dataset.word;
    ink.fillStyle = "#000"; ink.fillRect(0, 0, w, h);
    ink.textAlign = "center"; ink.fillStyle = "#fff";
    ink.font = `700 100px ${font}`; ink.letterSpacing = "-0.04em";
    const big = Math.floor((100 * w * 0.8) / ink.measureText(word).width);
    ink.font = `700 ${big}px ${font}`; ink.fillText(word, w / 2, h / 2 + big * 0.35);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGB, gl.RGB, gl.UNSIGNED_BYTE, sheet);
    wake();
  }
  new ResizeObserver(([entry]) => {
    const scale = Math.min(devicePixelRatio, 2);
    canvas.width = Math.round(entry.contentRect.width * scale); canvas.height = Math.round(entry.contentRect.height * scale);
    gl.viewport(0, 0, canvas.width, canvas.height); print();
  }).observe(canvas);
  document.fonts.load("700 100px 'Figtree Variable'").then(print);
  new IntersectionObserver(([entry]) => { seen = entry.isIntersecting; if (seen) wake(); }).observe(canvas);
  canvas.addEventListener("pointermove", (e) => {
    if (now() - last < 0.16) return;
    const box = canvas.getBoundingClientRect();
    drip((e.clientX - box.left) / box.height, 1 - (e.clientY - box.top) / box.height);
  });
})();
