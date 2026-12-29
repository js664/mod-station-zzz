'use strict';

// A release can be published before its installer finishes uploading.
// The deployed links stay usable while GitHub checks for a newer complete upload.
async function refreshInstaller() {
  const repository = 'js664/mod-station-zzz';
  const base = 'https://github.com/' + repository + '/releases';
  const response = await fetch('https://api.github.com/repos/' + repository + '/releases?per_page=30', {
    credentials: 'omit', referrerPolicy: 'no-referrer', signal: AbortSignal.timeout(6000)
  });
  if (!response.ok) return;
  const releases = await response.json();
  releases.sort((a,b) => Date.parse(b.published_at) - Date.parse(a.published_at));
  for (const release of releases) {
    const tag = release.tag_name;
    if (release.draft || !release.published_at || !/^v?\d+\.\d+\.\d+[\w.+-]*$/.test(tag)) continue;
    const url = base + '/download/' + tag + '/ModStation-Setup.exe';
    const file = release.assets.find(asset => asset.browser_download_url === url &&
      asset.state === 'uploaded' && asset.size > 0);
    if (!file) continue;

    document.querySelectorAll('[data-installer]').forEach(a => a.href = url);
    document.querySelectorAll('[data-notes]').forEach(a => a.href = base + '/tag/' + tag);
    document.querySelector('.version').textContent = release.name || tag;
    document.querySelector('.size').textContent = (file.size / 1e6).toFixed(1) + ' MB';
    break;
  }
}
refreshInstaller().catch(() => { /* Keep the prebuilt links on network errors. */ });

const colors = [...document.querySelectorAll('.palette button')];
function setAccent(color) {
  if (!colors.some(button => button.dataset.color === color)) return;
  document.documentElement.dataset.color = color;
  colors.forEach(button => button.setAttribute('aria-pressed', button.dataset.color === color));
}

try { setAccent(localStorage.getItem('mod-station-accent')); } catch {}
colors.forEach(button => button.addEventListener('click', () => {
  if (button.getAttribute('aria-pressed') === 'true') return;
  setAccent(button.dataset.color);
  if (!matchMedia('(prefers-reduced-motion: reduce)').matches) {
    document.querySelector('.track').animate([
      { filter: 'brightness(1.7)', transform: 'translate(-54%, -50%)' },
      { filter: 'brightness(1)', transform: 'translate(-50%, -50%)' }
    ], { duration: 450, easing: 'cubic-bezier(.18,.75,.22,1)' });
  }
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
