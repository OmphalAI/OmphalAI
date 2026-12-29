// Smooth scrolling, and the parts of the page that come in with it. Uses GSAP (gsap.js); without it the page scrolls as usual.
// The page itself still scrolls, so what sticks to the screen, the keyboard and the scroll bar work as always.
(() => {
  if (!window.gsap || !window.ScrollTrigger || !window.ScrollToPlugin) return;
  gsap.registerPlugin(ScrollTrigger, ScrollToPlugin);
  const root = document.documentElement; root.style.scrollBehavior = 'auto'; // GSAP does it now
  const end = () => root.scrollHeight - innerHeight;
  let glide = null, goal = 0;
  const stop = () => { if (glide) { glide.kill(); glide = null; } };
  function to(y, duration, ease) {
    stop(); goal = Math.max(0, Math.min(end(), y));
    glide = gsap.to(window, { scrollTo: { y: goal, autoKill: false }, duration, ease, onComplete: () => glide = null });
  }

  // a mouse wheel moves in steps, which are joined here; touchpads are smooth already, and `calm` (from the page) leaves all as it is
  addEventListener('wheel', e => {
    if (e.defaultPrevented || e.ctrlKey || e.shiftKey || calm.matches || Math.abs(e.deltaX) > Math.abs(e.deltaY)) return;
    const d = e.deltaY * (e.deltaMode === 1 ? 34 : e.deltaMode === 2 ? innerHeight * .9 : 1);
    if (Math.abs(d) < 50) return stop();
    e.preventDefault(); to((glide ? goal : scrollY) + d, .95, 'power3.out');
  }, { passive: false });
  for (const k of ['pointerdown', 'touchstart', 'keydown']) addEventListener(k, stop, { passive: true, capture: true });

  // links within the page
  document.addEventListener('click', e => {
    const a = e.target.closest('a[href^="#"]'); if (!a || e.defaultPrevented || e.button || e.ctrlKey || e.metaKey || e.shiftKey || calm.matches) return;
    const at = document.getElementById(a.hash.slice(1)); if (!at) return;
    e.preventDefault(); history.pushState(null, '', a.hash);
    const y = a.hash === '#top' ? 0 : at.getBoundingClientRect().top + scrollY - 76;
    to(y, Math.min(1.8, .8 + Math.abs(y - scrollY) / 5000), 'power3.inOut');
    at.tabIndex = -1; at.style.outline = 'none'; at.focus({ preventScroll: true }); // the keyboard goes on from there
  });

  // each part rises into place as it enters the screen, and the title leaves as it goes. All of it is tied to the scroll
  let parts = null;
  const phone = matchMedia('(max-width: 860px)'), narrow = matchMedia('(max-width: 1000px)');
  function build() {
    if (parts) { parts.revert(); parts = null; }
    if (calm.matches) return stop();
    parts = gsap.context(() => {
      const rise = (el, trigger, late = 0, y = 56) => gsap.fromTo(el, { y, opacity: 0 }, { y: 0, opacity: 1, ease: 'power2.out',
        scrollTrigger: { trigger, start: `clamp(top ${98 - late}%)`, end: `clamp(top ${70 - late}%)`, scrub: .7 } });
      gsap.utils.toArray('.top').forEach(t => [...t.children].forEach((el, i) => rise(el, t, i * 5)));
      gsap.utils.toArray('.use').forEach(el => rise(el, el));
      gsap.utils.toArray('.cmds').forEach(row => [...row.children].forEach((el, i) => rise(el, narrow.matches ? el : row, narrow.matches ? 0 : i * 7, 80)));
      // on a phone the title stands below the stone: it only fades, and not before it reaches the top
      if (phone.matches) gsap.to('.open > div', { opacity: 0, ease: 'none', scrollTrigger: { trigger: '.open > div', start: 'top 18%', end: 'bottom 12%', scrub: .5 } });
      else gsap.to('.open > div', { y: -90, opacity: 0, ease: 'none', scrollTrigger: { trigger: '.hero', start: 'top top', end: '75% top', scrub: .5 } });
    });
  }
  for (const m of [calm, phone, narrow]) m.addEventListener('change', build);
  build();
  // the status panel and the examples change the page's height
  let tall = root.scrollHeight, soon = 0;
  new ResizeObserver(() => { if (Math.abs(root.scrollHeight - tall) < 2) return; tall = root.scrollHeight; clearTimeout(soon); soon = setTimeout(() => ScrollTrigger.refresh(), 150); }).observe(document.body);
})();
