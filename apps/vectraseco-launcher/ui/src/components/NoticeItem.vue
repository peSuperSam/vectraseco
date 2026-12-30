<script setup lang="ts">
import { computed } from "vue";
import { t, translateCode } from "../i18n";
import { exitCodeHex } from "../types";
import type { Notice } from "../composables/useNotices";
import { injectLauncher } from "../composables/useLauncher";
import Icon, { type IconName } from "./Icon.vue";

const props = defineProps<{ notice: Notice }>();
const emit = defineEmits<{ close: []; acted: [] }>();
const { playing, installing, newRelease, section, reporting, choose, install, openPath, fixNvHeap, disableDiagnostics } =
  injectLauncher();

const GOOD = [
  "cache_cleared", "zip_logs_done", "saves_backed_up", "restored", "prewarm_done", "dlss_installed", "update_restart",
  "legacy_images_cleaned", "nv_profile_applied",
];
const PLAIN = ["folder_opened", "log_opened", "cache_clearing", "prewarm_started", "prepare_canceled"];

const look = computed((): { icon: IconName; tone: string } => {
  const { code } = props.notice;
  if (code === "slow_open") return { icon: "clock", tone: "text-notice" };
  if (code === "update_ready") return { icon: "bolt", tone: "text-gold-soft" };
  if (GOOD.includes(code)) return { icon: "check", tone: "text-ok" };
  if (PLAIN.includes(code)) return { icon: "info", tone: "text-secondary" };
  return { icon: "alert", tone: code === "crash" ? "text-bad" : "text-warn" };
});

const text = computed((): { title?: string; body: string } => {
  const { code, detail } = props.notice;
  if (code === "slow_open") {
    return { title: t(detail === "cold" ? "home.coldOpen" : "home.firstOpen"), body: t("home.slowOpen") };
  }
  if (code === "crash") {
    return { title: t("crash.title"), body: t("crash.body", { code: detail, hex: exitCodeHex(Number(detail)) }) };
  }
  if (code === "update_ready") return { body: t("home.newVersion", { tag: detail }) };
  if (code === "low_vram") return { body: t("home.lowVramSeriesX", { vram: detail }) };
  if (code === "nv_heap") return { body: t("home.nvHeapLow") };
  if (code === "diagnostics") return { body: t("home.diagActive") };
  if (code === "onedrive") return { body: t("play.onedrive") };
  return { body: translateCode(code, { detail: translateCode(detail) }) };
});

interface Action {
  label: string;
  disabled?: boolean;
  run: () => unknown;
}
const versions = (): Action => ({ label: t("home.seeNotes"), run: () => (section.value = "versions") });
const actions = computed((): Action[] => {
  switch (props.notice.code) {
    case "update_ready":
      return [
        {
          label: t("versions.install"),
          disabled: installing.value || playing.value || newRelease.value == null,
          // Home and Versions draw the progress.
          run: () => {
            if (section.value !== "home") section.value = "versions";
            if (newRelease.value) void install(newRelease.value.tag);
          },
        },
        versions(),
      ];
    case "update_failed":
      return [{ ...versions(), label: t("nav.versions") }];
    case "low_vram":
      return [{ label: t("home.switchSeriesS"), disabled: playing.value, run: () => choose("profile", "SeriesS") }];
    case "nv_heap":
      return [{ label: t("home.fixNvHeap"), disabled: playing.value, run: fixNvHeap }];
    case "diagnostics":
      return [{ label: t("home.disableDiag"), disabled: playing.value, run: disableDiagnostics }];
    case "crash":
      return [
        { label: t("report.open"), run: () => (reporting.value = "crash") },
        { label: t("crash.openLog"), run: () => openPath("log") },
      ];
    default:
      return [];
  }
});

function act(action: Action) {
  emit("acted");
  void action.run();
}
</script>

<template>
  <div class="flex items-start gap-3">
    <Icon :name="look.icon" :size="18" class="mt-px" :class="look.tone" />
    <div class="min-w-0 flex-1 text-[13px] leading-[1.45] text-ivory">
      <p v-if="text.title" class="font-bold">{{ text.title }}</p>
      <p class="break-words">{{ text.body }}</p>
      <div v-if="actions.length" class="mt-2 flex flex-wrap gap-2">
        <button v-for="action in actions" :key="action.label" class="oly-btn" :disabled="action.disabled" @click="act(action)">
          {{ action.label }}
        </button>
      </div>
      <slot />
    </div>
    <button
      class="-mr-1 -mt-1 grid size-7 shrink-0 place-items-center text-secondary hover:text-ivory"
      :title="t('notices.close')"
      :aria-label="t('notices.close')"
      @click="emit('close')"
    >
      <Icon name="close" :size="14" />
    </button>
  </div>
</template>
