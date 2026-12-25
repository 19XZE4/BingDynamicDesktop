/* Liquid glass for a web view: draws the wallpaper and the glass controls over it in WebGL 1.
   WebKit can't refract with backdrop-filter, but the app owns the wallpaper, so the glass can bend it here.

   const g = LiquidGlass.create({ canvas, root });
   g.setImage(url, { fade: 900 })          crossfade to a picture (cover-fit); returns a promise
   g.setBackground(['#0b1230', '#31406f'], { fade: 900 })   vertical gradient instead of a picture
   g.setShade({ top: .3, bottom: .5, color: '#0a0c12', vignette: .3 })   strengths 0..1
   g.refresh()   look again (rarely needed)        g.destroy()
   create() also takes plain: true (skip WebGL, use the CSS look) and fetchBlob(url), a second way
   to get a picture's bytes when fetch() isn't allowed to.

   Elements inside root:
     data-glass="regular | clear | thumb"
     data-glass-tint="#rrggbb"  data-glass-tint-amount="0..1"   (one prominent control)
     data-glass-ink="auto"      over bright pictures the glass turns light; style dark text with
                                [data-glass-tone=light]. Without it the glass always suits white text.
     data-glass-bands='[[from,to,"#top","#bottom",amount,grey], ...]'   from/to 0..1 across the element:
                                colours inside the glass (the timeline's sky), so the thumb bends them too.
   The element itself needs a border-radius and NO background, border, shadow or backdrop-filter. */
