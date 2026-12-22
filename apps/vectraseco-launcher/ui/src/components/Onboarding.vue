<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { t } from "../i18n";
import AppLogo from "./AppLogo.vue";
import Wordmark from "./Wordmark.vue";

const emit = defineEmits<{ done: [] }>();
const step = ref(0);
const total = 5;
const current = computed(() => ({
  title: t(`onboard.${step.value + 1}.title`),
  body: t(`onboard.${step.value + 1}.body`),
}));
const last = computed(() => step.value === total - 1);

function next() {
  if (last.value) {
    emit("done");
    return;
  }
  step.value += 1;
}
function onKey(e: KeyboardEvent) {
  if (e.key === "Escape") emit("done");
  else if (e.key === "Enter") next();
}
onMounted(() => window.addEventListener("keydown", onKey));
onBeforeUnmount(() => window.removeEventListener("keydown", onKey));
</script>

<template>
  <div class="absolute inset-0 z-30 flex items-center justify-center bg-navy/90 px-10 backdrop-blur-sm">
    <div class="w-full max-w-[480px] rounded-2xl border border-line bg-panel px-6 py-5 shadow-2xl">
      <div class="mb-5 flex items-center justify-between gap-3">
        <div class="flex items-center gap-3">
          <AppLogo :size="32" />
          <Wordmark />
        </div>
        <div class="flex items-center gap-1.5" aria-hidden="true">
          <span
            v-for="i in total"
            :key="i"
            class="h-1.5 rounded-full transition-all duration-200"
            :class="i - 1 === step ? 'w-5 bg-gold' : i - 1 < step ? 'w-1.5 bg-gold/50' : 'w-1.5 bg-line'"
          />
        </div>
      </div>
      <h2 class="text-[18px] font-semibold text-ivory">{{ current.title }}</h2>
      <p class="mt-2.5 text-[13px] leading-6 text-secondary">{{ current.body }}</p>
      <div class="mt-6 flex items-center gap-3">
        <button class="text-[12px] text-muted transition hover:text-ivory" @click="emit('done')">
          {{ t("onboard.skip") }}
        </button>
        <div class="ml-auto flex gap-2">
          <button v-if="step > 0" class="oly-btn" @click="step -= 1">
            {{ t("onboard.back") }}
          </button>
          <button class="oly-btn-play rounded-lg px-4 py-1.5 text-[13px]" @click="next">
            {{ last ? t("onboard.start") : t("onboard.continue") }}
          </button>
        </div>
      </div>
    </div>
  </div>
</template>
