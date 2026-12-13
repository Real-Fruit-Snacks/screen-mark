(() => {
'use strict';

const $ = selector => document.querySelector(selector);
const root = document.documentElement;
const themeButton = $('#theme');
const reduced = matchMedia('(prefers-reduced-motion: reduce)');
const scene = new Image();
const sources = {dark: 'assets/afterglow-dark-static.png', light: 'assets/afterglow-light-static.png'};

function setTheme(name) {
  root.dataset.theme = name;
  $('[name=color-scheme]').content = name;
  $('[name=theme-color]').content = name === 'light' ? '#F5F7F9' : '#050507';
  themeButton.ariaLabel = themeButton.title = name === 'light' ? 'Use dark theme' : 'Use light theme';
  scene.src = sources[name];
}
themeButton.addEventListener('click', async () => {
  const next = root.dataset.theme === 'dark' ? 'light' : 'dark';
  try {
    localStorage.setItem('rfs-theme', next);
    localStorage.setItem('color-scheme', next);
  } catch {}
  if (reduced.matches || !document.startViewTransition) return setTheme(next);
  const rect = themeButton.getBoundingClientRect();
  const x = rect.left + rect.width / 2, y = rect.top + rect.height / 2;
  const radius = Math.ceil(Math.hypot(Math.max(x, innerWidth-x), Math.max(y, innerHeight-y)));
  const transition = document.startViewTransition(() => setTheme(next));
  try {
    await transition.ready;
    root.animate({clipPath: [0,radius].map(r => `circle(${r}px at ${x}px ${y}px)`)},
      {duration: 440, easing: 'ease-out', pseudoElement: '::view-transition-new(root)'});
  } catch { /* A second click can supersede the transition. */ }
});
window.addEventListener('storage', e => {
  if (['rfs-theme','color-scheme'].includes(e.key) && ['light','dark'].includes(e.newValue)
      && root.dataset.theme !== e.newValue) setTheme(e.newValue);
});

if (/Linux/.test(navigator.platform) && !/Android/.test(navigator.userAgent)) {
  $('#primary').href = $('#linux-file').href;
  $('#primary span').textContent = 'Download for Linux';
} else if (!/^Win/.test(navigator.platform)) {
  $('#primary').href = '#install';
  $('#primary span').textContent = 'Downloads';
}
let messageTimer;
const copyIcon = $('#command svg');
$('#command').onclick = async function () {
  try {
    await navigator.clipboard.writeText($('#source code').textContent);
    this.textContent = '[ok] Copied';
  } catch {
    const range = document.createRange();
    range.selectNodeContents($('#source code'));
    getSelection().removeAllRanges();
    getSelection().addRange(range);
    this.textContent = '[i] Use Copy';
  }
  clearTimeout(messageTimer);
  messageTimer = setTimeout(() => this.replaceChildren(copyIcon, ' Copy command'), 2200);
};

// The sample uses the same 24-unit symbols, keys and presets as the desktop toolbar.
const tools = [
  ['select','V','Region','Drag a box to crop the export. Undo to restore the previous bounds.'],
  ['arrow','A','Arrow','Drag from the tail to the point you want to mark.'],
  ['rectangle','R','Rectangle','Drag across the area you want to frame.'],
  ['circle','C','Circle','Drag to fit an ellipse around a detail.'],
  ['rounded-rect','O','Rounded rectangle','Drag to draw a box with rounded corners.'],
  ['line','L','Line','Drag between any two points.'],
  ['pencil','P','Pencil','Draw a freehand stroke.'],
  ['highlight','H','Highlight','Drag to lay translucent colour over the sample.'],
  ['spotlight','F','Spotlight','Drag a box to dim everything outside it.'],
  ['text','T','Text','Choose a position, type a label, then press Enter.'],
  ['pixelate','B','Pixelate','Drag to obscure details. Use Redact to cover private information.'],
  ['step-marker','N','Step marker','Click or tap to add the next numbered step.'],
  ['eyedropper','I','Eyedropper','Pick a colour from the image for the next drawing.'],
  ['measurement','M','Measurement','Drag to measure a distance in image pixels.'],
  ['redact','X','Redact','Drag to cover an area with a solid black box.']
];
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
const say = message => { $('#hint').textContent = message; };

function select(tool) {
  active = tool;
  discard();
  for (const el of $('#palette').children) el.ariaPressed = String(el.dataset.name === tool[0]);
  $('#tool-name').textContent = `${tool[2]} · ${tool[1]}`;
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
  const li = document.createElement('li');
  li.innerHTML = `<kbd>${key}</kbd>${label}`;
  $('#shortcuts').append(li);
}
function pick(value) {
  colour = value;
  for (const el of $('#colors').children) el.ariaPressed = String(el.dataset.value === colour);
}
function swatch(label, value) {
  const button = document.createElement('button');
  button.ariaLabel = button.title = label + ' ' + value;
  button.style.setProperty('--swatch', value);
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
  paint.drawImage(scene,0,0,W,H);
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
  say(item.id === 'select' ? `[ok] Export area ${crop[2]} × ${crop[3]} px` : active[3]);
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
    say(`[ok] ${value} selected. Choose a drawing tool.`);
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
    say('Drag across the sample to make a mark.');
  }
}
function position(e) {
  const r = canvas.getBoundingClientRect();
  return {x: Math.max(0,Math.min(W-1,Math.round((e.clientX-r.left)*W/r.width))),
          y: Math.max(0,Math.min(H-1,Math.round((e.clientY-r.top)*H/r.height)))};
}
canvas.onpointerdown = e => {
  if (e.button || !e.isPrimary) return;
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
demo.addEventListener('keydown', e => {
  if (e.target === input || e.altKey || e.isComposing) return;
  const tool = tools.find(t => t[1] === e.key.toUpperCase());
  if (e.ctrlKey || e.metaKey) {
    if (e.key.toLowerCase() !== 'z') return;
    e.preventDefault();
    (e.shiftKey ? $('#redo') : $('#undo')).click();
  } else if (tool) {
    e.preventDefault();
    select(tool);
    canvas.focus({preventScroll:true});
  } else if (e.key === 'Escape') discard();
  else if (e.target === canvas && ['ArrowUp','ArrowDown','ArrowLeft','ArrowRight','Enter'].includes(e.key)) {
    e.preventDefault();
    cursor ??= {x:W/2,y:H/2};
    if (e.key === 'Enter') {
      if (!e.repeat) draft ? finish() : start(cursor);
    } else {
      const delta = e.shiftKey ? 1 : 16;
      const dx = Number(e.key === 'ArrowRight') - Number(e.key === 'ArrowLeft');
      const dy = Number(e.key === 'ArrowDown') - Number(e.key === 'ArrowUp');
      cursor = {x:Math.max(0,Math.min(W-1,cursor.x+dx*delta)), y:Math.max(0,Math.min(H-1,cursor.y+dy*delta))};
      move(cursor);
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
    say('[ok] PNG download started.');
  } catch { say('[x] Could not create a PNG. Try copying the image.'); }
};
$('#copy').onclick = async () => {
  try {
    await navigator.clipboard.write([new ClipboardItem({'image/png':png()})]);
    say('[ok] Image copied.');
  } catch { say('[!] Your browser blocked copying. Use Save PNG instead.'); }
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
  if (!ready) $('#demo-title').textContent = 'Sample image unavailable';
};
select(tools[1]);
setTheme(root.dataset.theme);
document.fonts.ready.then(rebuild);
function openLinkedDetails() {
  const target = document.getElementById(location.hash.slice(1));
  if (target?.tagName === 'DETAILS') target.open = true;
}
window.addEventListener('hashchange', openLinkedDetails);
openLinkedDetails();
})();
