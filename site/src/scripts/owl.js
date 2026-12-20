// Every owl on the page looks at one point: the pointer, or the row you are on in the demo.
const REACH = 14;
const EYES = [81, 185];

export function look(x, y) {
  for (const owl of document.querySelectorAll('.owl')) {
    const box = owl.getBoundingClientRect();
    if (!box.width) continue;
    const scale = box.width / 236;
    owl.querySelectorAll('.pupil').forEach((pupil, i) => {
      const dx = x - (box.left + (EYES[i] - 10) * scale);
      const dy = y - (box.top + (150 - 16) * scale);
      const far = Math.hypot(dx, dy) || 1;
      const reach = Math.min(REACH, far / scale / 6) / far;
      pupil.style.transform = `translate(${dx * reach}px, ${dy * reach}px)`;
    });
  }
}

export function mood(name) {
  for (const owl of document.querySelectorAll('.owl')) owl.dataset.mood = name;
}

let waiting = false;
addEventListener(
  'pointermove',
  (e) => {
    if (waiting) return;
    waiting = true;
    requestAnimationFrame(() => {
      waiting = false;
      look(e.clientX, e.clientY);
    });
  },
  { passive: true },
);
