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

  /* Roadmap status: read website/status.json, then refresh on a timer. */
  const STATUS_URL = 'status.json';
  const STATUS_POLL_MS = 60000;
  let statusLoading = false;

  function applyStatus(data) {
    if (!data || typeof data !== 'object' || !data.areas) return;

    document.querySelectorAll('[data-status]').forEach((row) => {
      const item = data.areas[row.dataset.status];
      if (!item || typeof item.percent !== 'number' || !Number.isFinite(item.percent)) return;

      const percent = Math.max(0, Math.min(100, Math.round(item.percent)));
      const value = row.querySelector('[data-percent]');
      if (value) value.textContent = `${percent}%`;

      const bar = row.querySelector('[role="progressbar"]');
      if (bar) {
        bar.setAttribute('aria-valuenow', String(percent));
        const fill = bar.querySelector('span');
        if (fill) fill.style.width = `${percent}%`;
      }

      const detail = row.querySelector('[data-detail]');
      if (detail && typeof item.detail === 'string' && item.detail.trim()) {
        detail.textContent = item.detail;
      }
    });

    const updated = document.getElementById('status-updated');
    if (updated && typeof data.updated === 'string' && data.updated) {
      const date = new Date(data.updated);
      updated.textContent = Number.isNaN(date.getTime())
        ? data.updated
        : date.toLocaleDateString(undefined, { dateStyle: 'medium' });
      updated.title = data.updated;
    }

    const live = document.getElementById('status-live');
    if (live) live.hidden = false;
  }

  async function refreshStatus() {
    if (statusLoading) return;
    statusLoading = true;
    try {
      const response = await fetch(`${STATUS_URL}?v=${Date.now()}`, { cache: 'no-store' });
      if (!response.ok) throw new Error(`status.json: ${response.status}`);
      applyStatus(await response.json());
    } catch (error) {
      // Keep the values embedded in the HTML. A missing or unreachable status
      // file must never break the page; the live dot stays hidden.
      const live = document.getElementById('status-live');
      if (live) live.hidden = true;
    } finally {
      statusLoading = false;
    }
  }

  if (document.querySelector('[data-status]')) {
    refreshStatus();
    window.setInterval(refreshStatus, STATUS_POLL_MS);
    document.addEventListener('visibilitychange', () => {
      if (!document.hidden) refreshStatus();
    });
  }

  // Exposed for the local preview harness and manual smoke checks.
  window.forcecraftStatus = { refresh: refreshStatus, apply: applyStatus };
})();
