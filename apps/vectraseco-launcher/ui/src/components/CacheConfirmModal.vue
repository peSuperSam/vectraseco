<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from "vue";
import { t } from "../i18n";
import { formatBytes } from "../types";

defineProps<{ bytes: number }>();
const emit = defineEmits<{ confirm: []; cancel: [] }>();
const box = ref<HTMLElement>();
function onKey(event: KeyboardEvent) {
  if (event.key === "Escape") emit("cancel");
}
onMounted(() => {
  window.addEventListener("keydown", onKey);
  box.value?.focus();
});
onBeforeUnmount(() => window.removeEventListener("keydown", onKey));
</script>

<template>
  <div class="absolute inset-0 z-20 flex items-center justify-center bg-navy/90 px-8 backdrop-blur-sm">
    <div ref="box" class="w-full max-w-md border border-line bg-panel px-6 py-5 outline-none" role="dialog" aria-modal="true" tabindex="-1" :aria-label="t('cache.title')">
      <h2 class="font-display text-[28px] leading-tight text-ivory">{{ t("cache.title") }}</h2>
      <p class="mt-2 text-[13px] leading-6 text-secondary">{{ t("help.cache") }}</p>
      <p class="mt-2 tabular-nums text-[13px] text-ivory">
        {{ t("cache.bytesHere", { bytes: formatBytes(bytes) }) }}
      </p>
      <div class="mt-5 flex justify-end gap-3">
        <button
          class="rounded-lg border border-line px-3 py-1.5 text-[13px] text-secondary hover:text-ivory"
          @click="emit('cancel')"
        >
          {{ t("cache.cancel") }}
        </button>
        <button
          class="rounded-lg border border-bad px-3 py-1.5 text-[13px] text-bad hover:bg-elevated"
          @click="emit('confirm')"
        >
          {{ t("cache.confirm") }}
        </button>
      </div>
    </div>
  </div>
</template>
