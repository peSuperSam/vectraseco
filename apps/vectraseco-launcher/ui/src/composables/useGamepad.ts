/** Moves the focus and clicks with a gamepad (standard mapping). */

interface Options {
  /** False while the game runs: its pad input is not the launcher's. */
  active: () => boolean;
  section: (step: number) => void;
  /** B with nothing open. */
  home: () => void;
}

const REPEAT_MS = 180;
const SELECTOR = "button, input, select, textarea, summary, [tabindex='0']";

function openDialog(): Element | null {
  return document.querySelector('[aria-modal="true"]') ?? document.querySelector('[role="dialog"]');
}

function targets(): HTMLElement[] {
  // A dialog keeps the focus to itself; one that covers the window goes first.
  const root = openDialog() ?? document;
  return [...root.querySelectorAll<HTMLElement>(SELECTOR)].filter(
    (el) => !el.matches(":disabled") && el.getClientRects().length > 0,
  );
}

/** The nearest control in a direction, sideways distance counting double. `data-first` marks where to start. */
function move(dx: number, dy: number) {
  const all = targets();
  const from = document.activeElement as HTMLElement | null;
  if (!from || !all.includes(from)) {
    (all.find((el) => "first" in el.dataset) ?? all.find((el) => el.closest("main")) ?? all[0])?.focus();
    return;
  }
  const a = from.getBoundingClientRect();
  let best: HTMLElement | undefined;
  let score = Infinity;
  for (const el of all) {
    if (el === from) continue;
    const b = el.getBoundingClientRect();
    const x = b.x + b.width / 2 - (a.x + a.width / 2);
    const y = b.y + b.height / 2 - (a.y + a.height / 2);
    const along = x * dx + y * dy;
    if (along <= 4) continue;
    const here = along + 2 * Math.abs(x * dy - y * dx);
    if (here < score) {
      score = here;
      best = el;
    }
  }
  best?.focus();
  best?.scrollIntoView({ block: "nearest" });
}

/** Left and right change a list or slider in focus instead of leaving it. */
function adjust(step: number): boolean {
  const el = document.activeElement;
  if (el instanceof HTMLSelectElement) {
    const next = el.selectedIndex + step;
    if (next >= 0 && next < el.options.length) {
      el.selectedIndex = next;
      el.dispatchEvent(new Event("change", { bubbles: true }));
    }
    return true;
  }
  if (el instanceof HTMLInputElement && el.type === "range") {
    for (let i = 0; i < 5; i++) step > 0 ? el.stepUp() : el.stepDown();
    el.dispatchEvent(new Event("input", { bubbles: true }));
    return true;
  }
  return false;
}

export function startGamepad(options: Options): () => void {
  let frame = 0;
  let held = "";
  let since = 0;

  function read(): string {
    for (const pad of navigator.getGamepads()) {
      if (!pad) continue;
      const on = (i: number) => pad.buttons[i]?.pressed;
      const [x = 0, y = 0] = pad.axes;
      if (on(12) || y < -0.6) return "up";
      if (on(13) || y > 0.6) return "down";
      if (on(14) || x < -0.6) return "left";
      if (on(15) || x > 0.6) return "right";
      if (on(0)) return "a";
      if (on(1)) return "b";
      if (on(4)) return "lb";
      if (on(5)) return "rb";
    }
    return "";
  }

  function tick(now: number) {
    frame = requestAnimationFrame(tick);
    const input = options.active() ? read() : "";
    const direction = ["up", "down", "left", "right"].includes(input);
    if (input === held && !(direction && now - since > REPEAT_MS)) return;
    held = input;
    since = now;
    if (input === "up") move(0, -1);
    else if (input === "down") move(0, 1);
    else if (input === "left") adjust(-1) || move(-1, 0);
    else if (input === "right") adjust(1) || move(1, 0);
    else if (input === "a") (document.activeElement as HTMLElement | null)?.click();
    else if (input === "b") {
      // Every dialog closes with Escape.
      if (openDialog()) window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
      else options.home();
    } else if (openDialog()) return;
    else if (input === "lb") options.section(-1);
    else if (input === "rb") options.section(1);
  }

  // Only while the launcher has the focus: behind the game this ran at the
  // screen's rate for the whole session, for nothing.
  function start() {
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(tick);
  }
  function stop() {
    cancelAnimationFrame(frame);
    held = "";
  }

  window.addEventListener("focus", start);
  window.addEventListener("blur", stop);
  if (document.hasFocus()) start();
  return () => {
    window.removeEventListener("focus", start);
    window.removeEventListener("blur", stop);
    stop();
  };
}
