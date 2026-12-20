// The headline names the port you are on. The number rolls in when it changes.
const title = document.querySelector('#who');
export const calm = matchMedia('(prefers-reduced-motion: reduce)').matches;

function set(before, value, after) {
  const number = document.createElement('span');
  number.className = 'number';
  number.textContent = value;
  title.replaceChildren(before, number, after);
  if (calm) return;
  number.animate(
    [{ transform: 'translateY(0.3em)', opacity: 0 }, { transform: 'none', opacity: 1 }],
    { duration: 220, easing: 'cubic-bezier(0.2, 0.8, 0.2, 1)' },
  );
}

export function asks(port) {
  set("Who's got port ", port, '?');
}

export function freed(ports) {
  if (ports.length === 1) set('Port ', ports[0], ' is free.');
  else set('', ports.length, ' ports are free.');
}
