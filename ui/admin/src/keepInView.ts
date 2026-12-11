// Bringing what a search result points at into view, on a screen whose parts
// load at their own pace (Settings, an application's settings).

/** Scroll `el` into view, and keep it there for two seconds while what is
 * above it changes size, unless the admin scrolls, clicks or types first. A
 * short element is centred; a tall one (a panel) is put at the top, so its
 * heading shows. */
export function keepInView(el: HTMLElement): void {
  const place = () =>
    el.scrollIntoView({ block: el.offsetHeight > window.innerHeight / 2 ? "start" : "center" });
  place();
  // Whatever grows above it grows its tab, and the page.
  const observer = new ResizeObserver(place);
  observer.observe(document.body);
  const tab = el.closest<HTMLElement>('[role="tabpanel"]');
  if (tab) observer.observe(tab);
  const events = ["wheel", "touchstart", "keydown", "mousedown"] as const;
  const stop = () => {
    observer.disconnect();
    window.clearTimeout(timer);
    for (const name of events) window.removeEventListener(name, stop);
  };
  const timer = window.setTimeout(stop, 2000);
  for (const name of events) window.addEventListener(name, stop, { passive: true });
}

/** Flash `el` for two seconds, so the eye finds it: a panel's own card rather
 * than the box around it, which the card's background would hide. */
export function flash(el: HTMLElement): void {
  const flashed = el.querySelector<HTMLElement>(".card") ?? el;
  flashed.classList.add("settings-field-flash");
  window.setTimeout(() => flashed.classList.remove("settings-field-flash"), 2000);
}
