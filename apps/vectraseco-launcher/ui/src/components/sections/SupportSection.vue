<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { computed, ref } from "vue";
import { t, translateCode } from "../../i18n";
import { formatBytes } from "../../types";
import { injectLauncher } from "../../composables/useLauncher";
import Icon from "../Icon.vue";
import TroubleGuide from "../TroubleGuide.vue";

const {
  state, support, busy, clearing, canPrewarm, prewarming, prewarmDone, prewarmTotal, confirmCache,
  installingDlss, installDlss, notices, reportFailure, fixNvHeap, openLink,
  backupSaves, deleteBackup, restoreBackup, cleanOldVersions, zipLogs, prewarm, stopPrewarm, openPath, playing,
} = injectLauncher();

/** The button pressed once, as "action name"; the second press does it. */
const asking = ref("");
const copied = ref(false);
const importingDlss = ref(false);
const dlssMsg = ref("");
async function importDlssFile() {
  importingDlss.value = true;
  dlssMsg.value = "";
  try {
    const ok = await invoke<boolean>("import_dlss");
    if (ok) {
      dlssMsg.value = t("support.dlssImported");
      const next = await invoke("support_info");
      support.value = next as typeof support.value;
    }
  } catch (error) {
    dlssMsg.value = translateCode(String(error));
  } finally {
    importingDlss.value = false;
  }
}
function openNamedLog(name: string) {
  invoke("open_log", { name }).catch(reportFailure);
}
async function copySpecs() {
  const current = state.value;
  if (!current) return;
  const text = [
    `VectraSeco v${current.version}`,
    ...specs.value.map(([label, value]) => `${label}: ${value || "—"}`),
  ].join("\n");
  try {
    await navigator.clipboard.writeText(text);
    copied.value = true;
    window.setTimeout(() => { copied.value = false; }, 2000);
  } catch (error) {
    console.warn(error);
  }
}
function confirmed(key: string, run: () => unknown) {
  if (asking.value !== key) {
    asking.value = key;
    return;
  }
  asking.value = "";
  run();
}

const specs = computed(() => {
  const current = state.value;
  if (!current) return [];
  const { host } = current;
  return [
    [t("system.windows"), host.os],
    [t("system.cpu"), host.cpu],
    [t("system.gpu"), host.gpu],
    [t("system.vram"), host.vram_gb ? `${host.vram_gb} GB` : ""],
    [t("system.ram"), host.ram_gb ? `${host.ram_gb} GB` : ""],
    [t("system.install"), current.root],
  ];
});

