<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from "vue";
import { injectLauncher } from "../composables/useLauncher";
import NoticeItem from "./NoticeItem.vue";

const { notices } = injectLauncher();
const { toasts, hide } = notices;

const TIME = 8000;
const STEP = 250;
/** Time left on the screen, by notice and moment. */
const left = new Map<string, number>();
const hovering = ref(false);
// Play minimizes the window: a notice waits for someone to be looking.
const focused = ref(document.hasFocus());
let timer: number | undefined;

function tick() {
  for (const notice of toasts.value) {
    const key = `${notice.id} ${notice.at}`;
    const rest = (left.get(key) ?? TIME) - STEP;
    if (rest > 0) left.set(key, rest);
    else {
      left.delete(key);
      hide(notice);
    }
  }
}
function stop() {
  window.clearInterval(timer);
  timer = undefined;
}
watch(
  () => focused.value && !hovering.value && toasts.value.length > 0,
  (running) => {
    stop();
    if (running) timer = window.setInterval(tick, STEP);
  },
  { immediate: true },
);
// The pointer leaves no event behind when the last one under it goes away.
watch(() => toasts.value.length, (count) => {
  if (!count) hovering.value = false;
});

const onFocus = () => (focused.value = true);
const onBlur = () => (focused.value = false);
onMounted(() => {
  window.addEventListener("focus", onFocus);
  window.addEventListener("blur", onBlur);
});
onBeforeUnmount(() => {
  stop();
  window.removeEventListener("focus", onFocus);
  window.removeEventListener("blur", onBlur);
});
</script>

<template>
  <div
    class="pointer-events-none fixed bottom-14 right-5 z-10 w-[360px]"
    role="status"
    @mouseenter="hovering = true"
    @mouseleave="hovering = false"
  >
    <TransitionGroup name="oly-page" tag="div" class="flex flex-col-reverse gap-2">
      <NoticeItem
        v-for="notice in toasts"
        :key="`${notice.id} ${notice.at}`"
        :notice="notice"
        class="pointer-events-auto border border-line bg-elevated px-3.5 py-3 shadow-xl"
        @close="hide(notice, true)"
        @acted="hide(notice, true)"
      />
    </TransitionGroup>
  </div>
</template>
