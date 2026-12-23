<script setup lang="ts">
import { t } from "../i18n";
import { injectLauncher } from "../composables/useLauncher";
import Icon from "./Icon.vue";

const { updateCode, updateLabel, updatePercent, installing } = injectLauncher();
</script>

<template>
  <div v-if="installing || updateCode === 'restart'" class="bg-elevated px-4 py-3 text-[13px] text-ivory" role="status">
    <p v-if="updateCode === 'restart'" class="flex items-center gap-2 font-semibold">
      <Icon name="check" :size="16" class="text-ok" />{{ t("status.update_restart") }}
    </p>
    <template v-else>
      <div class="flex items-center justify-between gap-3">
        <span class="font-semibold">{{ updateLabel }}</span>
        <span class="tabular-nums text-secondary">{{ updatePercent != null ? `${updatePercent}%` : t("versions.pleaseWait") }}</span>
      </div>
      <div class="oly-progress mt-2 h-1.5 !bg-navy">
        <div
          class="oly-progress-fill"
          :class="updatePercent == null ? 'animate-pulse' : ''"
          :style="{ width: `${updatePercent ?? 100}%` }"
        />
      </div>
    </template>
  </div>
</template>
