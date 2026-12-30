<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from "vue";
import { t } from "../i18n";

const props = defineProps<{ applying: boolean }>();
const emit = defineEmits<{ apply: []; skip: []; cancel: [] }>();
const box = ref<HTMLElement>();
function onKey(event: KeyboardEvent) {
  if (event.key === "Escape" && !props.applying) emit("cancel");
}
onMounted(() => {
  window.addEventListener("keydown", onKey);
  box.value?.focus();
});
onBeforeUnmount(() => window.removeEventListener("keydown", onKey));
</script>

<template>
  <div class="absolute inset-0 z-20 flex items-center justify-center bg-navy/90 px-8 backdrop-blur-sm">
    <div ref="box" class="w-full max-w-md border border-line bg-panel px-6 py-5 outline-none" role="dialog" aria-modal="true" tabindex="-1" :aria-label="t('nvAsk.title')">
      <h2 class="font-display text-[28px] leading-tight text-ivory">{{ t("nvAsk.title") }}</h2>
      <p class="mt-2 text-[14px] leading-6 text-secondary">{{ t("nvAsk.body") }}</p>
      <p class="mt-2 text-[14px] leading-6 text-ivory" aria-live="polite">{{ t(applying ? "nvAsk.waiting" : "nvAsk.windows") }}</p>
      <div class="mt-5 flex justify-end gap-3">
        <button class="oly-btn" :disabled="applying" @click="emit('skip')">{{ t("nvAsk.skip") }}</button>
        <button class="oly-btn-main" :disabled="applying" @click="emit('apply')">{{ t("nvAsk.apply") }}</button>
      </div>
    </div>
  </div>
</template>
