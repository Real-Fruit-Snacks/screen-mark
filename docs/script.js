(() => {
'use strict';

const $ = selector => document.querySelector(selector);
const root = document.documentElement;
const themeButton = $('#theme');
const reduced = matchMedia('(prefers-reduced-motion: reduce)');
const scene = new Image();

function setTheme(name) {
  root.dataset.theme = name;
  $('[name=color-scheme]').content = name;
  $('[name=theme-color]').content = name === 'light' ? '#F5F7F9' : '#050507';
  themeButton.ariaLabel = themeButton.title = name === 'light' ? 'Use dark theme' : 'Use light theme';
}
let desiredTheme = root.dataset.theme;
let changingTheme = false;

async function renderTheme() {
  if (changingTheme) return;
  changingTheme = true;
  try {
    // Keep a single reveal in flight. Rapid input only changes the destination.
    while (desiredTheme !== root.dataset.theme) {
      const next = desiredTheme;
      if (reduced.matches || !document.startViewTransition || document.hidden) {
        setTheme(next);
        break;
      }
      const rect = themeButton.getBoundingClientRect();
      const x = rect.left + rect.width / 2, y = rect.top + rect.height / 2;
      const radius = Math.ceil(Math.hypot(Math.max(x, innerWidth-x), Math.max(y, innerHeight-y)));
      const transition = document.startViewTransition(() => setTheme(next));
      try {
        await transition.ready;
        root.animate({clipPath: [0,radius].map(r => 'circle(' + r + 'px at ' + x + 'px ' + y + 'px)')},
          {duration: 440, easing: 'ease-out', pseudoElement: '::view-transition-new(root)'});
      } catch { /* A hidden page can skip the reveal. */ }
      await transition.finished;
    }
  } catch {
    setTheme(desiredTheme);
  } finally {
    changingTheme = false;
  }
}
themeButton.addEventListener('click', () => {
  desiredTheme = desiredTheme === 'dark' ? 'light' : 'dark';
  try {
    localStorage.setItem('rfs-theme', desiredTheme);
    localStorage.setItem('color-scheme', desiredTheme);
  } catch {}
  renderTheme();
});
window.addEventListener('storage', e => {
  if (['rfs-theme','color-scheme'].includes(e.key) && ['light','dark'].includes(e.newValue)) {
    desiredTheme = e.newValue;
    if (!changingTheme) setTheme(desiredTheme);
  }
});

if (/Linux/.test(navigator.platform) && !/Android/.test(navigator.userAgent)) {
  $('#primary').href = $('#linux-file').href;
  $('#primary span').textContent = 'Download for Linux';
} else if (!/^Win/.test(navigator.platform)) {
  $('#primary').href = '#install';
  $('#primary span').textContent = 'Downloads';
}
let messageTimer;
const commandLabel = RFS.reserveLabel($('#command span'), '[ok] Copied', '[i] Use Copy');
$('#command').onclick = async function () {
  try {
    await navigator.clipboard.writeText($('#source code').textContent);
    commandLabel.textContent = '[ok] Copied';
  } catch {
    const range = document.createRange();
    range.selectNodeContents($('#source code'));
    getSelection().removeAllRanges();
    getSelection().addRange(range);
    commandLabel.textContent = '[i] Use Copy';
  }
  clearTimeout(messageTimer);
  messageTimer = setTimeout(() => { commandLabel.textContent = 'Copy command'; }, 2200);
};

// The sample uses the same 24-unit symbols, keys and presets as the desktop toolbar.
const tools = Array.from(document.querySelectorAll('#shortcuts li'), entry => [
  entry.dataset.tool, entry.querySelector('kbd').textContent,
  entry.querySelector('span').textContent, entry.dataset.hint
]);
const presets = {Red:'#ff5c6c',Blue:'#74b8e8',Green:'#3ddc97',Yellow:'#ffc247',Violet:'#b78cff'};
const demo = $('#demo'), canvas = $('canvas'), input = $('#text');
const {width: W, height: H} = canvas;
const ctx = canvas.getContext('2d');
const layer = document.createElement('canvas');
layer.width = W;
layer.height = H;
const paint = layer.getContext('2d', {willReadFrequently: true});
const marks = [], future = [];
let active, colour, draft, pointer, cursor, crop, ready = false;
// Measure every tool and status at the available width before the first selection.
const toolTitle = ([, key, label]) => `${label} · ${key}`;
const nameLabel = RFS.reserveLabel($('#tool-name'), ...tools.map(toolTitle));
const feedback = {
  drag: 'Drag across the sample to make a mark.',
  save: '[ok] PNG download started.',
  saveFailed: '[x] Could not create a PNG. Try copying the image.',
  copied: '[ok] Image copied.',
  blocked: '[!] Your browser blocked copying. Use Save PNG instead.'
};
const areaLabel = (width, height) => `[ok] Export area ${width} × ${height} px`;
const colourLabel = value => `[ok] ${value} selected. Choose a drawing tool.`;
const hintLabel = RFS.reserveLabel($('#hint'), ...tools.map(tool => tool[3]),
  ...Object.values(feedback), areaLabel(W, H), colourLabel('#ffffff'));
const say = message => { hintLabel.textContent = message; };

function select(tool) {
  active = tool;
  discard();
  for (const el of $('#palette').children) el.ariaPressed = String(el.dataset.name === tool[0]);
  nameLabel.textContent = toolTitle(tool);
  say(tool[3]);
}
for (const tool of tools) {
  const [id, key, label] = tool;
  const button = document.createElement('button');
  button.ariaLabel = button.title = `${label} (${key})`;
  button.dataset.name = id;
  button.innerHTML = `<svg class="icon" aria-hidden="true"><use href="assets/tools.svg#i-${id}"/></svg>`;
  button.onclick = () => select(tool);
  $('#palette').append(button);
}
function pick(value) {
  colour = value;
  for (const el of $('#colors').children) el.ariaPressed = String(el.dataset.value === colour);
}
function swatch(label, value) {
  const button = document.createElement('button');
  button.ariaLabel = button.title = label + ' ' + value;
  button.style.setProperty('--swatch', value);
  // The eyedropper can add any sRGB colour, including black.
  const [r,g,b] = value.slice(1).match(/../g).map(pair => {
    const channel = parseInt(pair,16) / 255;
    return channel <= .04045 ? channel / 12.92 : ((channel + .055) / 1.055) ** 2.4;
  });
  const luminance = .2126*r + .7152*g + .0722*b;
  button.style.setProperty('--tick', luminance > .179 ? '#000' : '#fff');
  button.dataset.value = value;
  button.onclick = () => pick(value);
  $('#colors').append(button);
}
for (const [label, value] of Object.entries(presets)) swatch(label, value);
pick(presets.Red);

function bounds({a,b}) {
  return [Math.min(a.x,b.x), Math.min(a.y,b.y), Math.abs(b.x-a.x), Math.abs(b.y-a.y)];
}
function path(c, points) {
  c.beginPath();
  for (const pt of points) c.lineTo(pt.x,pt.y);
  c.stroke();
}
function mark(c, item) {
  const {id, a, b, ink} = item;
  const [x,y,w,h] = bounds(item);
  const distance = Math.hypot(w,h);
  c.save();
  c.strokeStyle = c.fillStyle = ink;
  c.lineWidth = 6;
  c.lineJoin = 'round';
  c.font = 'bold 32px "Albert Sans", sans-serif';
  c.textBaseline = 'middle';
  switch (id) {
    case 'arrow':
    case 'line':
    case 'measurement':
      c.translate(a.x,a.y);
      c.rotate(Math.atan2(b.y-a.y,b.x-a.x));
      c.fillRect(0,-3,distance,6);
      if (id === 'arrow') {
        const head = Math.min(distance * .45, 30);
        path(c,[{x:distance-head,y:-head*.75},{x:distance,y:0},{x:distance-head,y:head*.75}]);
      } else if (id === 'measurement') {
        c.fillRect(0,-14,5,28);
        c.fillRect(distance-5,-14,5,28);
        c.resetTransform();
        const tx = Math.max(90,Math.min(W-90,x+w/2)), ty = Math.max(28,Math.min(H-28,y+h/2));
        c.fillStyle = '#050507';
        c.fillRect(tx-86,ty-25,172,50);
        c.fillStyle = '#fff';
        c.textAlign = 'center';
        c.fillText(Math.round(distance)+' px',tx,ty);
      }
      break;
    case 'pencil': c.lineCap = 'round'; path(c,item.points); break;
    case 'circle':
      c.beginPath();
      c.ellipse(x+w/2,y+h/2,w/2,h/2,0,0,2*Math.PI);
      c.stroke();
      break;
    case 'rectangle': c.strokeRect(x,y,w,h); break;
    case 'rounded-rect':
      c.beginPath();
      c.roundRect(x,y,w,h,18);
      c.stroke();
      break;
    case 'highlight': c.globalAlpha = .5; c.fillRect(x,y,w,h); break;
    case 'spotlight':
      c.fillStyle = '#000a';
      c.beginPath();
      c.rect(0,0,W,H);
      c.rect(x,y,w,h);
      c.fill('evenodd');
      break;
    case 'redact': c.fillStyle = '#000'; c.fillRect(x,y,w,h); break;
    case 'pixelate': {
      if (!w || !h) break;
      const mini = document.createElement('canvas');
      mini.width = Math.max(1, Math.ceil(w/18));
      mini.height = Math.max(1, Math.ceil(h/18));
      mini.getContext('2d').drawImage(c.canvas,x,y,w,h,0,0,mini.width,mini.height);
      c.imageSmoothingEnabled = false;
      c.drawImage(mini,x,y,w,h);
      break;
    }
    case 'step-marker': {
      c.beginPath();
      c.arc(a.x,a.y,28,0,2*Math.PI);
      c.fill();
      const [r,g,b] = ink.slice(1).match(/../g).map(pair => parseInt(pair,16));
      c.fillStyle = r*.299+g*.587+b*.114 > 140 ? '#050507' : '#fff';
      c.textAlign = 'center';
      c.fillText(item.number,a.x,a.y,46);
      break;
    }
    case 'text': {
      c.lineWidth = 4;
      c.strokeStyle = '#050507cc';
      const textX = Math.max(4,Math.min(a.x,W-c.measureText(item.text).width-5));
      const textY = Math.max(20,Math.min(a.y,H-20));
      c.strokeText(item.text,textX,textY,W-10);
      c.fillText(item.text,textX,textY,W-10);
      break;
    }
  }
  c.restore();
}

// Render pending marks and guides separately. Exports contain committed pixels only.
function render() {
  if (!ready) return;
  ctx.drawImage(layer,0,0);
  if (draft && draft.id !== 'select') mark(ctx,draft);
  const box = draft?.id === 'select' ? bounds(draft) : crop;
  if (box) {
    ctx.fillStyle = '#0009';
    ctx.beginPath();
    ctx.rect(0,0,W,H);
    ctx.rect(...box);
    ctx.fill('evenodd');
    ctx.strokeStyle = '#ff9254';
    ctx.lineWidth = 3;
    ctx.strokeRect(...box);
  }
  if (cursor) {
    for (const [ink,width] of [['black',6],['white',3]]) {
      ctx.strokeStyle = ink;
      ctx.lineWidth = width;
      path(ctx,[{x:cursor.x-16,y:cursor.y},{x:cursor.x+16,y:cursor.y}]);
      path(ctx,[{x:cursor.x,y:cursor.y-16},{x:cursor.x,y:cursor.y+16}]);
    }
  }
}
function rebuild() {
  if (!ready || !scene.complete || !scene.naturalWidth) return;
  // Crop the 16:9 artwork to the 2:1 sample without stretching it.
  const h = scene.naturalWidth * H / W;
  paint.drawImage(scene,0,(scene.naturalHeight-h)/2,scene.naturalWidth,h,0,0,W,H);
  crop = null;
  for (const item of marks) {
    if (item.id === 'select') crop = bounds(item);
    else mark(paint,item);
  }
  $('#undo').disabled = !marks.length;
  $('#redo').disabled = !future.length;
  render();
}
function discard() {
  pointer = draft = cursor = null;
  input.hidden = true;
  render();
}
function commit(item) {
  if (!item) return;
  marks.push(item);
  future.length = 0;
  draft = null;
  rebuild();
  say(item.id === 'select' ? areaLabel(crop[2], crop[3]) : active[3]);
}
function change(from,to) {
  discard();
  if (!from.length) return;
  to.push(from.pop());
  rebuild();
  say(active[3]);
}
$('#undo').onclick = () => change(marks,future);
$('#redo').onclick = () => change(future,marks);

function start(pt) {
  const id = active[0];
  const item = {id,a:pt,b:pt,ink:colour};
  if (id === 'eyedropper') {
    const rgb = paint.getImageData(pt.x,pt.y,1,1).data.slice(0,3);
    const value = '#' + Array.from(rgb, v => v.toString(16).padStart(2,'0')).join('');
    $('#colors button:nth-child(6)')?.remove();
    if (!Object.values(presets).includes(value)) swatch('Sampled',value);
    pick(value);
    say(colourLabel(value));
  } else if (id === 'step-marker') {
    item.number = 1 + marks.filter(m => m.id === id).length;
    commit(item);
  } else if (id === 'text') {
    input.value = '';
    input.hidden = false;
    input.style.left = Math.min(pt.x/W*canvas.clientWidth,canvas.clientWidth-input.offsetWidth-4)+'px';
    input.style.top = Math.min(pt.y/H*canvas.clientHeight,canvas.clientHeight-input.offsetHeight-4)+'px';
    input.onblur = () => {
      input.hidden = true;
      if (input.value.trim()) commit({...item,text: input.value.trim()});
    };
    input.focus();
  } else {
    if (id === 'pencil') item.points = [pt];
    draft = item;
    render();
  }
}
input.onkeydown = e => {
  if (e.isComposing) return;
  if (e.key === 'Escape') input.value = '';
  if (e.key === 'Escape' || e.key === 'Enter') {
    e.preventDefault();
    canvas.focus({preventScroll:true});
  }
};
function move(pt) {
  if (draft) {
    draft.b = pt;
    draft.points?.push(pt);
  }
  render();
}
function finish() {
  if (!draft) return;
  const [,,w,h] = bounds(draft);
  const valid = draft.id === 'pencil' ? draft.points.length > 1 :
    ['arrow','measurement','line'].includes(draft.id) ? w+h > 3 : w>2 && h>2;
  if (valid) commit(draft);
  else {
    discard();
    say(feedback.drag);
  }
}
// A crop uses pixel boundaries, including the far edge. A sampled pixel
// must be inside the image. Share the limits across pointer and keyboard.
function point(x, y) {
  const inset = active[0] === 'select' ? 0 : 1;
  return {x: Math.max(0,Math.min(W-inset,x)), y: Math.max(0,Math.min(H-inset,y))};
}
function position(e) {
  const r = canvas.getBoundingClientRect();
  return point(Math.round((e.clientX-r.left)*W/r.width),Math.round((e.clientY-r.top)*H/r.height));
}
canvas.onpointerdown = e => {
  if (e.button || !e.isPrimary) return;
  // We set focus ourselves. A compatibility mousedown would return it to
  // the canvas and close the text field as soon as it opens.
  e.preventDefault();
  canvas.focus({preventScroll:true});
  discard();
  canvas.setPointerCapture(e.pointerId);
  pointer = e.pointerId;
  start(position(e));
};
canvas.onpointermove = e => { if (e.pointerId === pointer && draft) move(position(e)); };
canvas.onpointerup = e => {
  if (e.pointerId !== pointer) return;
  pointer = null;
  if (draft) move(position(e));
  finish();
};
canvas.onpointercancel = discard;
canvas.onblur = () => {
  cursor = null;
  if (pointer === null) draft = null;
  render();
};
function revealCursor() {
  if (!cursor) return;
  const area = canvas.closest('.rfs-scroll-region');
  const bounds = area.getBoundingClientRect(), image = canvas.getBoundingClientRect();
  const y = image.top + image.height * cursor.y / H;
  const margin = Math.min(28, bounds.height / 4);
  const visible = Math.min(bounds.bottom-margin, Math.max(bounds.top+margin, y));
  if (y !== visible) area.scrollBy({top:y-visible, behavior:'instant'});
}
demo.addEventListener('keydown', e => {
  if (e.target === input || e.altKey || e.isComposing) return;
  const tool = tools.find(t => t[1] === e.key.toUpperCase());
  if (e.ctrlKey || e.metaKey) {
    if (e.key.toLowerCase() !== 'z') return;
    e.preventDefault();
    (e.shiftKey ? $('#redo') : $('#undo')).click();
  } else if (tool) {
    e.preventDefault();
    if (e.repeat) return;
    select(tool);
    canvas.focus({preventScroll:true});
    cursor = {x:W/2,y:H/2};
    render();
    revealCursor();
  } else if (e.key === 'Escape') discard();
  else if (e.target === canvas && ['ArrowUp','ArrowDown','ArrowLeft','ArrowRight','Enter'].includes(e.key)) {
    e.preventDefault();
    cursor ??= {x:W/2,y:H/2};
    revealCursor();
    if (e.key === 'Enter') {
      if (!e.repeat) draft ? finish() : start(cursor);
    } else {
      const delta = e.shiftKey ? 1 : 16;
      const dx = Number(e.key === 'ArrowRight') - Number(e.key === 'ArrowLeft');
      const dy = Number(e.key === 'ArrowDown') - Number(e.key === 'ArrowUp');
      cursor = point(cursor.x+dx*delta,cursor.y+dy*delta);
      move(cursor);
      revealCursor();
    }
  }
});
function png() {
  const [x,y,w,h] = crop || [0,0,W,H];
  const result = document.createElement('canvas');
  result.width = w;
  result.height = h;
  result.getContext('2d').drawImage(layer,x,y,w,h,0,0,w,h);
  return new Promise((resolve,reject) => result.toBlob(blob => blob ? resolve(blob) : reject(),'image/png'));
}
$('#save').onclick = async () => {
  try {
    const link = document.createElement('a');
    link.download = 'screen-mark-sample.png';
    link.href = URL.createObjectURL(await png());
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href),30000);
    say(feedback.save);
  } catch { say(feedback.saveFailed); }
};
$('#copy').onclick = async () => {
  try {
    await navigator.clipboard.write([new ClipboardItem({'image/png':png()})]);
    say(feedback.copied);
  } catch { say(feedback.blocked); }
};
scene.onload = () => {
  const initial = !ready;
  ready = true;
  rebuild();
  demo.hidden = false;
  if (initial && location.hash) {
    document.getElementById(location.hash.slice(1))?.scrollIntoView({behavior:'instant'});
  }
};
scene.onerror = () => {
  $('#demo-note').textContent = '[!] The sample image could not load. You can still use the shortcut guide and download the app.';
};
select(tools[1]);
setTheme(root.dataset.theme);
// Match the opening scene once. Theme changes must never alter a drawing,
// sampled colour, undo history or exported PNG.
scene.src = root.dataset.theme === 'light' ? 'assets/alpine-day.webp' : 'assets/afterglow.webp?v=3.3.2';
document.fonts.ready.then(rebuild);
function openLinkedDetails() {
  const target = document.getElementById(location.hash.slice(1));
  if (target?.tagName === 'DETAILS') target.open = true;
}
window.addEventListener('hashchange', openLinkedDetails);
openLinkedDetails();
})();
