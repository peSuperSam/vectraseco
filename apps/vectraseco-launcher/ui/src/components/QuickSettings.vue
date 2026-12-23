<script setup lang="ts">
import { computed } from "vue";
import { t } from "../i18n";
import type { LauncherConfig } from "../types";
import { injectLauncher } from "../composables/useLauncher";

const { config, choose } = injectLauncher();

type Quick = "fps_cap" | "display_mode" | "frame_generation";
const rows = computed((): { key: Quick; label: string; options: [string, string][] }[] => [
  {
    key: "fps_cap",
    label: t("settings.fps"),
    options: [["Unset", t("settings.fpsUnlock")], ["Fps30", "30"], ["Fps40", "40"], ["Fps60", "60"]],
  },
  {
    key: "display_mode",
    label: t("home.screen"),
    options: [["Borderless", t("home.fullscreen")], ["Windowed", t("settings.windowed")]],
  },
  {
    key: "frame_generation",
    label: t("settings.frameGeneration"),
    options: [["Auto", t("settings.auto")], ["Off", t("settings.off")], ["X2", "2x"], ["X3", "3x"], ["X4", "4x"]],
  },
]);
function set(key: Quick, event: Event) {
  void choose(key, (event.target as HTMLSelectElement).value as LauncherConfig[Quick]);
}
</script>

<template>
  <div v-if="config" class="flex gap-2">
    <label v-for="row in rows" :key="row.key" class="flex flex-col gap-1 text-[13px] font-medium text-ivory">
      {{ row.label }}
      <select
        class="h-9 w-full min-w-32 border border-line bg-navy/80 px-2 text-[14px] font-semibold text-ivory hover:border-gold-soft"
        :value="config[row.key]"
        @change="set(row.key, $event)"
      >
        <option v-for="[value, label] in row.options" :key="value" :value="value" class="bg-panel">{{ label }}</option>
      </select>
    </label>
  </div>
</template>
