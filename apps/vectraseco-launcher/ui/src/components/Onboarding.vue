<script setup lang="ts">
import { computed, ref } from "vue";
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
</script>

<template>
  <div class="absolute inset-0 z-30 flex items-center justify-center bg-navy/90 px-10 backdrop-blur-sm">
    <div class="w-full max-w-[480px] rounded-xl border border-line bg-panel px-6 py-5">
      <div class="mb-5 flex items-center gap-3">
        <AppLogo :size="32" />
        <Wordmark />
      </div>
      <p class="tabular-nums text-[11px] text-muted">{{ step + 1 }} / {{ total }}</p>
      <h2 class="mt-2 text-[18px] font-normal text-ivory">{{ current.title }}</h2>
      <p class="mt-3 text-[13px] leading-6 text-secondary">{{ current.body }}</p>
      <div class="mt-6 flex items-center gap-3">
        <button class="text-[12px] text-muted hover:text-ivory" @click="emit('done')">
          {{ t("onboard.skip") }}
        </button>
        <div class="ml-auto flex gap-2">
          <button
            v-if="step > 0"
            class="rounded-lg border border-line px-3 py-1.5 text-[13px] text-secondary hover:border-gold hover:text-ivory"
            @click="step -= 1"
          >
            {{ t("onboard.back") }}
          </button>
          <button
            class="rounded-lg border border-gold bg-gold px-4 py-1.5 text-[13px] text-navy hover:bg-gold-deep hover:border-gold-deep"
            @click="next"
          >
            {{ last ? t("onboard.start") : t("onboard.continue") }}
          </button>
        </div>
      </div>
    </div>
  </div>
</template>
