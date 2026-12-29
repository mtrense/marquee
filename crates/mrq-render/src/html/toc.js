(() => {
  const nav = document.querySelector("nav.toc-sidebar");
  const entries = [];
  for (const link of nav.querySelectorAll("a")) {
    const heading = document.getElementById(decodeURIComponent(link.hash.slice(1)));
    if (heading) entries.push({ link, heading });
  }
  const OFFSET = 100;
  let current = null;
  // The entry last jumped to and the scroll position there. Near the end of the page its
  // heading cannot get to the top, so the position alone would not tell.
  let jump = null;

  // The last entry whose heading is above a line near the top of the window. Over the last
  // screenful the line moves to the bottom, so that every heading gets its turn.
  const atPosition = () => {
    const height = window.innerHeight;
    const max = document.documentElement.scrollHeight - height;
    const range = Math.min(max, height);
    const progress = range > 0 ? Math.min(Math.max(1 - (max - window.scrollY) / range, 0), 1) : 0;
    const line = OFFSET + (height - OFFSET) * progress;
    let found = null;
    for (const entry of entries) {
      // Without a box, it is in a closed <details>.
      if (!entry.heading.getClientRects().length) continue;
      if (entry.heading.getBoundingClientRect().top > line) break;
      found = entry;
    }
    return found;
  };

  const update = () => {
    if (jump && Math.abs(jump.y - window.scrollY) > 1) jump = null;
    const entry = jump ? jump.entry : atPosition();
    if (entry === current) return;
    if (current) current.link.removeAttribute("aria-current");
    current = entry;
    if (!entry) return;
    entry.link.setAttribute("aria-current", "location");
    // Not scrollIntoView, which can scroll the page, too.
    const box = nav.getBoundingClientRect();
    const link = entry.link.getBoundingClientRect();
    if (link.top < box.top || link.bottom > box.bottom) {
      nav.scrollTop += link.top - box.top - (box.height - link.height) / 2;
    }
  };

  let scheduled = false;
  const schedule = () => {
    if (scheduled) return;
    scheduled = true;
    requestAnimationFrame(() => {
      scheduled = false;
      update();
    });
  };
  const jumped = (hash) => {
    const entry = entries.find((entry) => entry.link.hash === hash);
    // Once the browser has scrolled there.
    requestAnimationFrame(() => {
      jump = entry ? { entry, y: window.scrollY } : null;
      update();
    });
  };

  nav.addEventListener("click", (event) => {
    const link = event.target.closest("a");
    if (link && !(event.ctrlKey || event.metaKey || event.shiftKey)) jumped(link.hash);
  });
  window.addEventListener("hashchange", () => jumped(location.hash));
  window.addEventListener("scroll", schedule, { passive: true });
  window.addEventListener("resize", schedule);
  // Images that load and <details> that open move the headings.
  new ResizeObserver(schedule).observe(document.querySelector("main"));
  update();
})();
