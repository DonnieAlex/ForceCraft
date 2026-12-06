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
})();
