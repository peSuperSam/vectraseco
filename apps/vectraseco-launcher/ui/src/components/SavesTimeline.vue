<script setup lang="ts">
import { computed, ref } from "vue";
import { locale, t } from "../i18n";
import { formatBytes, type FileEntry } from "../types";
import { injectLauncher } from "../composables/useLauncher";
import Icon from "./Icon.vue";

const SHOWN = 6;
const { support, busy, playing, backupSaves, deleteBackup, restoreBackup } = injectLauncher();

/** The button pressed once, as "action name"; the second press does it. */
const asking = ref("");
function confirmed(key: string, run: () => unknown) {
  if (asking.value !== key) {
    asking.value = key;
    return;
  }
  asking.value = "";
  void run();
}

const all = ref(false);
const files = computed(() => support.value?.backups ?? []);

function dayOf(date: Date): string {
  const today = new Date();
  const yesterday = new Date(today.getFullYear(), today.getMonth(), today.getDate() - 1);
  if (date.toDateString() === today.toDateString()) return t("saves.today");
  if (date.toDateString() === yesterday.toDateString()) return t("saves.yesterday");
  return date.toLocaleDateString(locale.value, { day: "numeric", month: "long", year: "numeric" });
}
/** Why the copy was made: the launcher names the file after it. */
function kindOf(file: FileEntry): string {
  if (file.name.startsWith("auto-")) return t("saves.auto");
  return t(file.name.startsWith("antes-") ? "saves.before" : "saves.byHand");
}
const days = computed(() => {
  const groups: { day: string; files: { file: FileEntry; time: string; kind: string }[] }[] = [];
  for (const file of all.value ? files.value : files.value.slice(0, SHOWN)) {
    const date = new Date(file.modified * 1000);
    const day = dayOf(date);
    let group = groups[groups.length - 1];
    if (group?.day !== day) groups.push((group = { day, files: [] }));
    const time = date.toLocaleTimeString(locale.value, { hour: "2-digit", minute: "2-digit" });
    group.files.push({ file, time, kind: kindOf(file) });
  }
  return groups;
});
</script>

<template>
  <div class="oly-card p-4">
    <div class="flex items-start gap-4">
      <div class="min-w-0 flex-1">
        <h2 class="text-[15px] font-semibold text-ivory">{{ t("saves.title") }}</h2>
        <p class="mt-1 text-[13px] leading-5 text-secondary">{{ t("saves.lead") }}</p>
      </div>
      <button class="oly-btn shrink-0" :disabled="busy" @click="backupSaves"><Icon name="save" :size="14" />{{ t("saves.now") }}</button>
    </div>
    <p v-if="!files.length" class="mt-3 text-[13px] text-secondary">{{ t("saves.none") }}</p>
    <div v-for="group in days" :key="group.day" class="mt-3">
      <h3 class="text-[13px] font-semibold text-gold-soft">{{ group.day }}</h3>
      <ul class="ml-1 mt-1 border-l-2 border-line">
        <li v-for="{ file, time, kind } in group.files" :key="file.name" class="relative flex items-center gap-3 py-1 pl-5" :title="file.name">
          <span class="absolute -left-[6px] size-2.5 rounded-full bg-gold" aria-hidden="true" />
          <span class="w-14 shrink-0 text-[15px] font-bold tabular-nums text-ivory">{{ time }}</span>
          <span class="min-w-0 flex-1 truncate text-[14px] text-secondary">{{ kind }}</span>
          <span class="shrink-0 text-[13px] tabular-nums text-muted">{{ formatBytes(file.bytes) }}</span>
          <button
            class="oly-btn shrink-0"
            :class="asking === `restore ${file.name}` ? '!border-warn !text-warn' : ''"
            :disabled="busy || playing"
            @click="confirmed(`restore ${file.name}`, () => restoreBackup(file.name))"
            @blur="asking = ''"
          >
            {{ t(asking === `restore ${file.name}` ? "saves.backSure" : "saves.back") }}
          </button>
          <button
            class="shrink-0 p-1.5 text-[13px]"
            :class="asking === `delete ${file.name}` ? 'text-bad' : 'text-muted hover:text-ivory'"
            :disabled="busy"
            :aria-label="`${t('support.deleteBackup')} ${file.name}`"
            :title="t('support.deleteBackup')"
            @click="confirmed(`delete ${file.name}`, () => deleteBackup(file.name))"
            @blur="asking = ''"
          >
            <span v-if="asking === `delete ${file.name}`">{{ t("support.deleteConfirm") }}</span>
            <Icon v-else name="trash" :size="15" />
          </button>
        </li>
      </ul>
    </div>
    <button v-if="files.length > SHOWN" class="mt-2 text-[13px] font-semibold text-gold-soft hover:text-ivory" @click="all = !all">
      {{ all ? t("saves.less") : t("saves.more", { count: files.length }) }}
    </button>
  </div>
</template>
