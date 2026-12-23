import { computed, ref } from "vue";

export interface Notice {
  /** One per subject: a newer notice with the same id takes the older one's place. */
  id: string;
  /** What it says, translated when drawn, so a language change reaches the kept ones. */
  code: string;
  detail: string;
  at: number;
  read: boolean;
  /** Its time on the screen is over; only the bell has it now. */
  shown: boolean;
}

/** Something that is true for a while, as opposed to something that happened. */
export interface Situation {
  id: string;
  detail: string;
  /** `null` while it cannot be told yet: what is kept stays as it is. */
  on: boolean | null;
}

const STORE = "vectraseco.notices";
const LIMIT = 30;
/** Only said on the screen: nothing to look up later. */
const BRIEF = new Set(["folder_opened", "log_opened", "cache_clearing", "prewarm_started"]);

function load(): { items: Notice[]; closed: string[] } {
  try {
    const kept = JSON.parse(localStorage.getItem(STORE) ?? "{}");
    return {
      items: Array.isArray(kept.items) ? kept.items : [],
      closed: Array.isArray(kept.closed) ? kept.closed : [],
    };
  } catch {
    return { items: [], closed: [] };
  }
}

/** The notices, newest first, kept between openings of the launcher. */
export function useNotices() {
  const kept = load();
  const items = ref<Notice[]>(kept.items);
  /** Situations closed by hand, as `id:detail`; they stay away until they end. */
  let closed = kept.closed;

  const list = computed(() => items.value.filter((item) => !BRIEF.has(item.code)));
  const unread = computed(() => list.value.filter((item) => !item.read).length);
  const toasts = computed(() => items.value.filter((item) => !item.shown).slice(0, 2));

  // Written at each change: Play can close the window right after one.
  function save() {
    localStorage.setItem(STORE, JSON.stringify({ items: list.value, closed }));
  }

  function remove(id: string) {
    items.value = items.value.filter((item) => item.id !== id);
  }

  function post(code: string, detail = "", { id = code, shown = false } = {}) {
    remove(id);
    items.value = [{ id, code, detail, at: Date.now(), read: false, shown }, ...items.value].slice(0, LIMIT);
    save();
  }

  /** Off the screen; still in the bell, unless it was a brief one. */
  function hide(notice: Notice, read = false) {
    if (BRIEF.has(notice.code)) remove(notice.id);
    items.value = items.value.map((item) =>
      item.id === notice.id ? { ...item, shown: true, read: item.read || read } : item,
    );
    save();
  }

  function readAll() {
    items.value = items.value.map((item) => (BRIEF.has(item.code) ? item : { ...item, shown: true, read: true }));
    save();
  }

  let situations: Situation[] = [];
  function close(gone: Notice[]) {
    const ids = gone.map((item) => item.id);
    closed = [
      ...closed,
      ...situations.filter((item) => item.on !== false && ids.includes(item.id)).map((item) => `${item.id}:${item.detail}`),
    ];
    items.value = items.value.filter((item) => !ids.includes(item.id));
    save();
  }

  /** Raises what became true and drops what ended. */
  function track(now: Situation[]) {
    situations = now;
    for (const { id, detail, on } of now) {
      if (on === null) continue;
      const current = items.value.find((item) => item.id === id);
      if (!on) {
        closed = closed.filter((key) => !key.startsWith(`${id}:`));
        if (current) remove(id);
      } else if (current?.detail !== detail) {
        if (closed.includes(`${id}:${detail}`)) remove(id);
        else post(id, detail);
      }
    }
    save();
  }

  return { list, unread, toasts, post, hide, readAll, close, track };
}