function formatModified(unixSec: number) {
  if (!unixSec) return "";
  return new Date(unixSec * 1000).toLocaleString(undefined, {
    day: "2-digit",
    month: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}
const isNvidia = computed(() =>
  Boolean(state.value?.host.gpu && /nvidia|geforce|rtx|gtx/i.test(state.value.host.gpu)),
);
const cleaningLegacy = ref(false);
async function cleanLegacyImages() {
  cleaningLegacy.value = true;
  try {
    const freed = await invoke<number>("clean_legacy_images");
    notices.post("legacy_images_cleaned", formatBytes(freed));
    const next = await invoke("support_info");
    support.value = next as typeof support.value;
  } catch (error) {
    reportFailure(error);
  } finally {
    cleaningLegacy.value = false;
  }
}
const progress = computed(() =>
  prewarmTotal.value ? Math.min(100, Math.round((prewarmDone.value / prewarmTotal.value) * 100)) : 0,
);
</script>

<template>
  <section v-if="state" class="flex flex-col gap-4">
    <div>
      <h1 class="font-display text-[28px] font-bold uppercase leading-none tracking-[0.02em] text-ivory">{{ t("nav.support") }}</h1>
    </div>
    <TroubleGuide />
    <div class="grid grid-cols-2 gap-3">
      <button
        v-if="state.fluxer_url"
        class="flex items-center gap-3.5 bg-gold px-5 py-3.5 text-left text-navy hover:bg-[#ff6f9e]"
        @click="openLink('fluxer')"
      >
        <Icon name="users" :size="26" />
        <span><span class="font-display block text-[21px] leading-tight">Fluxer</span><span class="text-[13px] font-semibold">{{ t("support.fluxer") }}</span></span>
      </button>
      <button
        v-if="state.kofi_url"
        class="flex items-center gap-3.5 bg-gold-soft px-5 py-3.5 text-left text-navy hover:bg-[#ffd693]"
        @click="openLink('kofi')"
      >
        <Icon name="cup" :size="26" />
        <span><span class="font-display block text-[21px] leading-tight">Ko-fi</span><span class="text-[13px] font-semibold">{{ t("nav.kofiSubtitle") }}</span></span>
      </button>
    </div>
    <h2 class="font-display mt-2 text-[21px] text-ivory">{{ t("support.tools") }}</h2>
    <div class="grid grid-cols-2 gap-4">
      <div class="oly-card p-4">
        <h2 class="text-[15px] font-semibold text-ivory">{{ t("support.logs") }}</h2>
        <p v-if="!support?.logs.length" class="mt-2 text-[12px] text-muted">{{ t("support.none") }}</p>
        <button
          v-for="log in support?.logs"
          :key="log.name"
          class="mt-1 flex w-full justify-between gap-2 rounded px-1.5 py-0.5 text-left text-[11px] tabular-nums text-secondary hover:bg-elevated hover:text-ivory"
          @click="openNamedLog(log.name)"
        >
          <span class="truncate">{{ log.name }}</span>
          <span class="shrink-0 text-muted">{{ formatBytes(log.bytes) }}</span>
        </button>
        <div class="mt-3 flex flex-wrap gap-2">
          <button class="oly-btn" @click="openPath('log')"><Icon name="file" :size="14" />{{ t("footer.viewLogs") }}</button>
          <button class="oly-btn" :disabled="busy" :title="t('help.zipLogs')" @click="zipLogs">
            <Icon name="archive" :size="14" />{{ t("system.zipLogs") }}
          </button>
          <button class="oly-btn" @click="openPath('folder')"><Icon name="folder" :size="14" />{{ t("footer.openFolder") }}</button>
        </div>
      </div>

      <div class="oly-card p-4">
        <h2 class="text-[15px] font-semibold text-ivory">{{ t("support.backups") }}</h2>
        <p v-if="!support?.backups.length" class="mt-2 text-[12px] text-muted">{{ t("support.none") }}</p>
        <div class="mt-1 max-h-44 overflow-y-auto pr-1">
        <p v-for="file in support?.backups" :key="file.name" class="mt-1 flex items-center justify-between gap-2 text-[11px] tabular-nums text-secondary">
          <span class="min-w-0 flex-1 truncate" :title="file.name">{{ file.name }}</span>
          <span v-if="file.modified" class="shrink-0 text-[10px] text-muted">{{ formatModified(file.modified) }}</span>
          <span class="shrink-0 text-muted">{{ formatBytes(file.bytes) }}</span>
          <button
            class="shrink-0"
            :class="asking === `restore ${file.name}` ? 'text-warn' : 'text-muted hover:text-ivory'"
            :disabled="busy || playing"
            :aria-label="`${t('support.restoreBackup')} ${file.name}`"
            :title="t('support.restoreBackup')"
            @click="confirmed(`restore ${file.name}`, () => restoreBackup(file.name))"
            @blur="asking = ''"
          >
            {{ asking === `restore ${file.name}` ? t("support.restoreConfirm") : t("support.restoreShort") }}
          </button>
          <button
            class="shrink-0"
            :class="asking === `delete ${file.name}` ? 'text-bad' : 'text-muted hover:text-ivory'"
            :disabled="busy"
            :aria-label="`${t('support.deleteBackup')} ${file.name}`"
            :title="t('support.deleteBackup')"
            @click="confirmed(`delete ${file.name}`, () => deleteBackup(file.name))"
            @blur="asking = ''"
          >
            <span v-if="asking === `delete ${file.name}`">{{ t("support.deleteConfirm") }}</span>
            <Icon v-else name="trash" :size="13" />
          </button>
        </p>
        </div>
        <p class="mt-2 text-[11px] leading-5 text-muted">{{ t("support.autoBackups") }}</p>
        <button class="oly-btn mt-3" :disabled="busy" :title="t('help.backupSaves')" @click="backupSaves">
          <Icon name="save" :size="14" />{{ t("system.backupSaves") }}
        </button>
      </div>

      <div class="oly-card p-4">
        <h2 class="text-[15px] font-semibold text-ivory">{{ t("system.cache") }}</h2>
        <p class="font-display mt-1 text-[28px] font-bold leading-none tabular-nums text-ivory">{{ formatBytes(state.cache_bytes) }}</p>
        <p v-if="state.cache_error" class="text-[12px] text-bad">{{ state.cache_error }}</p>
        <div class="mt-2 flex flex-wrap gap-2">
          <button class="oly-btn" :disabled="!canPrewarm" :title="t('help.prewarm')" @click="prewarm">
            <Icon name="bolt" :size="14" />{{ prewarming ? t("system.prewarming") : t("system.prewarm") }}
          </button>
          <button v-if="prewarming" class="oly-btn hover:border-bad/60" @click="stopPrewarm">
            <Icon name="close" :size="14" />{{ t("system.prewarmStop") }}
          </button>
          <button class="oly-btn" :disabled="busy || prewarming" @click="confirmCache = true">
            <Icon name="trash" :size="14" />{{ clearing ? t("support.clearingCache") : t("support.clearCache") }}
          </button>
        </div>
        <div v-if="clearing" class="oly-progress mt-3 h-1">
          <div class="oly-progress-fill w-full animate-pulse" />
        </div>
        <div v-if="prewarming && prewarmTotal > 0" class="oly-progress mt-3 h-1">
          <div class="oly-progress-fill" :style="{ width: `${progress}%` }" />
        </div>
        <p class="mt-2 text-[11px] leading-5 text-muted">
          {{
            prewarming && prewarmTotal
              ? t("system.prewarmProgress", { done: prewarmDone, total: prewarmTotal })
              : t("system.prewarmHint")
          }}
        </p>
      </div>

      <div class="oly-card p-4">
        <h2 class="text-[15px] font-semibold text-ivory">{{ t("support.checks") }}</h2>
        <div v-for="check in support?.checks" :key="check.id" class="mt-1.5 flex items-center gap-2 text-[12px] text-secondary">
          <Icon :name="check.ok ? 'check' : 'alert'" :size="13" :class="check.ok ? 'text-ok' : 'text-warn'" />
          <span class="flex-1">{{ t(`support.check.${check.id}`) }}</span>
          <div v-if="check.id === 'dlss' && !check.ok" class="flex shrink-0 items-center gap-1.5">
            <button
              class="oly-btn !px-2.5 !py-1 !text-[11px]"
              :disabled="installingDlss || importingDlss || busy || playing"
              @click="installDlss"
            >
              {{ installingDlss ? t("support.dlssInstalling") : t("support.dlssInstall") }}
            </button>
            <button
              class="oly-btn !px-2 !py-1 !text-[11px]"
              :disabled="installingDlss || importingDlss || busy || playing"
              :title="t('support.dlssImportHint')"
              @click="importDlssFile"
            >
              {{ t("support.dlssImport") }}
            </button>
            <button
              class="oly-btn !px-2 !py-1 !text-[11px]"
              :title="t('support.dlssOpenLink')"
              @click="openLink('dlss')"
            >
              <Icon name="external" :size="12" />
            </button>
          </div>
        </div>
        <p v-if="dlssMsg" class="mt-2 text-[11px] text-secondary">{{ dlssMsg }}</p>
        <div v-if="isNvidia" class="mt-3 border-t border-line/60 pt-2.5">
          <button class="oly-btn !px-2.5 !py-1 !text-[11px]" @click="fixNvHeap">
            <Icon name="gpu" :size="13" />
            {{ t("support.applyNvProfile") }}
          </button>
        </div>
      </div>
    </div>

    <div v-if="support?.old_bytes" class="oly-card flex items-center gap-3 px-4 py-3 text-[12px] text-secondary">
      <span>{{ t("support.oldVersions") }} · {{ formatBytes(support.old_bytes) }}</span>
      <button class="oly-btn ml-auto" @click="confirmed('old', cleanOldVersions)" @blur="asking = ''">
        <Icon name="trash" :size="14" />{{ asking === "old" ? t("support.deleteConfirm") : t("support.cleanOld") }}
      </button>
    </div>

    <div v-if="support?.legacy_images_bytes" class="oly-card flex items-center gap-3 px-4 py-3 text-[12px] text-secondary">
      <span>{{ t("support.legacyImages") }} · {{ formatBytes(support.legacy_images_bytes) }}</span>
      <button
        class="oly-btn ml-auto"
        :disabled="cleaningLegacy || busy || prewarming || playing"
        @click="confirmed('legacy_images', cleanLegacyImages)"
        @blur="asking = ''"
      >
        <Icon name="trash" :size="14" />{{ asking === "legacy_images" ? t("support.deleteConfirm") : t("support.cleanOld") }}
      </button>
    </div>

    <div class="oly-card overflow-hidden">
      <div class="flex items-center justify-between border-b border-line/60 px-4 py-2.5">
        <span class="text-[13px] font-semibold text-ivory">{{ t("support.specs") }}</span>
        <button class="oly-btn !px-2.5 !py-1 !text-[11px]" @click="copySpecs">
          <Icon :name="copied ? 'check' : 'file'" :size="13" :class="copied ? 'text-ok' : ''" />
          {{ copied ? t("support.copied") : t("support.copySpecs") }}
        </button>
      </div>
      <dl class="px-4 py-1 text-[12px]">
        <div v-for="[label, value] in specs" :key="label" class="flex gap-3 border-b border-line/60 py-2 last:border-0">
          <dt class="text-secondary">{{ label }}</dt>
          <dd class="notes ml-auto min-w-0 truncate text-ivory" :title="value">{{ value || "—" }}</dd>
        </div>
      </dl>
    </div>
  </section>
</template>
