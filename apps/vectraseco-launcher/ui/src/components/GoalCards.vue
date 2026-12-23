<script setup lang="ts">
import { computed } from "vue";
import { t } from "../i18n";
import { currentGoal, GOALS, type Goal } from "../goals";
import { injectLauncher } from "../composables/useLauncher";
import Icon, { type IconName } from "./Icon.vue";

const { state, chooseGoal } = injectLauncher();
const active = computed(() => (state.value ? currentGoal(state.value.config, state.value.host) : null));
const icons: Record<Goal, IconName> = { fps: "bolt", balanced: "sliders", beauty: "gpu" };
</script>

<template>
  <div class="grid grid-cols-3 gap-3">
    <button
      v-for="goal in GOALS"
      :key="goal"
      class="flex flex-col gap-1 px-4 py-3.5 text-left"
      :class="active === goal ? 'bg-gold text-navy' : 'bg-elevated text-ivory hover:bg-[#40206a]'"
      :aria-pressed="active === goal"
      @click="chooseGoal(goal)"
    >
      <span class="flex w-full items-center gap-2">
        <Icon :name="icons[goal]" :size="18" :class="active === goal ? '' : 'text-gold-soft'" />
        <span class="font-display min-w-0 flex-1 text-[21px] leading-tight">{{ t(`goal.${goal}`) }}</span>
        <Icon v-if="active === goal" name="check" :size="17" />
      </span>
      <span class="text-[13px] font-medium leading-[1.4]" :class="active === goal ? '' : 'text-secondary'">{{ t(`goal.${goal}.help`) }}</span>
      <span v-if="goal === 'balanced'" class="text-[13px] font-bold" :class="active === goal ? '' : 'text-gold-soft'">{{ t("goal.recommended") }}</span>
    </button>
  </div>
</template>
