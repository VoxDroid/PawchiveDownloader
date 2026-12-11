// Pawchive Downloader's website: menu, language suggestion, look switcher,
// live demo, film chapters and the guide's search. No libraries.
(() => {
  const BANNERS = {"en":{"dir":"","name":"English","tag":"en","text":"This page is also in {lang}.","switch":"Switch","dismiss":"No thanks"},"ja":{"dir":"ja","name":"日本語","tag":"ja","text":"このページには{lang}版もあります。","switch":"切り替える","dismiss":"このままにする"},"ko":{"dir":"ko","name":"한국어","tag":"ko","text":"이 페이지는 {lang} 버전도 있습니다.","switch":"바꾸기","dismiss":"괜찮습니다"},"zh-cn":{"dir":"zh-cn","name":"简体中文","tag":"zh-CN","text":"本页面也有{lang}版本。","switch":"切换","dismiss":"不用了"},"es":{"dir":"es","name":"Español","tag":"es","text":"Esta página también está en {lang}.","switch":"Cambiar","dismiss":"No, gracias"},"pt-br":{"dir":"pt-br","name":"Português (Brasil)","tag":"pt-BR","text":"Esta página também está em {lang}.","switch":"Trocar","dismiss":"Não, obrigado"},"ru":{"dir":"ru","name":"Русский","tag":"ru","text":"Эта страница есть и на языке: {lang}.","switch":"Перейти","dismiss":"Нет, спасибо"},"de":{"dir":"de","name":"Deutsch","tag":"de","text":"Diese Seite gibt es auch auf {lang}.","switch":"Wechseln","dismiss":"Nein, danke"},"fr":{"dir":"fr","name":"Français","tag":"fr","text":"Cette page existe aussi en {lang}.","switch":"Changer","dismiss":"Non merci"}};
  const LOOKS = ["sticker","ink","sketchbook","riso","blueprint","neon"];
  const root = document.documentElement;
  const store = {
    get: (k) => {
      try {
        return localStorage.getItem(k);
      } catch {
        return null;
      }
    },
    set: (k, v) => {
      try {
        localStorage.setItem(k, v);
      } catch {
        /* private mode */
      }
    },
  };
  const siteRoot = new URL(
    document.querySelector('link[rel="stylesheet"]').getAttribute('href'),
    location.href,
  ).href.replace(/assets\/site\.css.*$/, '');

  // ---------------------------------------------------------------- menu

  const menuBtn = document.querySelector('.menu-btn');
  const nav = document.getElementById('nav');
  if (menuBtn && nav) {
    const label = menuBtn.querySelector('.label');
    const setOpen = (open) => {
      nav.classList.toggle('open', open);
      menuBtn.setAttribute('aria-expanded', String(open));
      label.textContent = open ? menuBtn.dataset.close : menuBtn.dataset.open;
    };
    menuBtn.addEventListener('click', () => setOpen(!nav.classList.contains('open')));
    nav.addEventListener('click', (e) => {
      if (e.target.closest('ul a')) setOpen(false);
    });
    document.addEventListener('keydown', (e) => {
      if (e.key === 'Escape' && nav.classList.contains('open')) {
        setOpen(false);
        menuBtn.focus();
      }
    });
  }
  document.addEventListener('click', (e) => {
    for (const d of document.querySelectorAll('details.langs[open]'))
      if (!d.contains(e.target)) d.open = false;
  });

  // ---------------------------------------------------------------- language

  // Suggest the visitor's own language once, never redirect.
  const banner = document.querySelector('.lang-banner');
  const pageTag = root.lang.toLowerCase();
  if (banner && !store.get('pd-lang-choice')) {
    let pick = null;
    for (const raw of navigator.languages || [navigator.language]) {
      const tag = String(raw).toLowerCase();
      const base = tag.split('-')[0];
      if (tag === pageTag || base === pageTag) break;
      if (BANNERS[tag]) pick = BANNERS[tag];
      else if (base === 'zh' && !/tw|hk|mo|hant/.test(tag)) pick = BANNERS['zh-cn'];
      else if (base === 'pt') pick = BANNERS['pt-br'];
      else if (BANNERS[base]) pick = BANNERS[base];
      if (pick) break;
    }
    if (pick) {
      const here = location.pathname;
      const local = Object.values(BANNERS)
        .map((b) => b.dir)
        .filter(Boolean);
      const rel = here
        .slice(new URL(siteRoot).pathname.length)
        .replace(new RegExp(`^(${local.join('|')})/`), '');
      const target = `${siteRoot}${pick.dir ? `${pick.dir}/` : ''}${rel}`;
      banner.lang = pick.tag;
      const text = document.createElement('span');
      text.textContent = pick.text.replace('{lang}', pick.name);
      const go = document.createElement('a');
      go.href = target;
      go.hreflang = pick.tag;
      go.textContent = pick.switch;
      const no = document.createElement('button');
      no.type = 'button';
      no.textContent = pick.dismiss;
      go.addEventListener('click', () => store.set('pd-lang-choice', pick.tag));
      no.addEventListener('click', () => {
        store.set('pd-lang-choice', pageTag);
        banner.hidden = true;
      });
      banner.append(text, go, no);
      banner.hidden = false;
    }
  }
  for (const a of document.querySelectorAll('a[hreflang]')) {
    a.addEventListener('click', () => store.set('pd-lang-choice', a.hreflang.toLowerCase()));
  }

  // ---------------------------------------------------------------- looks

  const iconSets = {};
  async function redraw(look) {
    if (!iconSets[look]) {
      const res = await fetch(`${siteRoot}assets/icons/${look}.json`);
      iconSets[look] = await res.json();
    }
    const set = iconSets[look];
    for (const el of document.querySelectorAll('[data-icon]')) {
      const svg = set[el.dataset.icon];
      if (svg) el.innerHTML = svg;
    }
  }
  function wear(look, save) {
    if (!LOOKS.includes(look)) look = 'sticker';
    root.dataset.look = look;
    for (const b of document.querySelectorAll('[data-wear]')) {
      const on = b.dataset.wear === look;
      if (b.classList.contains('linklike')) b.hidden = look === 'sticker';
      else b.setAttribute('aria-pressed', String(on));
    }
    for (const card of document.querySelectorAll('[data-look-card]')) {
      card.toggleAttribute('data-current', card.dataset.lookCard === look);
    }
    for (const cat of document.querySelectorAll('[data-mascot]')) {
      const src = document.querySelector(`[data-look-card="${look}"] .mascot`);
      if (src) cat.innerHTML = src.outerHTML;
    }
    const frame = document.querySelector('.demo-frame iframe');
    if (frame) {
      const u = new URL(frame.src);
      if (u.searchParams.get('look') !== look) {
        u.searchParams.set('look', look);
        frame.src = u.href;
      }
    }
    redraw(look).catch(() => {});
    if (save) store.set('pd-look', look);
  }
  for (const b of document.querySelectorAll('[data-wear]')) {
    b.addEventListener('click', () => wear(b.dataset.wear, true));
  }
  const saved = store.get('pd-look');
  if (saved && saved !== 'sticker') wear(saved, false);
  else wear('sticker', false);

  // ---------------------------------------------------------------- demo

  const frameBox = document.querySelector('.demo-frame');
  if (frameBox) {
    frameBox.querySelector('[data-start]').addEventListener('click', () => {
      const phone = matchMedia('(max-width: 620px)').matches;
      const url = new URL(phone ? frameBox.dataset.phone : frameBox.dataset.demo, location.href);
      url.searchParams.set('look', root.dataset.look || 'sticker');
      const iframe = document.createElement('iframe');
      iframe.title = frameBox.dataset.title;
      iframe.src = url.href;
      iframe.setAttribute('allow', 'fullscreen');
      const loading = frameBox.querySelector('.loading');
      loading.hidden = false;
      iframe.addEventListener('load', () => {
        loading.hidden = true;
        frameBox.querySelector('img')?.remove();
      });
      frameBox.querySelector('[data-start]').remove();
      frameBox.classList.add('started');
      frameBox.append(iframe);
      iframe.focus();
    });
  }

  // ---------------------------------------------------------------- film

  const video = document.querySelector('video[data-film]');
  if (video) {
    const buttons = [...document.querySelectorAll('.chapters button')];
    for (const b of buttons) {
      b.addEventListener('click', () => {
        video.currentTime = Number(b.dataset.t);
        video.play().catch(() => {});
        video.scrollIntoView({ block: 'center', behavior: 'smooth' });
      });
    }
    video.addEventListener('timeupdate', () => {
      let current = null;
      for (const b of buttons) if (video.currentTime >= Number(b.dataset.t) - 0.25) current = b;
      for (const b of buttons) b.setAttribute('aria-current', String(b === current));
    });
    // Captions follow the page's language.
    for (const tr of video.textTracks)
      tr.mode = tr.language.toLowerCase() === root.lang.toLowerCase() ? 'showing' : 'disabled';
  }

  // ---------------------------------------------------------------- guide

  const search = document.querySelector('[data-guide-search]');
  if (search) {
    const topics = [...document.querySelectorAll('.topic[data-search]')];
    const empty = document.querySelector('[data-guide-empty]');
    const groups = [...document.querySelectorAll('.tgroup')];
    search.addEventListener('input', () => {
      const q = search.value.trim().toLowerCase();
      let shown = 0;
      for (const t of topics) {
        const hit = !q || t.dataset.search.includes(q);
        t.hidden = !hit;
        if (hit) shown++;
      }
      for (const g of groups) g.hidden = ![...g.querySelectorAll('.topic')].some((t) => !t.hidden);
      empty.hidden = shown > 0;
    });
    const links = new Map(
      [...document.querySelectorAll('.toc a')].map((a) => [a.hash.slice(1), a]),
    );
    const spy = new IntersectionObserver(
      (entries) => {
        for (const e of entries) {
          if (!e.isIntersecting) continue;
          for (const a of links.values()) a.classList.remove('here');
          links.get(e.target.id)?.classList.add('here');
        }
      },
      { rootMargin: '-30% 0px -60% 0px' },
    );
    for (const t of topics) spy.observe(t);
  }

  // ---------------------------------------------------------------- reveal

  if (!matchMedia('(prefers-reduced-motion: reduce)').matches && 'IntersectionObserver' in window) {
    const targets = document.querySelectorAll(
      '.sheet > li, .path > li, .fgroup, .tags > li, .look-grid > li, .phones > li, .three > *',
    );
    const io = new IntersectionObserver(
      (entries) => {
        for (const e of entries) {
          if (e.isIntersecting) {
            e.target.classList.add('in');
            io.unobserve(e.target);
          }
        }
      },
      { rootMargin: '0px 0px -8% 0px' },
    );
    for (const t of targets) {
      const r = t.getBoundingClientRect();
      if (r.top > innerHeight) {
        t.classList.add('reveal');
        io.observe(t);
      }
    }
  }
})();
