<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { computed, onMounted, ref } from "vue";
import { t, translateCode } from "../../i18n";
import type { Release } from "../../types";
import { injectLauncher } from "../../composables/useLauncher";
import ReleaseNotes from "../ReleaseNotes.vue";
import UpdateProgress from "../UpdateProgress.vue";

const { state, releases, releasesOffline, releasesReserve, updateCode, updateLabel, updateError, installing, playing, install, checkUpdates, reportFailure } =
  injectLauncher();

const picked = ref("");
const stableOnly = ref(false);
const hasPrereleases = computed(() => releases.value.some((item) => item.prerelease));
const shownReleases = computed(() =>
  stableOnly.value ? releases.value.filter((item) => !item.prerelease || item.is_current) : releases.value,
);
const release = computed(
  () => shownReleases.value.find((item) => item.tag === picked.value) ?? shownReleases.value[0] ?? null,
);

/** An address for when the built-in one does not answer. */
const reserve = ref("");
const reserveMessage = ref("");
onMounted(() => {
  invoke<string | null>("read_update_source").then((url) => (reserve.value = url ?? "")).catch(reportFailure);
});
async function saveReserve() {
  try {
    await invoke("save_update_source", { url: reserve.value });
    reserveMessage.value = t("versions.reserveSaved");
    await checkUpdates();
  } catch (error) {
    reserveMessage.value = translateCode(String(error));
  }
}

function action(item: Release) {
  if (item.is_current) return t("versions.reinstall");
  return item.is_newer ? t("versions.install") : t("versions.rollback");
}
</script>

<template>
  <section v-if="state" class="flex h-full min-h-0 flex-col gap-3">
    <div class="flex items-center gap-3">
      <div class="min-w-0 flex-1">
        <h1 class="font-display text-[28px] font-bold uppercase leading-none tracking-[0.02em] text-ivory">{{ t("nav.versions") }}</h1>
        <p class="mt-1 text-[12.5px] text-secondary">{{ t("versions.lead") }}</p>
      </div>
      <span class="text-[12px] tabular-nums text-muted">v{{ state.version }} · {{ updateLabel }}</span>
      <button class="oly-btn" :disabled="updateCode === 'checking' || installing" @click="checkUpdates">
        {{ t("versions.check") }}
      </button>
    </div>
    <p v-if="releasesOffline" class="text-[12px] text-warn">{{ t("versions.offline") }}</p>
    <p v-if="releasesReserve" class="text-[13px] text-warn">{{ t("versions.fromReserve") }}</p>
    <p v-if="updateError" class="text-[12px] text-bad">{{ updateError }}</p>
    <UpdateProgress />

    <p v-if="!release" class="oly-card px-4 py-8 text-center text-[13px] text-secondary">{{ t("versions.empty") }}</p>
    <div v-else class="grid min-h-0 flex-1 grid-cols-[210px_1fr] gap-3">
      <div class="oly-card flex min-h-0 flex-col p-1">
        <div v-if="hasPrereleases" class="mb-1 flex gap-1 p-1">
          <button
            class="flex-1 rounded-md px-2 py-1 text-[11px]"
            :class="!stableOnly ? 'bg-gold/15 text-ivory' : 'text-muted hover:text-ivory'"
            @click="stableOnly = false"
          >
            {{ t("versions.all") }}
          </button>
          <button
            class="flex-1 rounded-md px-2 py-1 text-[11px]"
            :class="stableOnly ? 'bg-gold/15 text-ivory' : 'text-muted hover:text-ivory'"
            @click="stableOnly = true"
          >
            {{ t("versions.stableOnly") }}
          </button>
        </div>
        <ul class="min-h-0 flex-1 overflow-y-auto">
        <li v-for="item in shownReleases" :key="item.tag">
          <button
            class="w-full rounded-lg px-3 py-2 text-left"
            :class="item.tag === release.tag ? 'bg-gold/15' : 'hover:bg-elevated'"
            @click="picked = item.tag"
          >
            <span class="flex items-center justify-between gap-2 text-[13px] text-ivory">
              {{ item.tag }}
              <span v-if="item.is_current" class="text-[10px] text-ok">{{ t("versions.current") }}</span>
              <span v-else-if="item.prerelease" class="text-[10px] text-warn">{{ t("versions.prerelease") }}</span>
            </span>
            <span class="text-[11px] tabular-nums text-muted">{{ item.date.slice(0, 10) }}</span>
          </button>
        </li>
      </ul>
      </div>
      <article class="oly-card flex min-h-0 flex-col p-4">
        <div class="flex items-center gap-3 border-b border-line pb-3">
          <h2 class="flex-1 text-[15px] font-semibold text-ivory">{{ release.tag }}</h2>
          <button v-if="release.installable" class="oly-btn" :disabled="installing || playing" @click="install(release.tag)">
            {{ action(release) }}
          </button>
        </div>
        <p v-if="!release.installable" class="mt-2 text-[12px] text-warn">{{ t("versions.unsigned") }}</p>
        <div class="min-h-0 flex-1 overflow-y-auto pt-2">
          <ReleaseNotes :text="release.notes || t('versions.noNotes')" />
        </div>
      </article>
    </div>

    <details class="oly-card shrink-0 px-4 py-2.5 text-[13px]">
      <summary class="font-semibold text-ivory">{{ t("versions.reserve") }}</summary>
      <p class="mt-2 max-w-[75ch] leading-5 text-secondary">{{ t("versions.reserveHelp") }}</p>
      <form class="mt-2 flex items-center gap-2" @submit.prevent="saveReserve">
        <input
          v-model="reserve"
          type="text"
          spellcheck="false"
          class="min-w-0 flex-1 border border-line bg-elevated px-3 py-1.5 text-ivory"
          placeholder="https://"
          :aria-label="t('versions.reserve')"
        />
        <button class="oly-btn" type="submit" :disabled="installing">{{ t("advanced.userEnvSave") }}</button>
      </form>
      <p v-if="reserveMessage" class="mt-2 text-secondary">{{ reserveMessage }}</p>
    </details>
  </section>
</template>
