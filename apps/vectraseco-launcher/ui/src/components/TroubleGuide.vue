<script setup lang="ts">
import { computed } from "vue";
import { t } from "../i18n";
import { currentGoal } from "../goals";
import type { Trouble } from "../types";
import { injectLauncher } from "../composables/useLauncher";
import Icon, { type IconName } from "./Icon.vue";

const {
  state, config, support, session, trouble, reporting, section, playing, canPlay, canPrewarm, busy, prewarming, confirmCache,
  choose, chooseGoal, pickFolder, play, prewarm, fixNvHeap, disableDiagnostics,
} = injectLauncher();

const TROUBLES: { id: Trouble; icon: IconName }[] = [
  { id: "wont_open", icon: "folder" },
  { id: "crash", icon: "alert" },
  { id: "slow", icon: "clock" },
  { id: "picture", icon: "gpu" },
];

interface Step {
  text: string;
  label?: string;
  disabled?: boolean;
  run?: () => unknown;
}

/** What to try for each problem, the likeliest first; only what applies to this PC now. */
const steps = computed((): Step[] => {
  const current = state.value;
  const chosen = config.value;
  if (!current || !chosen) return [];
  const { host } = current;
  const list: Step[] = [];
  const safe = (): Step => ({
    text: t("trouble.safe"), label: t("home.safePlay"), disabled: !canPlay.value, run: () => play({ safe: true }),
  });
  const seriesS = (text: string): Step => ({
    text, label: t("home.switchSeriesS"), disabled: playing.value, run: () => choose("profile", "SeriesS"),
  });

  if (trouble.value === "wont_open") {
    if (!current.game_ready) list.push({ text: t("trouble.folder"), label: t("home.pickFolder"), run: pickFolder });
    // The game opens without DLSS.
    const missing = support.value?.checks.filter((check) => !check.ok && check.id !== "dlss") ?? [];
    if (missing.length) {
      list.push({
        text: t("trouble.missing", { files: missing.map((check) => t(`support.check.${check.id}`)).join(", ") }),
        label: t("nav.versions"),
        run: () => (section.value = "versions"),
      });
    }
    if (current.game_ready) list.push({ text: t("home.slowOpen") }, safe());
  }
  if (trouble.value === "crash") {
    if (session.value?.nvidia_heap_low) {
      list.push({ text: t("home.nvHeapLow"), label: t("home.fixNvHeap"), disabled: playing.value, run: fixNvHeap });
    }
    if (chosen.profile === "SeriesX") list.push(seriesS(t("trouble.seriesSCrash")));
    list.push(safe(), {
      text: t("trouble.detailed"), label: t("crash.detailed"), disabled: !canPlay.value, run: () => play({ detailed: true }),
    });
  }
  if (trouble.value === "slow") {
    if (chosen.d3d12_debug) {
      list.push({ text: t("home.diagActive"), label: t("home.disableDiag"), disabled: playing.value, run: disableDiagnostics });
    }
    list.push({ text: t("trouble.prewarm"), label: t("system.prewarm"), disabled: !canPrewarm.value, run: prewarm });
    if (currentGoal(chosen, host) !== "fps") {
      list.push({ text: t("trouble.goal"), label: t("goal.fps"), disabled: playing.value, run: () => chooseGoal("fps") });
    }
  }
  if (trouble.value === "picture") {
    list.push(safe());
    if (chosen.shader_opt_639) {
      list.push({
        text: t("trouble.shaderOpt"), label: t("trouble.shaderOptOff"), disabled: playing.value,
        run: () => choose("shader_opt_639", false),
      });
    }
    list.push({
      text: t("trouble.cache"), label: t("support.clearCache"), disabled: busy.value || prewarming.value || playing.value,
      run: () => (confirmCache.value = true),
    });
  }
  return list;
});
</script>

<template>
  <div>
    <h2 class="font-display text-[21px] text-ivory">{{ t("trouble.title") }}</h2>
    <div class="mt-2.5 grid grid-cols-4 gap-3">
      <button
        v-for="item in TROUBLES"
        :key="item.id"
        class="flex min-h-14 items-center gap-2.5 px-3.5 py-2.5 text-left text-[14px] font-semibold leading-tight"
        :class="trouble === item.id ? 'bg-gold text-navy' : 'bg-elevated text-ivory hover:bg-[#40206a]'"
        :aria-expanded="trouble === item.id"
        @click="trouble = trouble === item.id ? '' : item.id"
      >
        <Icon :name="item.icon" :size="19" :class="trouble === item.id ? '' : 'text-gold-soft'" />{{ t(`report.kind.${item.id}`) }}
      </button>
    </div>

    <div v-if="trouble" class="mt-3 bg-surface px-5 py-2">
      <ol>
        <li v-for="(item, index) in steps" :key="item.text" class="flex items-center gap-4 border-b border-line py-3">
          <span class="font-display w-4 shrink-0 text-[21px] leading-none text-gold-soft">{{ index + 1 }}</span>
          <p class="min-w-0 flex-1 text-[14px] leading-[1.45] text-ivory">{{ item.text }}</p>
          <button v-if="item.run" class="oly-btn shrink-0" :disabled="item.disabled" @click="item.run()">{{ item.label }}</button>
        </li>
      </ol>
      <div class="flex items-center gap-4 py-3">
        <p class="min-w-0 flex-1 text-[14px] text-secondary">{{ t("trouble.still") }}</p>
        <button class="oly-btn-main shrink-0" @click="reporting = trouble || ''">{{ t("report.open") }}</button>
      </div>
    </div>
    <div v-else class="mt-3 flex flex-wrap gap-2">
      <button class="oly-btn" @click="reporting = ''"><Icon name="alert" :size="15" />{{ t("report.open") }}</button>
      <button class="oly-btn" @click="reporting = 'idea'"><Icon name="bolt" :size="15" />{{ t("report.idea") }}</button>
    </div>
  </div>
</template>
