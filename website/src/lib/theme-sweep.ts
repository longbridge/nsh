// The theme change's sweep. The page leans in towards the theme switch, as if
// drawn into it, then lets go: a ripple runs out from the switch and a band of
// light runs down the page, the new theme behind it. All of it is one canvas
// over the page. It draws a picture of the old page (`page-picture.ts`), bent
// around the switch; at the moment it covers the page, the theme changes under
// it, and the light takes the picture away.
import { drawPage } from './page-picture';

/** How long the page leans in, then how long the light runs, in ms. */
const GATHER = 620;
const RUN = 2700;
/** The ripple's run and how fast the page lets go, in ms. */
const RIPPLE = 900;
const RELEASE = 220;
/** The share of the light's run after which nothing of it is left to see. */
const SEEN = 0.72;
/** How long the page's picture may take before the theme just changes, in ms. */
const PATIENCE = 700;
/** How old a picture of the page may be when the sweep starts, in ms. */
const FRESH = 1500;

const VERT = `#version 300 es
in vec2 a;
void main(){gl_Position=vec4(a,0.,1.);}`;

const FRAG = `#version 300 es
precision highp float;
uniform sampler2D uPage;
uniform vec2 uSize;     // the page, in CSS px, as every length here
uniform float uDpr;
uniform vec2 uAt;       // the point the page leans towards
uniform float uGather;  // 0 to 1, how far it is drawn in
uniform vec2 uRipple;   // the ripple's front from the point, and its strength
uniform vec3 uLight;    // the band: where, in page heights; its strength; its way, 0 to 1
uniform float uCover;   // 1 once the picture stands for the page
uniform vec3 uRamp[6];  // the light's colors, down the page
out vec4 color;

vec3 page(vec2 p,float lod){return textureLod(uPage,clamp(p/uSize,0.,1.),lod).rgb;}

vec3 soft(vec2 p,float r){
  if(r<.4)return page(p,0.);
  float lod=max(0.,log2(r*uDpr/4.));
  vec3 sum=page(p,lod);
  for(int i=1;i<16;i++){
    float k=float(i),t=k*2.39996;
    sum+=page(p+vec2(cos(t),sin(t))*sqrt(k/16.)*r,lod);
  }
  return sum/16.;
}

vec3 ramp(float t){
  t=clamp(t,0.,1.)*5.;
  int i=int(min(floor(t),4.));
  return mix(uRamp[i],uRamp[i+1],smoothstep(0.,1.,t-float(i)));
}

void main(){
  vec2 p=vec2(gl_FragCoord.x/uDpr,uSize.y-gl_FragCoord.y/uDpr);
  float span=min(uSize.x,uSize.y),scale=clamp(span/600.,.4,1.);
  vec2 off=p-uAt;
  float dist=length(off);
  vec2 dir=dist>.001?off/dist:vec2(0.);
  float within=1.-smoothstep(.75*span,1.5*span,dist);

  // Drawn in: near the point the picture is read further out.
  float near=exp(-dist/(.45*span));
  vec2 move=off*uGather*.2*near;
  float blur=16.*uGather*scale*near*near*smoothstep(40.,40.+.2*span,dist);

  // The ripple: a crest that pushes the page on, a trough that pulls it back.
  float u=(dist-uRipple.x)/(.1*span);
  float crest=exp(-u*u),trough=exp(-pow((u+2.5)/1.4,2.));
  move-=dir*(crest*24.-trough*9.)*uRipple.y*scale;
  blur+=12.*scale*uRipple.y*exp(-pow(u*.55+.2,2.));
  move*=within;
  blur*=within;

  vec3 old=soft(p+move,blur);
  float split=crest*uRipple.y*2.2*scale*within;
  if(split>.25){
    float lod=max(0.,log2(max(blur,1.)*uDpr/4.));
    old.r=page(p+move+dir*split,lod).r;
    old.b=page(p+move-dir*split,lod).b;
  }

  // The light's front: its ends trail the point's side on a parabola. d is how
  // far ahead of it this is, measured square to it, in page heights.
  float c=(p.x-uAt.x)/(.5*uSize.x),cc=clamp(c,-1.,1.);
  float bend=.48*cc*(1.-smoothstep(1.,1.5,abs(c)))*uSize.y/uSize.x;
  float d=(p.y/uSize.y-uLight.x+.12*cc*cc)/sqrt(1.+bend*bend);

  float shown=smoothstep(.2,1.2,length(move)+blur);
  float a=mix(shown,smoothstep(-.12,.12,d),uCover);
  vec4 under=vec4(old*a,a);
  float dusk=.1*uGather*(1.-near);
  under=vec4(under.rgb*(1.-dusk),under.a+(1.-under.a)*dusk);

  // Its body, a faint wake behind it and a glow around it at mid page.
  float arc=4.*uLight.z*(1.-uLight.z);
  float body=exp(-d*d*28.);
  float wake=smoothstep(0.,.08,-d)*(1.-smoothstep(.12,.65,-d))*.1;
  float glow=max(body,wake)+exp(-d*d*2.5)*.2*arc*(1.-body);
  float x=p.x/uSize.x;
  vec3 tint=ramp(p.y/uSize.y+.14*(.5-x)-d*.1);
  float lit=min(1.,glow*uLight.y*mix(.25,1.,arc)*1.1);
  // Brighter than its cover where it is strongest: it shines.
  vec3 shine=tint*lit*1.1+vec3(.1)*body*body*lit;
  // A grain finer than a step of 8 bits keeps the long gradients from banding.
  float grain=(fract(sin(dot(gl_FragCoord.xy,vec2(12.9898,78.233)))*43758.5453)-.5)/255.;
  color=vec4(shine+under.rgb*(1.-lit)+grain*lit,lit+under.a*(1.-lit));
}`;