(function () {
  'use strict';
  const MAX_SHAPES = 24, MAX_TEX = 2560, BLUR_DIV = 2, WIDE_DIV = 8;
  const VS = 'attribute vec2 p;uniform vec4 uBox;uniform vec2 uView;varying vec2 v;' +
    'void main(){v=mix(uBox.xy,uBox.zw,p);vec2 q=v/uView*2.-1.;gl_Position=vec4(q.x,-q.y,0.,1.);}'; // v: CSS px, y down
  const P = '#ifdef GL_FRAGMENT_PRECISION_HIGH\nprecision highp float;\n#else\nprecision mediump float;\n#endif\nvarying vec2 v;uniform vec2 uView;';
  const FS = {
    // A picture (cover-fit) or gradient strip.
    layer: P + 'uniform sampler2D uTex;uniform vec4 uFit;uniform float uA;void main(){gl_FragColor=vec4(texture2D(uTex,(v/uView-.5)*uFit.xy+.5).rgb,uA);}',
    shade: P + 'uniform vec4 uShade;uniform vec3 uCol;void main(){float t=1.-smoothstep(0.,110.,v.y),b=smoothstep(uView.y-320.,uView.y,v.y);' +
      'vec2 q=v/uView-vec2(.5,.45);float g=smoothstep(.36,.85,length(q*vec2(1.,1.08)))*uShade.z;' +
      'float a=1.-(1.-t*uShade.x)*(1.-b*b*uShade.y)*(1.-g);gl_FragColor=vec4(uCol,a);}',
    copy: P + 'uniform sampler2D uTex;void main(){vec2 u=v/uView;gl_FragColor=vec4(texture2D(uTex,vec2(u.x,1.-u.y)).rgb,1.);}',
    // Four bilinear taps: a clean 4x4 box when shrinking.
    down: P + 'uniform sampler2D uTex;uniform vec2 uPx;void main(){vec2 u=vec2(v.x/uView.x,1.-v.y/uView.y);' +
      'gl_FragColor=vec4((texture2D(uTex,u+uPx).rgb+texture2D(uTex,u-uPx).rgb+texture2D(uTex,u+vec2(uPx.x,-uPx.y)).rgb+texture2D(uTex,u+vec2(-uPx.x,uPx.y)).rgb)*.25,1.);}',
    blur: P + 'uniform sampler2D uTex;uniform vec2 uPx;void main(){vec2 u=vec2(v.x/uView.x,1.-v.y/uView.y);' +
      'vec3 c=texture2D(uTex,u).rgb*.2270270;c+=(texture2D(uTex,u+uPx*1.3846154).rgb+texture2D(uTex,u-uPx*1.3846154).rgb)*.3162162;' +
      'c+=(texture2D(uTex,u+uPx*3.2307692).rgb+texture2D(uTex,u-uPx*3.2307692).rgb)*.0702703;gl_FragColor=vec4(c,1.);}',
    glass: P + `
uniform sampler2D uScene,uBlur,uWide,uBands;
uniform vec4 uRect;      // centre, half size
uniform vec4 uGeo;       // radius, bevel width, glass depth, px ratio
uniform vec4 uMat;       // blur 0..1, wide mix, saturation, magnify
uniform vec4 uTone;      // multiply, white lift, luminance ceiling (<0: floor, dark ink), opacity
uniform vec4 uTint;uniform vec4 uTouch; // touch: x,y,strength,hover
uniform vec3 uExtra;     // bands on, solid 0..1, shadow
float sd(vec2 p){vec2 q=abs(p)-uRect.zw+uGeo.x;return length(max(q,0.))+min(max(q.x,q.y),0.)-uGeo.x;}
vec2 nrm(vec2 p){vec2 q=abs(p)-uRect.zw+uGeo.x;vec2 n=(q.x>0.&&q.y>0.)?normalize(q+1e-4):(q.x>q.y?vec2(1.,0.):vec2(0.,1.));return n*vec2(p.x<0.?-1.:1.,p.y<0.?-1.:1.);}
vec2 uv(vec2 p){vec2 u=clamp(p/uView,.001,.999);return vec2(u.x,1.-u.y);}
vec3 look(vec2 p,float b){vec2 u=uv(p);vec3 s=texture2D(uScene,u).rgb;if(b<=0.)return s;
  vec3 m=texture2D(uBlur,u).rgb;return mix(s,m,b);}
vec3 band(vec3 c,vec2 p){if(uExtra.x<.5)return c;vec2 u=(p-uRect.xy)/(uRect.zw*2.)+.5;vec4 b=texture2D(uBands,clamp(u,vec2(.002,.03),vec2(.998,.97)));
  return mix(c,b.rgb,b.a);}
float lum(vec3 c){return dot(pow(max(c,0.),vec3(2.2)),vec3(.2126,.7152,.0722));}
void main(){
  vec2 p=v-uRect.xy;float d=sd(p);float aa=.5/uGeo.w;float inside=1.-smoothstep(-aa,aa,d);
  // Soft shadow, outside only, falling away from the light.
  float sdw=sd(p-vec2(0.,uExtra.z*6.));float sh=(1.-smoothstep(-16.,26.,sdw))*uExtra.z*.38+exp(-max(d,0.)*.5)*uExtra.z*.10;
  sh*=1.-inside;
  if(inside<=0.){gl_FragColor=vec4(0.,0.,0.,sh*uTone.w);return;}
  vec2 n=nrm(p);
  // Bevel: flat in the middle, a convex squircle shoulder rolling off to the rim. Snell's law bends the view.
  float t=clamp(1.+d/uGeo.y,0.,1.);float t2=t*t;float k=max(1.-t2*t2,.002);float hgt=sqrt(sqrt(k));
  float slope=t2*t/(hgt*hgt*hgt);float a1=atan(slope);float a2=asin(sin(a1)/1.5);
  float bend=(hgt*.55+.6)*uGeo.z*tan(a1-a2);
  vec2 c0=uRect.xy+p*uMat.w;float split=.075*t2;
  float b=uMat.x*(1.-.55*t2*t); // the shoulder stays crisper than the face
  vec2 off=-n*bend;
  vec3 g=look(c0+off,b);
  if(bend>.6){g.r=look(c0+off*(1.-split),b).r;g.b=look(c0+off*(1.+split),b).b;}
  g=band(g,c0+off);
  vec3 wide=texture2D(uWide,uv(c0+off*1.4)).rgb;
  g=mix(g,wide,uMat.y);
  float y=dot(g,vec3(.2126,.7152,.0722));g=max(mix(vec3(y),g,uMat.z),0.);
  g=mix(g,uTint.rgb,uTint.a);
  g=g*uTone.x;g+=(1.-g)*uTone.y;
  if(uExtra.y>0.)g=mix(g,uTone.z<0.?vec3(.93,.94,.96):vec3(.12,.13,.16),uExtra.y);
  // Body light: brighter shoulder towards the light, a little shade away from it.
  vec2 L=normalize(vec2(-.55,-.83));float nl=dot(n,L);
  g*=1.+t2*.34*(.55+.45*nl);g+=(t2*t2)*max(nl,0.)*.05;
  float r=length(v-uTouch.xy);g+=uTouch.z*.22*exp(-r*r/2600.)+uTouch.w*.05;
  // Keep text readable whatever is behind: a soft ceiling (white text) or floor (dark text) on luminance.
  float Y=lum(g);
  if(uTone.z>0.){float kn=uTone.z*.66,w=uTone.z-kn;if(Y>kn){float Z=kn+w*(1.-exp(-(Y-kn)/w));g*=pow(Z/Y,1./2.2);}}
  else{float f=-uTone.z;if(Y<f)g=mix(g,vec3(1.),clamp((pow(f,1./2.2)-pow(max(Y,0.),1./2.2))/(1.-pow(max(Y,0.),1./2.2)+.001),0.,1.));}
  // Specular rim: a hairline that catches the light top left, answers bottom right and dies between.
  float line=smoothstep(-1.7,-.8,d)*(1.-smoothstep(-.5,.3,d));
  // Where along the edge: brightest at the two corners that face the light and its opposite.
  vec2 e=(p/uRect.zw)*.5+.5;float tl=1.-clamp(e.x*.8+e.y*.2,0.,1.),br=clamp(e.x*.8+e.y*.2,0.,1.);
  float hot=pow(max(nl,0.),1.6)*(.18+.95*tl*tl)+pow(max(-nl,0.),1.8)*(.10+.75*br*br);
  float soft=exp(d*.34)*(pow(max(nl,0.),2.)*tl*tl*.30+pow(max(-nl,0.),2.)*br*br*.20);
  vec3 lc=mix(vec3(1.),wide/max(max(wide.r,max(wide.g,wide.b)),.05),.22);
  g+=(1.-min(g,1.))*lc*(line*(hot+.05)+soft);
  // A fine dark contour keeps the edge visible on bright pictures.
  g*=1.-.16*smoothstep(-1.1,0.,d)*(1.-hot);
  gl_FragColor=vec4(g,1.)*1.;
  float A=inside+sh*(1.-inside);gl_FragColor=vec4(g*inside/max(A,.001),A*uTone.w);
}`,
  };
  // kind: bevel (px, and share of the half height), depth, blur, wide mix, saturation, magnify, white lift, ceiling, shadow
  const KIND = {
    regular: { bw: 26, bs: .82, depth: 1.7, blur: .8, wide: .08, sat: 1.4, mag: 1, lift: .06, top: .175, shadow: .8 },
    clear: { bw: 30, bs: .9, depth: 1.9, blur: .06, wide: 0, sat: 1.15, mag: 1, lift: .03, top: .3, shadow: .62 },
    thumb: { bw: 24, bs: 1, depth: 1.5, blur: 0, wide: 0, sat: 1.25, mag: .78, lift: .13, top: .36, shadow: 1 },
  };
  const hex = (s, d) => { const m = /^#?([0-9a-f]{3}|[0-9a-f]{6})$/i.exec((s || '').trim()); if (!m) return d || null; let h = m[1]; if (h.length === 3) h = h.replace(/./g, '$&$&'); const n = parseInt(h, 16); return [(n >> 16) / 255, ((n >> 8) & 255) / 255, (n & 255) / 255]; };
  const lin = (c) => Math.pow(c, 2.2);
  const Y = (r, g, b) => .2126 * lin(r) + .7152 * lin(g) + .0722 * lin(b);
  const mq = (q) => { try { return window.matchMedia(q); } catch (e) { return { matches: false }; } };
  const newCanvas = (w, h) => { const c = document.createElement('canvas'); c.width = w; c.height = h; return c; };
  const cache = new Map();      // decoded pictures, kept between visits to the overview
  // A web view can leave a request hanging instead of refusing it.
  const within = (ms, p) => Promise.race([p, new Promise((_, no) => setTimeout(() => no(new Error('no answer')), ms))]);
  let styled = false;
  const addStyle = () => {
    if (styled) return; styled = true;
    const s = document.createElement('style');
    s.textContent = '.no-lens [data-glass]{background:rgba(24,28,38,.46);-webkit-backdrop-filter:blur(14px) saturate(1.5);backdrop-filter:blur(14px) saturate(1.5);box-shadow:0 6px 18px rgba(0,0,0,.2),inset .5px 1px .5px -.5px rgba(255,255,255,.75),inset -.5px -1px .5px -.5px rgba(255,255,255,.35)}' +
      '.no-lens [data-glass=clear]{background:rgba(24,28,38,.3);-webkit-backdrop-filter:blur(3px);backdrop-filter:blur(3px)}' +
      '.no-lens [data-glass=thumb]{background:rgba(255,255,255,.24);-webkit-backdrop-filter:none;backdrop-filter:none}' +
      '.no-lens [data-glass][data-glass-tint]{background:var(--lg-tint,rgba(24,28,38,.5))}' +
      '.no-lens.solid-glass [data-glass]{background:rgb(34,38,48);-webkit-backdrop-filter:none;backdrop-filter:none}' +
      '.lg-pic{position:absolute;inset:0;pointer-events:none;background-size:cover;background-position:center}';
    document.head.appendChild(s);
  };

  function create({ canvas, root, plain, fetchBlob }) {
    addStyle();
    // WebGL draws off the page and each frame is copied to the visible canvas: some Macs show
    // every WebGL canvas in a web view as blank, although it draws correctly.
    const glc = document.createElement('canvas'), show = plain ? null : canvas.getContext('2d', { alpha: false });
    let gl = null, prog = {}, quad = null, fbo = {}, dead = false, broken = false;
    let W = 0, H = 0, dpr = 1;
    let layers = [];            // bottom to top: {src, tex, cover, map, a0, t0, ms}
    let shade = { top: 0, bottom: 0, vignette: 0, color: [.03, .04, .06] };
    let raf = 0, pollUntil = 0, needDraw = true, sceneDirty = true, lastKey = '', seq = 0, lastT = 0;
    let lostTimer = 0;
    const shapes = new Map();   // element -> remembered bits (bands texture, touch glow, tone)
    const ptr = { x: 0, y: 0, down: null, over: null };
    const rm = mq('(prefers-reduced-motion: reduce)'), rt = mq('(prefers-reduced-transparency: reduce)');
    let solid = null;
    const isSolid = () => (solid === null ? rt.matches : solid);
    const stats = { frames: 0, polls: 0, ms: 0 };

    // ---- GL set-up ----
    const compile = (fs) => {
      const p = gl.createProgram();
      for (const [t, s] of [[gl.VERTEX_SHADER, VS], [gl.FRAGMENT_SHADER, fs]]) {
        const o = gl.createShader(t); gl.shaderSource(o, s); gl.compileShader(o);
        if (!gl.getShaderParameter(o, gl.COMPILE_STATUS) && !gl.isContextLost()) throw new Error(gl.getShaderInfoLog(o));
        gl.attachShader(p, o);
      }
      gl.bindAttribLocation(p, 0, 'p'); gl.linkProgram(p);
      if (!gl.getProgramParameter(p, gl.LINK_STATUS) && !gl.isContextLost()) throw new Error(gl.getProgramInfoLog(p));
      const u = {};
      for (let i = 0, n = gl.getProgramParameter(p, gl.ACTIVE_UNIFORMS) || 0; i < n; i++) { const a = gl.getActiveUniform(p, i); u[a.name] = gl.getUniformLocation(p, a.name); }
      return { p, u };
    };
    const initGL = () => {
      prog = {}; for (const k in FS) prog[k] = compile(FS[k]);
      quad = gl.createBuffer(); gl.bindBuffer(gl.ARRAY_BUFFER, quad);
      gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([0, 0, 1, 0, 0, 1, 1, 1]), gl.STATIC_DRAW);
      gl.enableVertexAttribArray(0); gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
      gl.disable(gl.DEPTH_TEST); gl.blendFuncSeparate(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA, gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
      fbo = {}; W = 0;
    };
    const texture = (src) => {
      const t = gl.createTexture(); gl.bindTexture(gl.TEXTURE_2D, t);
      for (const [k, x] of [[gl.TEXTURE_MIN_FILTER, gl.LINEAR], [gl.TEXTURE_MAG_FILTER, gl.LINEAR], [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE]]) gl.texParameteri(gl.TEXTURE_2D, k, x);
      gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, false);
      if (src) gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, src);
      return t;
    };
    const target = (name, w, h) => {
      w = Math.max(1, Math.round(w)); h = Math.max(1, Math.round(h));
      const o = fbo[name]; if (o && o.w === w && o.h === h) return;
      if (o) { gl.deleteTexture(o.tex); gl.deleteFramebuffer(o.fb); }
      const tex = texture(null); gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
      const fb = gl.createFramebuffer(); gl.bindFramebuffer(gl.FRAMEBUFFER, fb);
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, tex, 0);
      fbo[name] = { tex, fb, w, h };
    };
    const use = (name, to) => {
      const { p, u } = prog[name]; gl.useProgram(p);
      if (to !== undefined) { const f = to ? fbo[to] : null; gl.bindFramebuffer(gl.FRAMEBUFFER, f ? f.fb : null); gl.viewport(0, 0, f ? f.w : glc.width, f ? f.h : glc.height); }
      gl.uniform2f(u.uView, W, H); gl.uniform4f(u.uBox, 0, 0, W, H); return u;
    };
    const tex = (unit, t, loc) => { gl.activeTexture(gl.TEXTURE0 + unit); gl.bindTexture(gl.TEXTURE_2D, t); gl.uniform1i(loc, unit); };
    const paint = () => gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);

    // ---- pictures ----
    // A 48x30 copy kept on the CPU says how bright the picture is behind each control.
    const lumaMap = (src) => {
      const c = newCanvas(48, 30), x = c.getContext('2d', { willReadFrequently: true });
      x.drawImage(src, 0, 0, 48, 30); return x.getImageData(0, 0, 48, 30).data;
    };
    const load = async (url) => {
      if (cache.has(url)) { const s = cache.get(url); cache.delete(url); cache.set(url, s); return s; }
      let bmp;
      try {
        let blob;
        try { const r = await within(4000, fetch(url)); if (!r.ok) throw new Error('HTTP ' + r.status); blob = await r.blob(); }
        catch (e) { if (!fetchBlob) throw e; blob = await fetchBlob(url); }
        bmp = await createImageBitmap(blob);
      } catch (e) {
        bmp = await new Promise((ok, no) => { const i = new Image(); i.crossOrigin = 'anonymous'; i.onload = () => ok(i); i.onerror = () => no(e); i.src = url; });
      }
      const w = bmp.width, h = bmp.height, k = Math.min(1, MAX_TEX / Math.max(w, h));
      const c = newCanvas(Math.round(w * k), Math.round(h * k)), x = c.getContext('2d');
      x.imageSmoothingQuality = 'high'; x.drawImage(bmp, 0, 0, c.width, c.height); if (bmp.close) bmp.close();
      c.map = lumaMap(c); cache.set(url, c);
      if (cache.size > 4) cache.delete(cache.keys().next().value);
      return c;
    };
    const push = (src, cover, fade, css) => {
      const now = performance.now(), ms = layers.length ? (rm.matches ? Math.min(fade, 200) : fade) : 0;
      layers.push({ src, cover, map: src.map, t0: now, ms, a: ms ? 0 : 1, css });
      if (broken) return cssLayer(css, ms);
      sceneDirty = true; wake();
    };
    const cssLayer = (css, ms) => {
      const d = document.createElement('div'); d.className = 'lg-pic'; d.setAttribute('aria-hidden', 'true');
      d.style.cssText = `background-image:${css};opacity:0;transition:opacity ${ms}ms ease;z-index:${getComputedStyle(canvas).zIndex}`;
      const old = [...root.querySelectorAll(':scope > .lg-pic')], last = old[old.length - 1];
      if (last) last.after(d); else canvas.before(d);
      void d.offsetWidth; d.style.opacity = '1'; setTimeout(() => old.forEach((o) => o.remove()), ms + 60);
    };

    // ---- what the glass sits on ----
    const behind = (r) => { // brightest-tenth and darkest-tenth luminance under a rect
      const v = []; const n = 7, m = 4;
      for (let j = 0; j < m; j++) for (let i = 0; i < n; i++) {
        const px = r.x + r.w * (i + .5) / n, py = r.y + r.h * (j + .5) / m; let c = [0, 0, 0];
        for (const l of layers) {
          const f = l.cover ? fit(l) : [1, 1], u = ((px / W - .5) * f[0] + .5) * 48, q = ((py / H - .5) * f[1] + .5) * 30;
          const o = (Math.min(29, Math.max(0, q | 0)) * 48 + Math.min(47, Math.max(0, u | 0))) * 4;
          for (let k = 0; k < 3; k++) c[k] += (l.map[o + k] / 255 - c[k]) * l.a;
        }
        const b = Math.max(0, Math.min(1, (py - H + 320) / 320)), s = 1 - (1 - b * b * shade.bottom) * (1 - Math.max(0, 1 - py / 110) * shade.top);
        v.push(Y(...c.map((x, k) => x + (shade.color[k] - x) * s)));
      }
      v.sort((a, b) => a - b); return { hi: v[Math.floor(v.length * .9)], mid: v[v.length >> 1], lo: v[Math.floor(v.length * .1)] };
    };
    const fit = (l) => { const a = l.src.width / l.src.height, b = W / H; return a > b ? [b / a, 1] : [1, a / b]; };

    // ---- reading the page ----
    const read = () => {
      const R = root.getBoundingClientRect(), kx = R.width / (root.offsetWidth || R.width) || 1; // a zoomed canvas scales the page
      const out = [], els = root.querySelectorAll('[data-glass]');
      for (const el of els) {
        if (out.length >= MAX_SHAPES) break;
        const kind = KIND[el.dataset.glass]; if (!kind) continue;
        const b = el.getBoundingClientRect(); if (b.width < 2 || b.height < 2) continue;
        const w = b.width / kx, h = b.height / kx, x = (b.left - R.left) / kx, y = (b.top - R.top) / kx;
        if (x > W + 20 || y > H + 20 || x + w < -20 || y + h < -20) continue;
        const cs = getComputedStyle(el); if (cs.visibility === 'hidden') continue;
        let op = 1; for (let e = el; e && e !== root; e = e.parentElement) op *= Number(getComputedStyle(e).opacity);
        if (op < .004) continue;
        const rr = cs.borderTopLeftRadius, half = Math.min(w, h) / 2;
        const rad = Math.min(half, rr.includes('%') ? parseFloat(rr) / 100 * Math.min(w, h) : (parseFloat(rr) || 0) * (w / (el.offsetWidth || w)));
        let s = shapes.get(el); if (!s) shapes.set(el, s = { touch: 0, hover: 0 });
        out.push({ el, s, kind, name: el.dataset.glass, x, y, w, h, rad: Math.max(rad, .5), op, tint: hex(el.dataset.glassTint), ta: el.dataset.glassTint ? Math.max(0, Math.min(1, Number(el.dataset.glassTintAmount || .5))) : 0, bands: el.dataset.glassBands || '', auto: el.dataset.glassInk === 'auto' });
      }
      for (const el of shapes.keys()) if (!els.length || !root.contains(el)) { const s = shapes.get(el); if (s.btex && gl) gl.deleteTexture(s.btex); shapes.delete(el); }
      out.sort((a, b) => (a.name === 'thumb') - (b.name === 'thumb'));
      return out;
    };
    const bandTexture = (s, text) => {
      if (s.btext === text && s.btex) return; if (s.btex) gl.deleteTexture(s.btex);
      let list = []; try { list = JSON.parse(text); } catch (e) { console.warn('data-glass-bands is not valid JSON'); }
      const c = newCanvas(400, 32), x = c.getContext('2d');
      for (const [a, b, top, bot, amt = .35, grey = 0] of list) {
        const mix = (h) => { const v = hex(h, [.5, .5, .5]), m = .3 * v[0] + .59 * v[1] + .11 * v[2]; return `rgba(${v.map((k) => Math.round((k + (m - k) * grey) * 255)).join()},${amt})`; };
        const x0 = Math.round(a * 400), x1 = Math.round(b * 400); if (x1 <= x0) continue;
        const g = x.createLinearGradient(0, 0, 0, 32); g.addColorStop(0, mix(top)); g.addColorStop(1, mix(bot));
        x.clearRect(x0, 0, x1 - x0, 32); x.fillStyle = g; x.fillRect(x0, 0, x1 - x0, 32);
      }
      s.btex = texture(c); s.btext = text;
    };

    // ---- one frame ----
    const size = () => {
      const w = root.clientWidth, h = root.clientHeight, d = Math.min(window.devicePixelRatio || 1, 2);
      if (w === W && h === H && d === dpr && fbo.scene) return false;
      if (!w || !h) return false;
      W = w; H = h; dpr = d; glc.width = Math.round(w * d); glc.height = Math.round(h * d);
      target('scene', glc.width, glc.height); target('comp', glc.width, glc.height);
      for (const n of ['b1', 'b2']) target(n, w / BLUR_DIV, h / BLUR_DIV);
      for (const n of ['w1', 'w2']) target(n, w / WIDE_DIV, h / WIDE_DIV);
      canvas.width = glc.width; canvas.height = glc.height;
      sceneDirty = true; return true;
    };
    const drawScene = () => {
      gl.disable(gl.BLEND); let u = use('layer', 'scene');
      if (!layers.length) { gl.clearColor(.04, .05, .07, 1); gl.clear(gl.COLOR_BUFFER_BIT); }
      layers.forEach((l, i) => {
        if (!l.tex) l.tex = texture(l.src);
        if (i) gl.enable(gl.BLEND);
        tex(0, l.tex, u.uTex); const f = l.cover ? fit(l) : [1, 1]; gl.uniform4f(u.uFit, f[0], f[1], 0, 0); gl.uniform1f(u.uA, i ? l.a : 1); paint();
      });
      if (shade.top || shade.bottom || shade.vignette) { gl.enable(gl.BLEND); u = use('shade'); gl.uniform4f(u.uShade, shade.top, shade.bottom, shade.vignette, 0); gl.uniform3fv(u.uCol, shade.color); paint(); }
      gl.disable(gl.BLEND);
      const half = (from, to) => { const x = use('down', to); tex(0, fbo[from].tex, x.uTex); gl.uniform2f(x.uPx, .25 / fbo[to].w, .25 / fbo[to].h); paint(); };
      const soften = (a, b, k) => { for (const [f, t, dx, dy] of [[a, b, k, 0], [b, a, 0, k]]) { const x = use('blur', t); tex(0, fbo[f].tex, x.uTex); gl.uniform2f(x.uPx, dx / fbo[a].w, dy / fbo[a].h); paint(); } };
      half('scene', 'b1'); soften('b1', 'b2', 1); half('b1', 'w1'); soften('w1', 'w2', 1); soften('w1', 'w2', 1);
    };
    const drawShape = (q, from) => {
      const k = q.kind, half = Math.min(q.w, q.h) / 2, u = use('glass');
      const m = Math.ceil(30 * k.shadow) + 6;
      gl.uniform4f(u.uBox, q.x - m, q.y - m, q.x + q.w + m, q.y + q.h + m);
      gl.uniform4f(u.uRect, q.x + q.w / 2, q.y + q.h / 2, q.w / 2, q.h / 2);
      const bw = Math.min(k.bw, half * k.bs); gl.uniform4f(u.uGeo, q.rad, bw, bw * k.depth, dpr);
            // How far to dim (or brighten) for the ink on top, from what's behind.
      let { hi, mid, lo } = behind(q); if (q.tint) { const ty = Y(...q.tint); hi += (ty - hi) * q.ta; mid += (ty - mid) * q.ta; lo += (ty - lo) * q.ta; }
      const s = q.s; if (q.auto) { if (s.tone === undefined) s.tone = mid > .3; else if (s.tone ? mid < .24 : mid > .36) s.tone = !s.tone; }
      const light = q.auto && s.tone, name = light ? 'light' : 'dark';
      if (q.el.getAttribute('data-glass-tone') !== name) q.el.setAttribute('data-glass-tone', name);
      const mul = light ? 1 : Math.min(1, Math.pow(k.top * .92 / Math.max(hi, .001), 1 / 2.2));
      const lift = light ? .22 : k.lift * (1 - Math.min(1, mid / .3) * .75);
      gl.uniform4f(u.uMat, k.blur, k.wide, light ? 1.05 : k.sat, k.mag);
      gl.uniform4f(u.uTone, light ? 1 : Math.max(mul, .42), lift, light ? -.52 : k.top, q.op);
      gl.uniform4f(u.uTint, ...(q.tint || [0, 0, 0]), q.tint ? q.ta : 0);
      gl.uniform4f(u.uTouch, ptr.x, ptr.y, s.touch, s.hover);
      gl.uniform3f(u.uExtra, q.bands ? 1 : 0, isSolid() && q.name !== 'thumb' ? .9 : 0, k.shadow * (mid > .25 ? 1 : .75));
      if (q.bands) bandTexture(s, q.bands);
      tex(0, from, u.uScene); tex(1, fbo.b1.tex, u.uBlur); tex(2, fbo.w1.tex, u.uWide); tex(3, q.bands ? s.btex : fbo.w1.tex, u.uBands); paint();
    };
    const draw = (list) => {
      const t = performance.now();
      if (sceneDirty) { drawScene(); sceneDirty = false; }
      const thumbs = list.some((q) => q.name === 'thumb'), copy = (from, to) => { gl.disable(gl.BLEND); const u = use('copy', to); tex(0, fbo[from].tex, u.uTex); paint(); gl.enable(gl.BLEND); };
      copy('scene', thumbs ? 'comp' : null);
      for (const q of list) if (q.name !== 'thumb') drawShape(q, fbo.scene.tex);
      if (thumbs) { copy('comp', null); for (const q of list) if (q.name === 'thumb') drawShape(q, fbo.comp.tex); }
      show.drawImage(glc, 0, 0);
      stats.frames++; stats.ms = performance.now() - t;
    };
    const frame = (now) => {
      raf = 0; if (dead || broken || !gl || gl.isContextLost()) return;
      const dt = Math.min(50, now - (lastT || now)); lastT = now; stats.polls++;
      let busy = false;
      if (size()) needDraw = true;
      if (!W) return;
      for (const l of layers) if (l.a < 1) { const p = Math.min(1, Math.max(0, (now - l.t0) / l.ms)); l.a = p * p * (3 - 2 * p); if (p >= 1) l.a = 1; busy = true; sceneDirty = true; }
      const full = layers.map((l) => l.a >= 1).lastIndexOf(true);
      if (full > 0) { for (const l of layers.splice(0, full)) if (l.tex) gl.deleteTexture(l.tex); sceneDirty = true; }
      const list = read(); let key = '';
      for (const q of list) {
        const s = q.s, press = ptr.down && (q.el === ptr.down || (q.name !== 'thumb' && q.el.tagName === 'BUTTON' && q.el.contains(ptr.down)));
        const hover = q.el.tagName === 'BUTTON' && ptr.over && q.el.contains(ptr.over);
        for (const [f, to] of [['touch', press ? 1 : 0], ['hover', hover ? 1 : 0]]) {
          if (s[f] === to) continue;
          s[f] += (to - s[f]) * (rm.matches ? 1 : 1 - Math.exp(-dt / 70)); if (Math.abs(to - s[f]) < .01) s[f] = to; else busy = true;
        }
        key += [q.name, q.x.toFixed(2), q.y.toFixed(2), q.w.toFixed(2), q.h.toFixed(2), q.rad.toFixed(1), q.op.toFixed(3), q.tint, q.ta, q.bands, q.auto, s.touch.toFixed(2), s.hover.toFixed(2), s.touch ? `${ptr.x | 0},${ptr.y | 0}` : ''].join('|') + ';';
      }
      if (key !== lastKey) { lastKey = key; needDraw = true; pollUntil = Math.max(pollUntil, now + 80); }
      if (sceneDirty || needDraw) { needDraw = false; try { draw(list); } catch (e) { console.error(e); return fail(); } }
      if (busy || now < pollUntil) raf = requestAnimationFrame(frame); else lastT = 0;
    };
    // Look at the page for the next `ms`; draws only when something really moved.
    const wake = (ms = 0) => { if (dead || broken) return; pollUntil = Math.max(pollUntil, performance.now() + ms); if (!raf) raf = requestAnimationFrame(frame); };

    // ---- plain fallback ----
    const fail = () => {
      if (broken || dead) return; broken = true; cancelAnimationFrame(raf); raf = 0;
      root.classList.add('no-lens'); root.classList.toggle('solid-glass', isSolid()); canvas.style.visibility = 'hidden';
      const l = layers[layers.length - 1]; if (l) cssLayer(l.css, 0); tintVars();
    };
    const tintVars = () => root.querySelectorAll('[data-glass-tint]').forEach((e) => { const c = hex(e.dataset.glassTint); if (c) e.style.setProperty('--lg-tint', `rgba(${c.map((v) => Math.round(v * 255)).join()},${Math.max(.35, Number(e.dataset.glassTintAmount || .5))})`); });

    // ---- events ----
    const offs = [];
    const on = (t, n, f, o) => { t.addEventListener(n, f, o); offs.push(() => t.removeEventListener(n, f, o)); };
    const secs = (s) => Math.max(0, ...String(s).split(',').map((v) => parseFloat(v) * (v.includes('ms') ? 1 : 1000) || 0));
    const moving = (e) => {
      const el = e.target; if (!(el instanceof Element) || !(el.closest('[data-glass]') || el.querySelector('[data-glass]'))) return;
      const c = getComputedStyle(el), t = e.type[0] === 't' ? secs(c.transitionDuration) + secs(c.transitionDelay) : secs(c.animationDuration) + secs(c.animationDelay);
      wake(Math.min(t, 4000) + 60);
    };
    for (const n of ['transitionrun', 'transitionstart', 'transitionend', 'transitioncancel', 'animationstart', 'animationend']) on(root, n, moving, true);
    const at = (e) => { const R = root.getBoundingClientRect(), k = R.width / (root.offsetWidth || R.width) || 1; ptr.x = (e.clientX - R.left) / k; ptr.y = (e.clientY - R.top) / k; };
    on(root, 'pointerdown', (e) => { at(e); ptr.down = e.target; wake(120); }, true);
    on(window, 'pointerup', () => { if (ptr.down) { ptr.down = null; wake(120); } }, true);
    on(window, 'pointercancel', () => { ptr.down = null; wake(120); }, true);
    on(root, 'pointermove', (e) => { if (ptr.down) { at(e); wake(60); } }, true);
    on(root, 'pointerover', (e) => { const g = (x) => x && x.closest && x.closest('button[data-glass]'); if (g(ptr.over) !== g(e.target)) wake(60); ptr.over = e.target; }, true);
    on(root, 'pointerleave', () => { ptr.over = null; wake(60); });
    on(root, 'scroll', () => wake(60), true); on(window, 'resize', () => wake(60));
    on(document, 'visibilitychange', () => { if (!document.hidden) { needDraw = true; wake(); } });
    const pref = () => { needDraw = true; root.classList.toggle('solid-glass', isSolid()); wake(); };
    for (const m of [rm, rt]) if (m.addEventListener) { m.addEventListener('change', pref); offs.push(() => m.removeEventListener('change', pref)); }
    const mo = new MutationObserver((l) => { if (broken) { if (l.some((m) => m.attributeName !== 'style')) tintVars(); return; } if (l.some((m) => m.attributeName !== 'data-glass-tone')) wake(60); });
    mo.observe(root, { subtree: true, childList: true, attributes: true, attributeFilter: ['style', 'class', 'hidden', 'data-glass', 'data-glass-tint', 'data-glass-tint-amount', 'data-glass-bands', 'data-glass-ink'] });
    const ro = window.ResizeObserver ? new ResizeObserver(() => wake(60)) : null; if (ro) ro.observe(root);
    if (document.fonts && document.fonts.ready) document.fonts.ready.then(() => wake(60));
    on(glc, 'webglcontextlost', (e) => { e.preventDefault(); clearTimeout(lostTimer); lostTimer = setTimeout(fail, 3000); });
    on(glc, 'webglcontextrestored', () => {
      clearTimeout(lostTimer); if (broken || dead) return;
      layers.forEach((l) => { l.tex = null; }); shapes.forEach((s) => { s.btex = null; });
      try { initGL(); } catch (e) { console.error(e); return fail(); }
      sceneDirty = needDraw = true; wake();
    });

    root.classList.toggle('solid-glass', isSolid());
    try {
      if (plain) throw new Error('low effects');
      const o = { alpha: false, antialias: false, depth: false, stencil: false, powerPreference: 'low-power' };
      gl = glc.getContext('webgl', o) || glc.getContext('experimental-webgl', o);
      if (!gl || !show) throw new Error('WebGL is not available'); initGL(); wake(200);
      // If frames come but none could be drawn (a graphics driver that gives up quietly), don't
      // leave the controls without a background.
      const check = (n) => { if (dead || broken) return; if (stats.frames) return; if (document.hidden) { setTimeout(check, 1500, n); return; } if (n) { wake(200); setTimeout(check, 1000, n - 1); return; } console.warn('Glass falls back to CSS: nothing was drawn'); fail(); };
      setTimeout(check, 1500, 1);
    } catch (e) { console.warn('Glass falls back to CSS:', e.message); fail(); }

    return {
      setImage(url, { fade = 900 } = {}) {
        const mine = ++seq;
        return load(url).then((src) => { if (mine === seq && !dead) push(src, true, fade, `url("${url.replace(/"/g, '%22')}")`); }, (e) => {
          console.error('Picture did not load for the glass:', e); if (mine !== seq || dead) return;
          // Unreadable by WebGL (or missing): show it as an ordinary picture instead.
          layers = [{ css: `url("${url.replace(/"/g, '%22')}")` }]; fail();
        });
      },
      setBackground(stops, { fade = 900 } = {}) {
        ++seq; const c = newCanvas(4, 256), x = c.getContext('2d'), g = x.createLinearGradient(0, 0, 0, 256);
        stops.forEach((s, i) => g.addColorStop(stops.length > 1 ? i / (stops.length - 1) : 0, s)); x.fillStyle = g; x.fillRect(0, 0, 4, 256);
        c.map = lumaMap(c); push(c, false, fade, `linear-gradient(${stops.length > 1 ? stops.join() : [stops[0], stops[0]].join()})`);
      },
      setShade({ top, bottom, color, vignette } = {}) {
        shade = { top: top === undefined ? shade.top : +top, bottom: bottom === undefined ? shade.bottom : +bottom, vignette: vignette === undefined ? shade.vignette : +vignette, color: hex(color, shade.color) };
        sceneDirty = true; wake();
      },
      // The app can pass on the Mac's Reduce Transparency setting (true/false; null: ask the web view).
      setReduceTransparency(v) { solid = v; pref(); },
      refresh() { needDraw = sceneDirty = true; wake(60); },
      destroy() {
        dead = true; cancelAnimationFrame(raf); clearTimeout(lostTimer); mo.disconnect(); if (ro) ro.disconnect(); offs.forEach((f) => f());
        root.querySelectorAll(':scope > .lg-pic').forEach((e) => e.remove()); root.classList.remove('no-lens', 'solid-glass');
        if (gl) { for (const k in fbo) { gl.deleteTexture(fbo[k].tex); gl.deleteFramebuffer(fbo[k].fb); } layers.forEach((l) => l.tex && gl.deleteTexture(l.tex)); shapes.forEach((s) => s.btex && gl.deleteTexture(s.btex)); for (const k in prog) gl.deleteProgram(prog[k].p); gl.deleteBuffer(quad); }
        layers = [];
      },
      // Switch to the plain CSS look for good (the window draws too slowly).
      fallback: fail,
      get mode() { return broken ? 'css' : 'webgl'; }, stats,
    };
  }
  window.LiquidGlass = { create };
})();
