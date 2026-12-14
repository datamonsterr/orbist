const orbit = document.querySelector<HTMLElement>('#orbit')!;
const moons = [...orbit.querySelectorAll<HTMLButtonElement>('.moon')];
const panels = document.querySelectorAll<HTMLElement>('[role=tabpanel]');
const reduced = matchMedia('(prefers-reduced-motion: reduce)');
const count = moons.length;
const tilt = -20 * Math.PI / 180;
let position = 0;
let target = 0;
let selected = 0;
let frame = 0;
let lastTime = 0;
let wheelTimer = 0;

// Keep angles unwrapped so crossing the first planet never reverses direction.
function draw() {
  const scale = orbit.clientWidth / 800;
  moons.forEach((moon, i) => {
    const angle = (i - position) * 2 * Math.PI / count;
    const depth = Math.cos(angle);
    const x = 354 * Math.sin(angle);
    const y = 118 * depth;
    const dx = (x * Math.cos(tilt) - y * Math.sin(tilt)) * scale;
    const dy = (x * Math.sin(tilt) + y * Math.cos(tilt)) * scale;
    moon.style.transform = `translate(-50%, -50%) translate(${dx}px,${dy}px) scale(${.78 + depth * .22})`;
    moon.style.zIndex = depth < 0 ? '1' : '4';
    moon.style.opacity = String(.9 + .1 * depth);
  });
}

function tick(now: number) {
  const dt = Math.min(64, now - lastTime);
  lastTime = now;
  position += (target - position) * (1 - Math.exp(-dt / 84));
  if (reduced.matches || Math.abs(target - position) < .001) position = target;
  draw();
  frame = position === target ? 0 : requestAnimationFrame(tick);
}

function move(value: number) {
  target = value;
  if (!frame) {
    lastTime = performance.now();
    frame = requestAnimationFrame(tick);
  }
}

function select(value: number) {
  clearTimeout(wheelTimer);
  const next = Math.round(value);
  selected = ((next % count) + count) % count;
  moons.forEach((moon, i) => {
    moon.ariaSelected = String(i === selected);
    moon.tabIndex = i === selected ? 0 : -1;
    panels[i].hidden = i !== selected;
  });
  move(next);
  if (orbit.contains(document.activeElement)) moons[selected].focus({ preventScroll: true });
}

function choose(i: number) {
  select(i + count * Math.round((target - i) / count));
}

moons.forEach((moon, i) => {
  moon.onclick = () => choose(i);
});
document.querySelectorAll<HTMLButtonElement>('[data-step]').forEach(button => {
  button.onclick = () => select(target + Number(button.dataset.step));
});
document.querySelectorAll<HTMLButtonElement>('[data-install]').forEach(button => {
  button.onclick = () => {
    choose(1);
    panels[1].querySelector('button')!.focus({ preventScroll: true });
    panels[1].scrollIntoView({ block: 'nearest', behavior: reduced.matches ? 'instant' : 'smooth' });
  };
});
document.addEventListener('keydown', event => {
  if (event.ctrlKey || event.altKey || event.metaKey) return;
  if (event.key === 'ArrowRight') select(target + 1);
  else if (event.key === 'ArrowLeft') select(target - 1);
  else if (/^[1-5]$/.test(event.key)) choose(Number(event.key) - 1);
  else return;
  event.preventDefault();
});

let drag: { id: number; x: number; time: number; velocity: number; moved: boolean } | undefined;
orbit.addEventListener('wheel', event => {
  if (event.ctrlKey || drag) return;
  event.preventDefault();
  const delta = Math.abs(event.deltaX) > Math.abs(event.deltaY) ? event.deltaX : event.deltaY;
  const pixels = delta * [1, 32, 160][event.deltaMode];
  move(target + Math.sign(delta) * Math.min(1, Math.abs(pixels) / 144));
  clearTimeout(wheelTimer);
  wheelTimer = window.setTimeout(() => select(target), 120);
}, { passive: false });

orbit.onpointerdown = event => {
  if (!event.isPrimary || event.button !== 0) return;
  clearTimeout(wheelTimer);
  drag = { id: event.pointerId, x: event.clientX, time: event.timeStamp, velocity: 0, moved: false };
  (event.target as Element).setPointerCapture(event.pointerId);
  orbit.classList.add('dragging');
};
orbit.onpointermove = event => {
  if (!drag || drag.id !== event.pointerId) return;
  const dx = drag.x - event.clientX;
  if (!drag.moved && Math.abs(dx) < 5) return;
  drag.moved = true;
  const change = dx / (orbit.clientWidth * .32);
  drag.velocity = change / Math.max(8, event.timeStamp - drag.time);
  drag.time = event.timeStamp;
  drag.x = event.clientX;
  position += change;
  target = position;
  draw();
};
let suppressClick = false;
orbit.onpointerup = orbit.onpointercancel = (event: PointerEvent) => {
  if (drag?.id !== event.pointerId) return;
  if (drag.moved) {
    suppressClick = true;
    setTimeout(() => suppressClick = false, 0);
  }
  const coast = !reduced.matches && event.type === 'pointerup' && event.timeStamp - drag.time < 80;
  select(target + (coast ? Math.max(-.55, Math.min(.55, drag.velocity * 100)) : 0));
  drag = undefined;
  orbit.classList.remove('dragging');
};
orbit.addEventListener('click', event => {
  if (suppressClick) event.stopPropagation();
}, true);
new ResizeObserver(draw).observe(orbit);
draw();
