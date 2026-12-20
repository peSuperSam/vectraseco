<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import { t } from "../i18n";
import AppLogo from "./AppLogo.vue";
import Wordmark from "./Wordmark.vue";

const props = defineProps<{
  ready: boolean;
  lines: { label: string; ok: boolean }[];
  /** Set when the state could not be read: shown with what can be done. */
  error: string;
}>();

const emit = defineEmits<{ done: []; retry: []; open: [target: "folder" | "log"]; close: [] }>();
const visible = ref(0);

const progress = computed(() => {
  if (props.lines.length === 0) return 0;
  return Math.round((visible.value / props.lines.length) * 100);
});

function sleep(ms: number) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

// No wait of its own: it goes as soon as the state is read.
onMounted(async () => {
  while (!props.ready) await sleep(30);
  visible.value = props.lines.length;
  await sleep(220);
  emit("done");
});
</script>

<template>
  <div
    class="absolute inset-0 z-40 flex flex-col items-center justify-center bg-navy"
    style="background-image: radial-gradient(48% 42% at 50% 40%, rgb(255 94 156 / 16%), rgb(255 153 102 / 6%) 45%, transparent 72%);"
  >
    <AppLogo :size="96" />
    <div class="mt-4">
      <Wordmark size="lg" />
    </div>
    <div class="oly-progress mt-8 h-1 w-56">
      <div class="oly-progress-fill" :style="{ width: `${progress}%` }" />
    </div>
    <div v-if="error" class="mt-6 w-96 max-w-[90%] text-center" role="alert">
      <p class="text-[14px] text-ivory">{{ t("splash.failed") }}</p>
      <p class="mt-1 max-h-24 overflow-y-auto break-words text-[12px] text-warn">{{ error }}</p>
      <div class="mt-3 flex flex-wrap justify-center gap-2">
        <button class="oly-btn" @click="emit('retry')">{{ t("splash.retry") }}</button>
        <button class="oly-btn" @click="emit('open', 'log')">{{ t("crash.openLog") }}</button>
        <button class="oly-btn" @click="emit('open', 'folder')">{{ t("footer.openFolder") }}</button>
        <button class="oly-btn" @click="emit('close')">{{ t("header.close") }}</button>
      </div>
    </div>
    <ul v-else class="mt-6 w-64 text-[13px] text-secondary">
      <li
        v-for="(line, index) in lines"
        :key="line.label"
        class="flex justify-between py-1.5 duration-150 ease-out"
        :class="index < visible ? 'opacity-100' : 'opacity-0'"
      >
        <span>{{ line.label }}</span>
        <span class="tabular-nums text-muted">{{
          index < visible && !line.ok ? t("splash.missing") : ""
        }}</span>
      </li>
    </ul>
  </div>
</template>
