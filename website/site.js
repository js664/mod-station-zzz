'use strict';

const colors = [...document.querySelectorAll('.palette button')];
function setAccent(color) {
  if (!colors.some(button => button.dataset.color === color)) return;
  document.documentElement.dataset.color = color;
  colors.forEach(button => button.setAttribute('aria-pressed', button.dataset.color === color));
}

try { setAccent(localStorage.getItem('mod-station-accent')); } catch {}
colors.forEach(button => button.addEventListener('click', () => {
  setAccent(button.dataset.color);
  try { localStorage.setItem('mod-station-accent', button.dataset.color); } catch {}
}));

document.querySelectorAll('[data-open]').forEach(button => {
  const panel = document.getElementById(button.dataset.open);
  button.addEventListener('click', () => {
    panel.showModal();
    panel.scrollTop = 0;
  });
  panel.querySelector('.close').addEventListener('click', () => panel.close());
  panel.addEventListener('click', event => {
    if (event.target !== panel) return;
    const rect = panel.getBoundingClientRect();
    if (event.clientX < rect.left || event.clientX > rect.right ||
        event.clientY < rect.top || event.clientY > rect.bottom) panel.close();
  });
  panel.addEventListener('close', () => button.focus({preventScroll:true}));
});

document.getElementById('download').addEventListener('click', () => {
  const hint = document.querySelector('.next');
  hint.innerHTML = 'Once downloaded, run <strong>ModStation-Setup.exe</strong> and confirm your ZZMI folder.';
});

const copy = document.getElementById('copy');
const label = copy.querySelector('span');
let reset;
copy.addEventListener('click', async () => {
  const path = copy.querySelector('code');
  try {
    await navigator.clipboard.writeText(path.textContent);
    label.textContent = 'Copied';
  } catch {
    const range = document.createRange();
    range.selectNodeContents(path);
    const selection = window.getSelection();
    selection.removeAllRanges();
    selection.addRange(range);
    label.textContent = 'Ctrl+C';
  }
  clearTimeout(reset);
  reset = setTimeout(() => { label.textContent = 'Copy'; }, 2400);
});
