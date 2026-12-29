/* ForceCraft site mockup — tiny, dependency-free behaviour. */
(() => {
  const toggle = document.querySelector('.nav-toggle');
  const nav = document.getElementById('site-nav');

  if (toggle && nav) {
    toggle.addEventListener('click', () => {
      const open = nav.classList.toggle('open');
      toggle.setAttribute('aria-expanded', String(open));
    });
    nav.addEventListener('click', (event) => {
      if (event.target.closest('a')) {
        nav.classList.remove('open');
        toggle.setAttribute('aria-expanded', 'false');
      }
    });
  }

  const year = document.getElementById('year');
  if (year) year.textContent = new Date().getFullYear();

  const dialog = document.createElement('dialog');
  dialog.className = 'lightbox';
  dialog.setAttribute('aria-label', 'Screenshot preview');
  dialog.innerHTML = [
    '<button class="lightbox-close" type="button" aria-label="Close preview">×</button>',
    '<figure><img alt=""><figcaption></figcaption></figure>'
  ].join('');
  document.body.appendChild(dialog);

  const dialogImg = dialog.querySelector('img');
  const dialogCaption = dialog.querySelector('figcaption');

  document.querySelectorAll('.shot-link').forEach((link) => {
    link.addEventListener('click', (event) => {
      if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey || event.button !== 0) {
        return;
      }
      event.preventDefault();
      const source = link.querySelector('img');
      const figure = link.closest('figure');
      dialogImg.src = link.getAttribute('href');
      dialogImg.alt = source ? source.alt : '';
      dialogCaption.textContent = figure
        ? (figure.querySelector('figcaption')?.textContent || '')
        : '';
      dialog.showModal();
    });
  });

  dialog.querySelector('.lightbox-close').addEventListener('click', () => dialog.close());
  dialog.addEventListener('click', (event) => {
    if (event.target === dialog) dialog.close();
  });

  /* Qualitative status: read website/status.json without percentage bars. */
  const STATUS_URL = 'status.json';

  function applyStatus(data) {
    if (!data || !Array.isArray(data.items)) return;
    const byKey = new Map(data.items.map((item) => [item.key, item]));
    document.querySelectorAll('[data-status]').forEach((row) => {
      const item = byKey.get(row.dataset.status);
      if (!item) return;
      const state = row.querySelector('.status-top strong');
      if (state && typeof item.state === 'string') state.textContent = item.state;
      const detail = row.querySelector('[data-detail]');
      if (detail && typeof item.detail === 'string') detail.textContent = item.detail;
    });
    const updated = document.getElementById('status-updated');
    if (updated && typeof data.updated === 'string') updated.textContent = data.updated;
  }

  async function refreshStatus() {
    try {
      const response = await fetch(`${STATUS_URL}?v=${Date.now()}`, { cache: 'no-store' });
      if (!response.ok) throw new Error(`status.json: ${response.status}`);
      applyStatus(await response.json());
    } catch (_error) {
      // Keep the embedded qualitative notes; a missing file never breaks the page.
    }
  }

  if (document.querySelector('[data-status]')) refreshStatus();
  window.forcecraftStatus = { refresh: refreshStatus, apply: applyStatus };
})();