/** The light's colors from the page's top to its foot, by the theme it
 * brings: the mark's citrus at mid page (`--logo-*` in global.css), out of a
 * cool green and into its pale shine. */
const RAMPS = {
  dark: ['#7fe3c4', '#3fcf8e', '#7fd13b', '#b4e33a', '#c6ee52', '#d3f58a'],
  light: ['#c9f2a0', '#a9e04a', '#8fd62f', '#4fcb6b', '#45d3a6', '#a8f0dc'],
};

const clamp = (v: number) => Math.min(1, Math.max(0, v));
const smooth = (k: number) => k * k * (3 - 2 * k);

/** What the shader draws `now` ms after the page began to lean in. */
export function sweepAt(now: number) {
  if (now < GATHER) {
    const k = clamp(now / GATHER);
    const way = 0.08 * smooth(k);
    return { gather: smooth(k) * k, ripple: 0, ring: 0, way, front: frontAt(way), light: smooth(k), over: false };
  }
  const after = now - GATHER;
  const ripple = clamp(after / RIPPLE);
  const run = clamp(after / RUN);
  const way = 0.08 + 0.92 * (1 - (1 - run) ** 2.4);
  return {
    gather: Math.max(0, 1 - after / RELEASE) ** 2,
    ripple: 0.08 + 0.92 * (1 - (1 - ripple) ** 2.4),
    ring: (1 - ripple) ** 1.2 * smooth(clamp(after / 140)),
    way,
    front: frontAt(way),
    light: (1 - run) ** 1.2,
    over: run >= SEEN,
  };
}

const frontAt = (way: number) => -0.2 + 1.75 * way;

interface Stage {
  canvas: HTMLCanvasElement;
  load(page: HTMLCanvasElement, width: number, height: number): void;
  draw(state: ReturnType<typeof sweepAt>, x: number, y: number, cover: boolean, ramp: Float32Array): void;
}

let stage: Stage | null | undefined;

/** The canvas and its program, made at the first need; `null` without WebGL 2. */
function getStage(): Stage | null {
  if (stage !== undefined) return stage;
  const canvas = document.createElement('canvas');
  canvas.setAttribute('aria-hidden', 'true');
  canvas.setAttribute('data-picture-skip', '');
  canvas.style.cssText = 'position:fixed;top:0;left:0;pointer-events:none;z-index:2147483000';
  const gl = canvas.getContext('webgl2', { alpha: true, premultipliedAlpha: true, antialias: false });
  if (!gl) return (stage = null);
  const program = gl.createProgram()!;
  for (const [type, source] of [[gl.VERTEX_SHADER, VERT], [gl.FRAGMENT_SHADER, FRAG]] as const) {
    const shader = gl.createShader(type)!;
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    gl.attachShader(program, shader);
  }
  gl.bindAttribLocation(program, 0, 'a');
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    console.warn('[theme-sweep]', gl.getProgramInfoLog(program));
    return (stage = null);
  }
  gl.useProgram(program);
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
  gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
  // The browser may take the context back; the next change makes a new one.
  canvas.addEventListener('webglcontextlost', () => {
    stop?.();
    stage = undefined;
  });
  const at = (name: string) => gl.getUniformLocation(program, name);
  const uSize = at('uSize'), uDpr = at('uDpr'), uAt = at('uAt'), uGather = at('uGather');
  const uRipple = at('uRipple'), uLight = at('uLight'), uCover = at('uCover'), uRamp = at('uRamp');
  let reach = 0;
  stage = {
    canvas,
    load(page, width, height) {
      canvas.width = page.width;
      canvas.height = page.height;
      canvas.style.width = `${width}px`;
      canvas.style.height = `${height}px`;
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, page);
      gl.generateMipmap(gl.TEXTURE_2D);
      gl.viewport(0, 0, canvas.width, canvas.height);
      gl.uniform2f(uSize, width, height);
      gl.uniform1f(uDpr, page.width / width);
      reach = 1.5 * Math.min(width, height);
    },
    draw(state, x, y, cover, ramp) {
      gl.uniform2f(uAt, x, y);
      gl.uniform1f(uGather, state.gather);
      gl.uniform2f(uRipple, state.ripple * reach, state.ring);
      gl.uniform3f(uLight, state.front, state.light, state.way);
      gl.uniform1f(uCover, cover ? 1 : 0);
      gl.uniform3fv(uRamp, ramp);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
    },
  };
  return stage;
}

