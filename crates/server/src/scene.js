// The 3D parts of the page: the stone in the title the story of four pictures, and the pictures in Status, Connect and Access. All follow the scroll.
// One WebGL context draws every view, which is then copied to that view's own canvas.
// Models come from scene.glb, built by assets/build.py.
(async () => {
  const root = document.documentElement, stage = document.getElementById('stage');
  const flat = () => root.classList.add('flat'); // no 3D: the page hides the empty canvases
  const surface = document.createElement('canvas');
  const gl = surface.getContext('webgl2', { antialias: true, alpha: true, premultipliedAlpha: true, preserveDrawingBuffer: true, powerPreference: 'low-power' });
  if (!gl) return flat();

  const VS = `#version 300 es
  layout(location=0) in vec3 p; layout(location=1) in vec3 n; layout(location=2) in vec4 c;
  uniform mat4 M, VP; out vec3 P, N, O; out float ao;
  void main() { vec4 w = M * vec4(p, 1); P = w.xyz; O = p; ao = c.r; N = transpose(inverse(mat3(M))) * n; gl_Position = VP * w; }`;
  const FS = `#version 300 es
  precision highp float;
  in vec3 P, N, O; in float ao; out vec4 o;
  uniform vec3 eye, color, glow; uniform float metal, rough, grain, light, disc, lit, day;
  // a studio around the object: soft boxes on black, more blurred for rougher surfaces
  float soft(vec3 d, vec3 l, vec2 s, float b) {
    l = normalize(l); vec3 r = normalize(cross(vec3(0, 1, 0), l)), u = cross(l, r); float k = dot(d, l); if (k <= 0.) return 0.;
    vec2 q = 1. - smoothstep(s - b, s + b, abs(vec2(dot(d, r), dot(d, u)) / k)); return q.x * q.y * smoothstep(0., .25, k) * s.x * s.y / ((s.x + b * .5) * (s.y + b * .5));
  }
  vec3 studio(vec3 d, float r) {
    float b = .04 + r * 1.1;
    return vec3(1., .96, .9) * 5.2 * soft(d, vec3(-.8, .95, .75), vec2(.55, .4), b)
         + vec3(.93, .95, 1.) * 4.6 * soft(d, vec3(1., .25, -.35), vec2(.16, 1.1), b)
         + vec3(.62, .66, 1.) * 2.4 * soft(d, vec3(-1., .1, -.6), vec2(.14, 1.), b)
         + vec3(1., .95, .88) * .55 * soft(d, vec3(.5, .2, 1.), vec2(.5, .7), b)
         + mix(vec3(.05, .05, .058) * (.6 + .6 * d.y), vec3(.42, .42, .44) * (.75 + .45 * d.y), day);
  }
  float hash(vec3 p) { p = fract(p * .3183099 + .1); p *= 17.; return fract(p.x * p.y * p.z * (p.x + p.y + p.z)); }
  float noise(vec3 x) { vec3 i = floor(x), f = fract(x); f = f * f * (3. - 2. * f); vec2 e = vec2(0, 1);
    return mix(mix(mix(hash(i), hash(i + e.yxx), f.x), mix(hash(i + e.xyx), hash(i + e.yyx), f.x), f.y), mix(mix(hash(i + e.xxy), hash(i + e.yxy), f.x), mix(hash(i + e.xyy), hash(i + e.yyy), f.x), f.y), f.z); }
  void main() {
    vec3 n = normalize(N), v = normalize(eye - P), base = color; float r = rough;
    if (grain > 0.) {
      float a = noise(O * 3.1) * .6 + noise(O * 9.) * .3 + noise(O * 31.) * .1;
      if (metal > .5) { base *= mix(.62, 1.12, a); r = clamp(r + (a - .5) * .34, .12, 1.); } // worn bronze
      else { float vein = 1. - smoothstep(0., .07, abs(noise(O * 2.3 + a * 1.6) - .5)); base *= mix(.78, 1.08, a) * (1. - .3 * vein); r += (a - .5) * .2; } // veined stone
    }
    float nv = max(dot(n, v), 0.); vec3 f0 = mix(vec3(.04), base, metal), f = f0 + (max(vec3(1. - r), f0) - f0) * pow(1. - nv, 5.);
    vec3 spec = studio(reflect(-v, n), r) * f * mix(ao, 1., .25), diff = studio(n, .95) * base * (1. - metal) * ao * .95;
    vec3 c = (spec + diff) * light + glow * (lit > 0. ? vec3(1.) : base * ao * (.1 + .75 * pow(1. - nv, 2.5)));
    c = c * (1. + c * .12) / (1. + c); c = pow(c, vec3(1. / 2.2));
    float a = 1.; if (disc > 0.) a = 1. - smoothstep(.25, 1., length(P.xz) / disc);
    if (day > 0. && disc > 0.) { a *= .1 + .75 * (1. - ao); c = glow * .25; } // on white the floor is only a shadow
    o = vec4(c * a, a);
  }`;
  const program = gl.createProgram();
  for (const [kind, text] of [[gl.VERTEX_SHADER, VS], [gl.FRAGMENT_SHADER, FS]]) { const s = gl.createShader(kind); gl.shaderSource(s, text); gl.compileShader(s); gl.attachShader(program, s); }
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) { console.error(gl.getAttachedShaders(program).map(s => gl.getShaderInfoLog(s)).join(""), gl.getProgramInfoLog(program)); return flat(); }
  gl.useProgram(program);
  const U = {}; for (const k of ['M', 'VP', 'eye', 'color', 'glow', 'metal', 'rough', 'grain', 'light', 'disc', 'lit', 'day']) U[k] = gl.getUniformLocation(program, k);

  // the parts of GLB that Blender writes: one primitive per named mesh
  const models = {};
  try {
    const r = await fetch('/scene.glb'); if (!r.ok) throw new Error(r.status);
    const file = await r.arrayBuffer(), size = new DataView(file).getUint32(12, true);
    const doc = JSON.parse(new TextDecoder().decode(new Uint8Array(file, 20, size))), start = 28 + size;
    const parts = { VEC3: 3, VEC4: 4, SCALAR: 1 };
    const load = (target, i) => {
      const a = doc.accessors[i], b = doc.bufferViews[a.bufferView], buffer = gl.createBuffer();
      gl.bindBuffer(target, buffer); gl.bufferData(target, new Uint8Array(file, start + (b.byteOffset || 0), b.byteLength), gl.STATIC_DRAW);
      return { type: a.componentType, size: parts[a.type], norm: !!a.normalized, stride: b.byteStride || 0, at: a.byteOffset || 0, count: a.count };
    };
    for (const node of doc.nodes) {
      const q = doc.meshes[node.mesh].primitives[0], m = doc.materials[q.material].pbrMetallicRoughness, vao = gl.createVertexArray();
      gl.bindVertexArray(vao);
      ['POSITION', 'NORMAL', 'COLOR_0'].forEach((k, i) => { const a = load(gl.ARRAY_BUFFER, q.attributes[k]); gl.enableVertexAttribArray(i); gl.vertexAttribPointer(i, a.size, a.type, a.norm, a.stride, a.at); });
      const e = load(gl.ELEMENT_ARRAY_BUFFER, q.indices);
      models[node.name] = { vao, count: e.count, type: e.type, color: (m.baseColorFactor || [1, 1, 1]).slice(0, 3), metal: m.metallicFactor ?? 1, rough: m.roughnessFactor ?? 1 };
    }
  } catch (e) { console.error(e); return flat(); }
  gl.enable(gl.DEPTH_TEST); gl.enable(gl.BLEND); gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);

  // matrices, column by column
  const mul = (a, b) => { const o = new Float32Array(16); for (let c = 0; c < 4; c++) for (let r = 0; r < 4; r++) for (let k = 0; k < 4; k++) o[c * 4 + r] += a[k * 4 + r] * b[c * 4 + k]; return o; };
  const move = (x, y, z) => new Float32Array([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, x, y, z, 1]);
  const grow = (x, y = x, z = x) => new Float32Array([x, 0, 0, 0, 0, y, 0, 0, 0, 0, z, 0, 0, 0, 0, 1]);
  const spinY = a => { const c = Math.cos(a), s = Math.sin(a); return new Float32Array([c, 0, -s, 0, 0, 1, 0, 0, s, 0, c, 0, 0, 0, 0, 1]); };
  const spinX = a => { const c = Math.cos(a), s = Math.sin(a); return new Float32Array([1, 0, 0, 0, 0, c, s, 0, 0, -s, c, 0, 0, 0, 0, 1]); };
  const spinZ = a => { const c = Math.cos(a), s = Math.sin(a); return new Float32Array([c, s, 0, 0, -s, c, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]); };
  const all = (...m) => m.reduce(mul);
  let slide = 0, world = null; // moves a whole picture up or down, and turns it
  function camera(eye, to, fov, aspect) {
    const sub = (a, b) => a.map((v, i) => v - b[i]), unit = a => { const l = Math.hypot(...a); return a.map(v => v / l); }, cross = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]], dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    const z = unit(sub(eye, to)), x = unit(cross([0, 1, 0], z)), y = cross(z, x), f = 1 / Math.tan(fov / 2), near = .5, far = 40;
    gl.uniform3fv(U.eye, eye);
    gl.uniformMatrix4fv(U.VP, false, mul(new Float32Array([f / aspect, 0, 0, 0, 0, f, 0, 0, 0, -slide, (far + near) / (near - far), -1, 0, 0, 2 * far * near / (near - far), 0]),
      new Float32Array([x[0], y[0], z[0], 0, x[1], y[1], z[1], 0, x[2], y[2], z[2], 0, -dot(x, eye), -dot(y, eye), -dot(z, eye), 1])));
  }
  function put(name, at, { color, glow = [0, 0, 0], light = 1.75, grain = 0, disc = 0, lit = 0, rough } = {}) {
    const m = models[name];
    if (day) { // on white, light does not show: what glows on black is blue here
      if (lit) color = mix(color || m.color, INK, clamp(glow[2] * 2)); else if (color === pale) color = stone;
      glow = glow.map(c => c * (disc ? 1 : lit ? .12 : .5));
    }
    gl.uniformMatrix4fv(U.M, false, world ? mul(world, at) : at); gl.uniform3fv(U.color, color || m.color); gl.uniform3fv(U.glow, glow);
    gl.uniform1f(U.metal, m.metal); gl.uniform1f(U.rough, rough ?? m.rough); gl.uniform1f(U.grain, grain); gl.uniform1f(U.light, light); gl.uniform1f(U.disc, disc); gl.uniform1f(U.lit, lit);
    gl.bindVertexArray(m.vao); gl.drawElements(gl.TRIANGLES, m.count, m.type, 0);
  }

  // `calm`, from the page, says whether to hold still
  const clamp = v => Math.max(0, Math.min(1, v)), out = v => 1 - (1 - clamp(v)) ** 3, ease = v => { v = clamp(v); return v * v * (3 - 2 * v); };
  const DATA = [.21, .24, .86]; // the color of the speed chart
  const dark = [.05, .05, .057], pale = [.8, .78, .75];
  const INK = [.07, .09, .62], stone = [.3, .29, .28];
  let day = root.dataset.theme === 'light';
  gl.uniform1f(U.day, day ? 1 : 0);

  // --- the title: rows of blocks climb around the stone, one for each answer being written
  const ROWS = 8, rows = new Float32Array(ROWS);
  let active = 0, waiting = 0, speed = 0, flow = 0, turn = .35, push = 0, held = null, born = 0, gone = 0;
  function title(t, dt, aspect) {
    if (calm.matches) { born = 9; rows.forEach((_, i) => rows[i] = i < active ? 1 : 0); }
    else {
      born += dt; if (held == null) { turn += dt * .28 + push * dt; push *= Math.exp(-dt * 2.5); }
      flow += dt * (.1 + Math.min(speed, 60) * .004);
      for (let i = 0; i < ROWS; i++) rows[i] += ((i < active ? 1 : 0) - rows[i]) * Math.min(1, dt * 1.6);
    }
    // scrolling away: the view climbs over the stone, which turns while its net lifts off
    const box = stage.getBoundingClientRect(), to = calm.matches ? 0 : clamp((60 - box.top) / (box.height * .8));
    gone += (to - gone) * (1 - Math.exp(-dt * 9)); const lift = ease(gone);
    const wide = Math.max(1, .92 / aspect), d = 7.6 * wide;
    camera([0, 1.55 + d * (.2 + lift * .55), d * (1 - lift * .3)], [0, 1.36 + lift * .5, 0], .5, aspect);
    const w = spinY(turn + gone * 2.6), lamp = day ? 1 : ease(born / 1.6), busy = rows.reduce((a, b) => a + b, 0), shine = DATA.map(c => c * Math.min(1.5, .5 + busy * .3) * Math.min(1, busy));
    put('floor', w, { light: lamp, disc: 2.1, glow: shine.map(c => c * 1.5) });
    put('tripod', w, { light: lamp, grain: 1, glow: shine });
    const drop = 1 - out((born - .3) / 1.3);
    put('stone', mul(w, move(0, drop * 1.1, 0)), { light: lamp, grain: 1, glow: shine });
    put('net', all(w, move(0, drop * 1.7 + lift * 1.05, 0), spinY(drop * 1.5 + lift * 1.2)), { light: lamp, glow: shine });
    const back = spinY(-turn * 1.6 + flow * .6); // the resting blocks go round the other way
    for (let i = 0; i < 48; i++) {
      const s = out((born - .9 - i * .018) / .5); if (s <= 0) continue;
      put('block', all(w, back, spinY(i / 48 * 2 * Math.PI), move(.765, 1.285 + (1 - s) * .5, 0), grow(.062 * s)), { light: lamp, color: pale });
    }
    const n = Math.max(1, Math.min(ROWS, Math.max(active, rows.filter(r => r > .02).length)));
    for (let k = 0; k < ROWS; k++) if (rows[k] > .02) for (let j = 0; j < 15; j++) {
      const p = (j / 15 + flow) % 1, s = rows[k] * ease(p / .08) * (1 - ease((p - .72) / .28));
      if (s < .01) continue;
      put('block', all(w, spinY(k / n * 2 * Math.PI + p * 3.1), move(.79 - .4 * p ** 1.7, 1.32 + p * 1.85, 0), spinY(.2), grow(.075 * s)), { light: 1.3, color: pale, glow: DATA.map(c => c * .7), lit: 1 });
    }
  }

  // --- the pictures of the story; each goes from 0 to 1 with the scroll, and is complete at 1
  const pictures = {
    turns: (p, aspect) => {
      camera([0, 3.7, 5.2], [0, -.08, .06], .43 * Math.max(1, 1.45 / aspect) ** .9, aspect);
      const w = spinY(-.42), step = p * 27;
      put('tray', w);
      for (let i = 0; i < 24; i++) {
        const s = p >= 1 ? 1 : out((step - i) / 1.1); if (s <= 0) continue;
        const fresh = p >= 1 ? 0 : clamp(1 - (step - i - 1) / 3);
        put('block', all(w, move(-1.22 + (i >> 2) * .485, .11 + (1 - s) * .7, (i % 4 - 1.5) * .45), grow(.38 * s, .2 * s, .27 * s)), { light: 1.5, glow: DATA.map(c => c * fresh * .9), lit: 1 });
      }
    },
    memory: (p, aspect) => {
      camera([0, 2.7, 5.2], [0, .06, 0], .42 * Math.max(1, 1.45 / aspect) ** .9, aspect);
      const w = spinY(-.55 + (1 - ease(p)) * .25), land = p >= 1 ? 1 : out(p / .55);
      for (let i = 0; i < 4; i++) put('slab', all(w, move(0, -.42 + i * .165, 0), spinY([.05, -.04, .03, -.02][i])), { color: dark });
      put('slab', all(w, move(0, .25 + (1 - land) * 1.5, 0), spinY((1 - land) * .9)));
    },
    key: (p, aspect) => {
      camera([0, .35, 6.4], [0, .1, 0], .42 * Math.max(1, 1 / aspect), aspect);
      put('key', all(spinZ(-.62), spinY(.5 + ease(p) * 2 * Math.PI)), { grain: 0 });
    },
    scroll: (p, aspect) => {
      camera([0, 1.1, 5.4], [0, 0, 0], .36 * Math.max(1, 1.45 / aspect), aspect);
      const w = all(spinY(-.45 + Math.sin(p * 2 * Math.PI) * .55), spinZ(.12), spinX(.12 + Math.sin(p * 4 * Math.PI) * .06));
      put('scroll', w, { color: [.74, .66, .54] }); put('seal', w);
    },
  };

  // where the reader is: 0 at the middle of the first step, 1 at the second, and so on
  const steps = [...document.querySelectorAll('[data-step]')], story = document.getElementById('story');
  let place = null;
  function reading() {
    const boxes = steps.map(s => s.getBoundingClientRect()), scene = story.getBoundingClientRect();
    const beside = boxes[0].left > scene.right || boxes[0].right < scene.left; // else the words pass below the picture
    const line = beside ? innerHeight / 2 + 30 : scene.bottom + (innerHeight - scene.bottom) * .55, mid = b => b.top + b.height / 2;
    let i = 0; while (i < boxes.length - 2 && mid(boxes[i + 1]) < line) i++;
    return Math.max(-.6, Math.min(steps.length - .4, i + (line - mid(boxes[i])) / (mid(boxes[i + 1]) - mid(boxes[i]))));
  }
  const nearest = p => Math.max(0, Math.min(steps.length - 1, Math.round(p)));
  function tale(t, dt, aspect) {
    const to = reading();
    place = place == null || calm.matches ? to : place + (to - place) * (1 - Math.exp(-dt * 9));
    if (Math.abs(to - place) < .0005) place = to;
    steps.forEach((s, i) => s.classList.toggle('on', i === nearest(to)));
    steps.forEach((s, i) => {
      const o = place - i, paint = pictures[s.dataset.step];
      if (calm.matches) { if (i === nearest(to)) paint(1, aspect); return; }
      const away = clamp((Math.abs(o) - .24) / .5); if (away >= 1) return;
      slide = Math.sign(o) * away * away * 2.6; world = mul(spinX(-Math.sign(o) * away * .9), spinY(o * .7));
      gl.clear(gl.DEPTH_BUFFER_BIT); paint(clamp((o + .42) / .68), aspect);
      slide = 0; world = null;
    });
  }

  // --- Status, Connect and Access: small pictures that go from 0 to 1 while they travel up the screen
  const part = (p, from, to) => ease((p - from) / (to - from)), mix = (a, b, k) => a.map((v, i) => v + (b[i] - v) * k);
  const gold = models.key.color, ember = [.05, .048, .045];
  const scrubs = {
    // the three in Status show the server's own numbers: a row for each answer being written,
    answers: (p, aspect, t) => {
      camera([0, 3.1, 7], [0, 1.62, 0], .52 * Math.max(1, 1.1 / aspect), aspect);
      const w = spinY(.3 + p * 2.4), glow = DATA.map(c => c * Math.min(1, active) * .8), n = Math.min(ROWS, active);
      put('tripod', w, { grain: 1, glow }); put('stone', w, { grain: 1, glow }); put('net', mul(w, move(0, (1 - part(p, .1, .9)) * 1.1, 0)), { glow });
      for (let k = 0; k < n; k++) for (let i = 0; i < 9; i++) {
        const q = (i / 9 + t * .16) % 1, s = part(p, .5, .9) * ease(q / .08) * (1 - ease((q - .72) / .28)); if (s < .01) continue;
        put('block', all(w, spinY(k / n * 2 * Math.PI + q * 3.1), move(.82 - .4 * q ** 1.7, 1.32 + q * 1.7, 0), grow(.14 * s)), { light: 1.3, color: pale, glow: DATA.map(c => c * .7), lit: 1 });
      }
    },
    // a block for each request that waits (the tray holds 24),
    queue: (p, aspect) => {
      camera([0, 3.7, 5.2], [0, -.05, 0], .5 * Math.max(1, 1.3 / aspect) ** .9, aspect);
      const w = all(spinY(-.42 + (1 - ease(p)) * 1.5), spinX((1 - ease(p)) * .7)); put('tray', w);
      for (let i = 0; i < Math.min(24, waiting); i++) {
        const s = part(p, .4 + i * .02, .6 + i * .016); if (s <= 0) continue;
        put('block', all(w, move(-1.22 + (i >> 2) * .485, .11 + (1 - s) * .7, (i % 4 - 1.5) * .45), grow(.38 * s, .2 * s, .27 * s)), { light: 1.5, glow: DATA.map(c => c * .6), lit: 1 });
      }
    },
    // and the record of what was used
    record: (p, aspect) => {
      camera([0, 1.1, 5.4], [0, 0, 0], .38 * Math.max(1, 1.45 / aspect), aspect);
      const w = all(spinY(-.45 + (1 - ease(p)) * 2.6), spinZ(.12), spinX(.12)); put('scroll', w, { color: [.74, .66, .54] }); put('seal', w);
    },
    // an app and the server: the key goes between them and turns, then blocks cross over
    link: (p, aspect) => {
      camera([0, 1.5, 11], [0, .02, 0], .315 * Math.max(1, 2.25 / aspect), aspect);
      const glow = DATA.map(c => c * part(p, .7, 1) * .9), turn = part(p, .34, .56);
      put('slab', all(move(-2.75, 0, 0), spinY(.5 - .25 * p), spinX(1.25), grow(.95)), { glow: DATA.map(c => c * part(p, .5, .62) * .25) });
      const server = all(move(2.75, -1.32, 0), spinY(.4 + p * 1.6), grow(.92));
      put('tripod', server, { grain: 1, glow }); put('stone', server, { grain: 1, glow }); put('net', server, { glow });
      put('key', all(move(-.1, -.3 + (1 - out(p / .34)) * 2.6, 0), spinZ(Math.PI / 2), spinY(.35 + turn * Math.PI), grow(.8)));
      for (let i = 0; i < 17; i++) {
        const s = part(p, .54 + i * .021, .64 + i * .021), k = i / 16; if (s <= 0) continue;
        put('block', all(move(-1.75 + k * 3.95, .72 + Math.sin(k * Math.PI) * .75, 0), spinY(.5 + k * 2), spinZ(k * 1.5), grow(.135 * s)), { light: 1.3, color: pale, glow: DATA.map(c => c * .7), lit: 1 });
      }
    },
    // a key arrives
    add: (p, aspect) => {
      camera([0, .3, 6.4], [0, .05, 0], .44 * Math.max(1, 1.2 / aspect), aspect);
      put('key', all(move(0, (1 - out(p / .8)) * 2.6, 0), spinZ(-.95), spinY(.5 + part(p, 0, 1) * 2 * Math.PI)));
    },
    // a key loses its shine and falls over
    remove: (p, aspect) => {
      camera([0, .3, 6.4], [0, .05, 0], .44 * Math.max(1, 1.2 / aspect), aspect);
      const cold = part(p, .2, .65), fall = part(p, .4, 1);
      put('key', all(move(0, -.62 * fall, 0), spinX(-.75 * fall), spinZ(-.95 - .75 * fall), spinY(.5)), { color: mix(gold, ember, cold), rough: .3 + cold * .4, light: 1.75 - cold * .75 });
    },
    // the net lifts and the blocks go out in every direction
    open: (p, aspect) => {
      camera([0, 3.2, 7], [0, 1.82, 0], .62 * Math.max(1, 1.2 / aspect), aspect);
      const w = spinY(.3 + p * 1.2), lift = part(p, .1, .7), glow = DATA.map(c => c * part(p, .4, .9) * .7);
      put('tripod', w, { grain: 1, glow }); put('stone', w, { grain: 1, glow }); put('net', mul(w, move(0, lift * .95, 0)), { glow });
      for (let i = 0; i < 27; i++) {
        const ring = i / 9 | 0, s = part(p, .4 + ring * .1, .72 + ring * .1); if (s <= 0) continue;
        put('block', all(w, spinY((i % 9 + ring * .5) / 9 * 2 * Math.PI), move(.7 + s * (1.75 - ring * .4), 1.6 + s * .12, 0), grow(.12 * s)), { light: 1.3, color: pale, glow: DATA.map(c => c * .7), lit: 1 });
      }
    },
  };
  function scrub(canvas) {
    const paint = scrubs[canvas.dataset.scrub], late = { queue: .18, record: .36, remove: .18, open: .36 }[canvas.dataset.scrub] || 0;
    const target = () => {
      if (calm.matches) return 1;
      const r = canvas.getBoundingClientRect(), way = innerHeight * .62, now = (innerHeight - r.top - r.height * .35) / way;
      const end = now + (root.scrollHeight - innerHeight - scrollY) / way; // near the foot of the page there is less way to go
      const row = canvas.closest('.cmds, .view') && innerWidth > 1000; // side by side they go one after the other
      return clamp(row ? now / Math.min(1, end) * 1.36 - late : now / Math.min(1, end));
    };
    const v = { canvas, seen: false, at: null, fresh: false, moving: () => v.fresh || v.at !== target() || (active > 0 && canvas.dataset.scrub === 'answers'), draw: (t, dt, aspect) => {
      const to = target(); v.at = v.at == null || calm.matches ? to : v.at + (to - v.at) * (1 - Math.exp(-dt * 9)); if (Math.abs(to - v.at) < .0005) v.at = to;
      v.fresh = false; paint(v.at, aspect, t);
    } };
    return v;
  }

  // --- the logo: gold wires that wind up the shape of the stone, around a light. Made here, not in Blender
  const TAU = 2 * Math.PI, shell = (u, r = 0) => { const y = -Math.cos(u * Math.PI); return [(.8 + r) * Math.sin(u * Math.PI) * (1 - .17 * y), y * (1.02 + r)]; };
  function shape(name, parts, look) {
    const v = [], f = [];
    for (const [points, sides, closed] of parts) { // each part is rows of [place, normal]; neighbours are joined
      const at = v.length / 6, n = points.length / sides; points.forEach(q => v.push(...q));
      for (let i = 0; i < (closed ? n : n - 1); i++) for (let k = 0; k < sides; k++) {
        const a = at + i * sides + k, b = at + i * sides + (k + 1) % sides, c = at + (i + 1) % n * sides + k, d = at + (i + 1) % n * sides + (k + 1) % sides; f.push(a, b, d, a, d, c);
      }
    }
    const vao = gl.createVertexArray(); gl.bindVertexArray(vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer()); gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(v), gl.STATIC_DRAW);
    for (const i of [0, 1]) { gl.enableVertexAttribArray(i); gl.vertexAttribPointer(i, 3, gl.FLOAT, false, 24, i * 12); }
    gl.vertexAttrib4f(2, 1, 1, 1, 1); // open to the light everywhere
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, gl.createBuffer()); gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, new Uint16Array(f), gl.STATIC_DRAW);
    models[name] = { vao, count: f.length, type: gl.UNSIGNED_SHORT, ...look };
  }
  function wire(path, thick, closed) { // a round wire along a path
    const sub = (a, b) => a.map((x, i) => x - b[i]), unit = a => { const l = Math.hypot(...a) || 1; return a.map(x => x / l); }, cross = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    const n = path.length, points = [];
    path.forEach((p, i) => {
      const t = unit(sub(path[closed ? (i + 1) % n : Math.min(i + 1, n - 1)], path[closed ? (i + n - 1) % n : Math.max(i - 1, 0)])), a = unit(cross(t, unit([p[0], p[1] * .5, p[2]]))), b = cross(a, t), r = thick(i / (n - 1));
      for (let k = 0; k < 20; k++) { const c = Math.cos(k / 20 * TAU), s = Math.sin(k / 20 * TAU), d = a.map((x, j) => x * c + b[j] * s); points.push([...p.map((x, j) => x + d[j] * r), ...d]); }
    });
    return [points, 20, closed];
  }
  const round = (rows, sides, at) => { // a surface turned around the upright axis
    const points = []; for (let i = 0; i <= rows; i++) { const [r, y, nr, ny] = at(i / rows); for (let k = 0; k < sides; k++) { const c = Math.cos(k / sides * TAU), s = Math.sin(k / sides * TAU); points.push([r * c, y, r * s, nr * c, ny, nr * s]); } }
    return [points, sides, false];
  };
  const loop = (r, y, thick) => wire(Array.from({ length: 64 }, (_, i) => [r * Math.cos(i / 64 * TAU), y, r * Math.sin(i / 64 * TAU)]), () => thick, true);
  const net = [], LOW = .2, HIGH = .955;
  for (let k = 0; k < 6; k++) net.push(wire(Array.from({ length: 65 }, (_, i) => {
    const q = i / 64, [r, y] = shell(LOW + (HIGH - LOW) * q), a = k / 6 * TAU + q * Math.PI * .95;
    return [r * Math.cos(a), y, r * Math.sin(a)];
  }), q => (.034 + .042 * Math.sin(Math.PI * (.22 + q * .72))) * Math.min(1, Math.sqrt(q / .045))));
  const [foot, low] = shell(LOW), sphere = (r, y) => round(36, 72, q => { const s = Math.sin(q * Math.PI), c = -Math.cos(q * Math.PI); return [r * s, y + r * c, s, c]; });
  shape('logonet', [...net, loop(foot, low, .075), sphere(.1, 1.06)], { color: [1, .56, .2], metal: 1, rough: .24 });
  shape('logocore', [sphere(.46, -.08)], { color: [.13, .16, .75], metal: 0, rough: .12 });
  const logo = document.getElementById('logo'), brand = logo.closest('a');
  let spun = null, extra = 0;
  // it turns once as the page opens, with the scroll, and once more under the pointer; at rest it costs nothing
  const facing = () => calm.matches ? .3 : .3 + scrollY * .0022 + extra;
  brand.addEventListener('pointerenter', () => { if (!calm.matches) { extra += TAU / 2; start(); } });
  const mark = { canvas: logo, fine: 4, seen: false, moving: () => spun !== facing(), draw: (t, dt, aspect) => {
    const to = facing(); if (spun == null) spun = to - (calm.matches ? 0 : TAU / 2);
    spun = calm.matches ? to : spun + (to - spun) * (1 - Math.exp(-dt * 3.2)); if (Math.abs(to - spun) < .002) spun = to;
    camera([0, .75, 7.5], [0, .02, 0], .37, aspect); // leaves room for the disc behind it, which is white or black with the page
    const w = all(spinZ(-.14), spinY(spun));
    put('logocore', w, { glow: [.012, .018, .16], lit: 1, light: day ? 2.6 : 2.2 }); put('logonet', w, { light: day ? 3 : 2.3 });
    root.classList.add('solid'); // the page takes the still picture away
  } };

  const views = [{ canvas: stage, seen: false, moving: () => true, draw: title }, { canvas: story, seen: false, moving: () => place !== reading(), draw: tale }, ...[...document.querySelectorAll('[data-scrub]')].map(scrub), mark];
  let lost = false;
  function render(v, t, dt) {
    const c = v.canvas, d = Math.min(devicePixelRatio || 1, 1.75), w = Math.round(c.clientWidth * d), h = Math.round(c.clientHeight * d);
    if (!w || !h || lost) return;
    if (c.width !== w || c.height !== h) { c.width = w; c.height = h; }
    const fine = Math.max(1, Math.min(v.fine || 1, 2048 / w)), W = Math.round(w * fine), H = Math.round(h * fine); // small pictures are drawn larger, for clean edges
    if (surface.width < W || surface.height < H) { surface.width = Math.max(surface.width, W); surface.height = Math.max(surface.height, H); }
    gl.viewport(0, 0, W, H); gl.clearColor(0, 0, 0, 0); gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    v.draw(t, dt, w / h);
    const g = c.getContext('2d'); g.clearRect(0, 0, w, h); g.globalAlpha = day && c === stage ? ease(born / 1.2) : 1; g.imageSmoothingQuality = 'high'; g.drawImage(surface, 0, surface.height - H, W, H, 0, 0, w, h);
  }

  // draws only what is on screen and moving, at most 40 times a second: the model needs the same graphics card
  let running = false, last = 0;
  const busy = () => views.filter(v => v.seen && v.moving());
  function tick(t) {
    if (document.hidden || calm.matches || lost || !busy().length) { running = false; return; }
    requestAnimationFrame(tick);
    if (t - last < 24) return;
    const dt = Math.min(.5, (t - last) / 1000); last = t; // real time, also where few frames are shown
    for (const v of busy()) render(v, t / 1000, dt);
  }
  function start() { if (!running && !document.hidden && !calm.matches && !lost && busy().length) { running = true; last = performance.now(); requestAnimationFrame(tick); } }
  const still = () => views.forEach(v => render(v, 0, 0));
  const watch = new IntersectionObserver(list => {
    for (const e of list) {
      const v = views.find(v => v.canvas === e.target); v.seen = e.isIntersecting;
    }
    start();
  });
  views.forEach(v => watch.observe(v.canvas));
  const resized = new ResizeObserver(list => list.forEach(e => render(views.find(v => v.canvas === e.target), 0, 0)));
  views.forEach(v => resized.observe(v.canvas));
  calm.addEventListener('change', () => { if (calm.matches) return still(); born = 0; start(); });
  addEventListener('theme', () => { day = root.dataset.theme === 'light'; gl.uniform1f(U.day, day ? 1 : 0); still(); });
  document.addEventListener('visibilitychange', start);
  let shown = -1;
  addEventListener('scroll', () => {
    if (!calm.matches) return start();
    const n = nearest(reading()); if (n !== shown) { shown = n; render(views[1], 0, 0); } // paused: pictures only change places
  }, { passive: true });
  surface.addEventListener('webglcontextlost', () => { lost = true; }); // the last picture stays

  // drag to turn the stone
  stage.onpointerdown = e => { held = e.clientX; push = 0; stage.setPointerCapture(e.pointerId); };
  stage.onpointermove = e => {
    if (held == null) return;
    const d = (e.clientX - held) * .008; held = e.clientX; turn += d; push = d * 12;
    if (calm.matches) render(views[0], 0, 0);
  };
  stage.onpointerup = stage.onpointercancel = () => held = null;

  // the page sends the server's numbers every two seconds
  const show = s => {
    const before = active + ' ' + waiting; active = s ? s.active : 0; waiting = s ? s.waiting : 0; speed = s ? s.tokens_per_second : 0;
    const text = !active ? 'When someone asks, blocks climb the stone. Each row is one answer.' : active === 1 ? 'One answer is being written now.' : `${active} answers are being written now.`;
    const line = document.getElementById('stagetext'); if (line.textContent !== text) line.textContent = text;
    if (calm.matches) render(views[0], 0, 0);
    if (before !== active + ' ' + waiting) for (const v of views) if (v.canvas.closest('.view')) { if (calm.matches) render(v, 0, 0); else v.fresh = true; }
    start();
  };
  addEventListener('server', e => show(e.detail)); show(window.serverStatus);
})();
