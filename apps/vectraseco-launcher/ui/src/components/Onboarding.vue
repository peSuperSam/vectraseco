<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { t } from "../i18n";
import { injectLauncher } from "../composables/useLauncher";
import GoalCards from "./GoalCards.vue";
import Icon from "./Icon.vue";

const emit = defineEmits<{ done: [] }>();
const {
  state, canPlay, canPrewarm, prewarming, prewarmDone, prewarmTotal, pickFolder, prewarm, play, openLink,
} = injectLauncher();

const STEPS = ["folder", "goal", "shaders", "ready"] as const;
const step = ref(0);
const current = computed(() => STEPS[step.value]);
const ready = computed(() => Boolean(state.value?.game_ready));
const progress = computed(() =>
  prewarmTotal.value ? Math.min(100, Math.round((prewarmDone.value / prewarmTotal.value) * 100)) : 0,
);
/** Asked for in this window, so the step can say that it ended. */
const asked = ref(false);

function next() {
  if (current.value === "ready") emit("done");
  else step.value += 1;
}
function startPrewarm() {
  asked.value = true;
  void prewarm();
}
function playNow() {
  emit("done");
  void play();
}

const box = ref<HTMLElement>();
watch(step, async () => {
  await nextTick();
  box.value?.focus();
});
function onKey(event: KeyboardEvent) {
  if (event.key === "Escape") emit("done");
}
onMounted(() => {
  window.addEventListener("keydown", onKey);
  box.value?.focus();
});
onBeforeUnmount(() => window.removeEventListener("keydown", onKey));
</script>

<template>
  <div class="absolute inset-0 z-30 flex items-center justify-center bg-navy/85 px-10">
    <div
      ref="box"
      class="w-full max-w-[680px] border border-line bg-panel shadow-2xl outline-none"
      role="dialog"
      aria-modal="true"
      tabindex="-1"
      :aria-label="t(`setup.${current}`)"
    >
      <div class="flex gap-1.5" aria-hidden="true">
        <span v-for="(name, index) in STEPS" :key="name" class="h-1.5 flex-1" :class="index <= step ? 'bg-gold' : 'bg-elevated'" />
      </div>
      <div class="min-h-[250px] px-8 pb-4 pt-6 text-[15px] leading-6 text-secondary">
        <p class="text-[13px] tabular-nums">{{ step + 1 }}/{{ STEPS.length }}</p>
        <h2 class="font-display mt-1 text-[34px] leading-tight text-ivory">{{ t(`setup.${current}`) }}</h2>
        <p class="mt-2">{{ t(`setup.${current}.body`) }}</p>

        <template v-if="current === 'folder'">
          <button :class="ready ? 'oly-btn' : 'oly-btn-main'" class="mt-4" @click="pickFolder">
            <Icon name="folder" :size="17" />{{ t(ready ? "setup.otherFolder" : "home.pickFolder") }}
          </button>
          <p v-if="ready" class="mt-3 flex items-center gap-2 text-[14px] text-ok">
            <Icon name="check" :size="17" /><span class="truncate" :title="state?.game_dir ?? ''">{{ state?.game_dir }}</span>
          </p>
          <p v-else-if="state?.game_dir" class="mt-3 text-[14px] text-warn">{{ t("block.missing_game_exe") }}</p>
          <p v-if="state?.on_onedrive" class="mt-2 text-[14px] text-warn">{{ t("play.onedrive") }}</p>
        </template>

        <GoalCards v-else-if="current === 'goal'" class="mt-4" />

        <template v-else-if="current === 'shaders'">
          <div v-if="prewarming" class="mt-5">
            <div class="oly-progress h-2">
              <div class="oly-progress-fill" :class="prewarmTotal ? '' : 'animate-pulse'" :style="{ width: `${prewarmTotal ? progress : 100}%` }" />
            </div>
            <p class="mt-2 text-[14px] tabular-nums text-ivory">
              {{ prewarmTotal ? t("system.prewarmProgress", { done: prewarmDone, total: prewarmTotal }) : t("system.prewarming") }}
            </p>
            <p class="mt-1 text-[14px]">{{ t("setup.shaders.background") }}</p>
          </div>
          <p v-else-if="asked" class="mt-4 text-[14px] text-ivory">{{ t("setup.shaders.ended") }}</p>
          <button v-else class="oly-btn-main mt-4" :disabled="!canPrewarm" @click="startPrewarm">
            <Icon name="bolt" :size="17" />{{ t("setup.shaders.start") }}
          </button>
        </template>

        <template v-else>
          <p class="mt-3 flex flex-wrap gap-x-5 gap-y-1 text-[14px]">
            <span><kbd class="border border-line bg-elevated px-1.5 py-0.5 font-sans font-bold text-ivory">F9</kbd> {{ t("settings.keyF9") }}</span>
            <span><kbd class="border border-line bg-elevated px-1.5 py-0.5 font-sans font-bold text-ivory">ESC</kbd> {{ t("settings.keyMenu") }}</span>
          </p>
          <button v-if="state?.fluxer_url" class="oly-btn mt-4" @click="openLink('fluxer')">
            <Icon name="users" :size="16" />{{ t("setup.community") }}
          </button>
        </template>
      </div>

      <div class="flex items-center gap-2 px-8 pb-6">
        <button class="text-[14px] text-secondary hover:text-ivory" @click="emit('done')">
          {{ t(current === "ready" ? "header.close" : "onboard.skip") }}
        </button>
        <span class="flex-1" />
        <button v-if="step > 0" class="oly-btn" @click="step -= 1">{{ t("onboard.back") }}</button>
        <button v-if="current !== 'ready'" data-first class="oly-btn-main" :disabled="current === 'folder' && !ready" @click="next">
          {{ t(current === "shaders" && !prewarming && !asked ? "setup.later" : "onboard.continue") }}
        </button>
        <button v-else data-first class="oly-btn-main" :disabled="!canPlay" @click="playNow">
          <Icon name="play" :size="16" />{{ t("footer.play") }}
        </button>
      </div>
    </div>
  </div>
</template>