const rampOf = (colors: string[]) =>
  new Float32Array(colors.flatMap((c) => [1, 3, 5].map((i) => parseInt(c.slice(i, i + 2), 16) / 255)));

const able = () => !document.hidden && !matchMedia('(prefers-reduced-motion: reduce)').matches;

interface Shot {
  key: string;
  at: number;
  page: Promise<HTMLCanvasElement>;
}
let shot: Shot | undefined;

/** The page's picture, the last one if the page is still where it was. */
function shoot(): Promise<HTMLCanvasElement> {
  const root = document.documentElement;
  const width = root.clientWidth;
  const key = [root.className, width, innerHeight, scrollX, scrollY].join();
  if (shot?.key !== key || performance.now() - shot.at > FRESH) {
    const page = drawPage(width, innerHeight, Math.min(2, devicePixelRatio || 1));
    page.catch(() => (shot = undefined));
    shot = { key, at: performance.now(), page };
  }
  return shot.page;
}

/** Ends the sweep that runs, its theme change done. */
let stop: (() => void) | undefined;

/** Runs `change`, which sets the page's theme, in a sweep from `from`. Without
 * WebGL 2, or with reduced motion, it only runs it. */
export function sweepTheme(change: () => void, from: Element, dark: boolean) {
  stop?.();
  const set = able() ? getStage() : null;
  if (!set) {
    change();
    return;
  }
  const { canvas } = set;
  const width = document.documentElement.clientWidth, height = innerHeight;
  const box = from.getBoundingClientRect();
  const x = box.left + box.width / 2, y = box.top + box.height / 2;
  const ramp = rampOf(RAMPS[dark ? 'dark' : 'light']);
  let raf = 0;
  let changed = false;
  const turn = () => {
    if (changed) return;
    changed = true;
    change();
  };
  // The canvas stands for the page as it was: anything the reader does ends it.
  // A press in a demo's frame only shows here as `blur`; `pagehide` is a reload
  // before the theme has changed.
  const events = ['pointerdown', 'wheel', 'keydown', 'scroll', 'resize', 'blur', 'pagehide'];
  const end = () => {
    if (stop !== end) return;
    stop = undefined;
    cancelAnimationFrame(raf);
    clearTimeout(late);
    for (const type of events) removeEventListener(type, act, true);
    turn();
    canvas.remove();
  };
  // An element's own `blur` passes here too: only the window's counts.
  const act = (e: Event) => {
    if (e.type !== 'blur' || e.target === window) end();
  };
  stop = end;
  const late = setTimeout(end, PATIENCE);
  for (const type of events) addEventListener(type, act, { capture: true, passive: true });

  void (async () => {
    const page = await shoot();
    shot = undefined;
    if (stop !== end) return;
    clearTimeout(late);
    set.load(page, width, height);
    document.body.append(canvas);
    const start = performance.now();
    const step = () => {
      const state = sweepAt(performance.now() - start);
      if (state.over) return end();
      const cover = state.ripple > 0;
      set.draw(state, x, y, cover, ramp);
      // Drawn first, so the picture is over the page when it changes.
      if (cover) turn();
      if (stop === end) raf = requestAnimationFrame(step);
    };
    step();
  })().catch(end);
}

/** Takes the page's picture ahead of the change: call it when one is likely. */
export function prepareSweep() {
  if (!stop && able() && getStage()) shoot().catch(() => {});
}
