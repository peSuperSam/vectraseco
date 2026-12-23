<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { locale, t } from "../i18n";
import { injectLauncher } from "../composables/useLauncher";
import type { Notice } from "../composables/useNotices";
import Icon from "./Icon.vue";
import NoticeItem from "./NoticeItem.vue";

const open = defineModel<boolean>({ required: true });
const { notices, section } = injectLauncher();
const { list, unread, readAll, close } = notices;

const root = ref<HTMLElement>();
const bell = ref<HTMLButtonElement>();
const panel = ref<HTMLElement>();
/** Unread when the panel opened, or arrived since: marked while it stays open. */
const fresh = ref(new Set<string>());
const key = (notice: Notice) => `${notice.id} ${notice.at}`;

function markRead() {
  if (!unread.value) return;
  for (const notice of list.value) if (!notice.read) fresh.value.add(key(notice));
  readAll();
}
watch(open, async (shown) => {
  if (!shown) return;
  fresh.value.clear();
  markRead();
  await nextTick();
  panel.value?.focus();
});
watch(unread, () => {
  if (open.value) markRead();
});
watch(section, () => (open.value = false));

function onPointer(event: PointerEvent) {
  if (open.value && !root.value?.contains(event.target as Node)) open.value = false;
}
function onKey(event: KeyboardEvent) {
  if (event.key !== "Escape" || !open.value) return;
  open.value = false;
  bell.value?.focus();
}
onMounted(() => {
  window.addEventListener("pointerdown", onPointer);
  window.addEventListener("keydown", onKey);
});
onBeforeUnmount(() => {
  window.removeEventListener("pointerdown", onPointer);
  window.removeEventListener("keydown", onKey);
});

function when(notice: Notice) {
  return new Date(notice.at).toLocaleString(locale.value, { dateStyle: "short", timeStyle: "short" });
}
</script>

<template>
  <div ref="root" class="relative">
    <button
      ref="bell"
      class="relative grid size-8 place-items-center rounded-md hover:bg-elevated hover:text-ivory"
      :class="open ? 'bg-elevated text-ivory' : unread ? 'text-ivory' : 'text-secondary'"
      :title="t('notices.title')"
      :aria-label="unread ? t('notices.unread', { count: unread }) : t('notices.title')"
      :aria-expanded="open"
      @click="open = !open"
    >
      <Icon name="bell" :size="17" />
      <span
        v-if="unread"
        class="absolute -right-0.5 -top-0.5 grid h-4 min-w-4 place-items-center rounded-full bg-gold px-1 text-[13px] font-bold leading-none tabular-nums text-navy"
      >
        {{ unread > 9 ? "9+" : unread }}
      </span>
    </button>
    <div
      v-if="open"
      ref="panel"
      class="absolute right-0 top-10 z-20 flex max-h-[min(520px,calc(100vh-120px))] w-[380px] flex-col border border-line bg-panel shadow-xl outline-none"
      role="dialog"
      tabindex="-1"
      :aria-label="t('notices.title')"
    >
      <div class="flex h-12 shrink-0 items-center gap-2 pl-4 pr-2">
        <h2 class="font-display flex-1 text-[21px] text-ivory">{{ t("notices.title") }}</h2>
        <button v-if="list.length" class="px-2 py-1 text-[13px] font-semibold text-gold-soft hover:text-ivory" @click="close(list)">
          {{ t("notices.clear") }}
        </button>
        <button
          class="grid size-8 place-items-center text-secondary hover:text-ivory"
          :title="t('header.close')"
          :aria-label="t('header.close')"
          @click="open = false"
        >
          <Icon name="close" :size="14" />
        </button>
      </div>
      <p v-if="!list.length" class="px-4 pb-5 text-[13px] text-secondary">{{ t("notices.empty") }}</p>
      <div v-else class="min-h-0 overflow-y-auto">
        <NoticeItem
          v-for="notice in list"
          :key="key(notice)"
          :notice="notice"
          class="border-t border-line px-4 py-3"
          :class="fresh.has(key(notice)) ? 'bg-elevated' : ''"
          @close="close([notice])"
        >
          <p class="mt-1.5 text-[13px] tabular-nums text-muted">{{ when(notice) }}</p>
        </NoticeItem>
      </div>
    </div>
  </div>
</template>
