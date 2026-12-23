<script setup lang="ts">
import { computed } from "vue";
import { t } from "../i18n";
import { highlights } from "../notes";
import { injectLauncher } from "../composables/useLauncher";
import Icon from "./Icon.vue";
import ReleaseNotes from "./ReleaseNotes.vue";

/** What changed with the update, in the place of the last session until it is closed. */
const { news, closeNews, section } = injectLauncher();
const text = computed(() => (news.value ? highlights(news.value.notes) : ""));
function readAll() {
  section.value = "versions";
  closeNews();
}
</script>

<template>
  <div v-if="news" class="flex min-w-0 flex-col justify-center bg-elevated px-4 py-3">
    <div class="flex items-start justify-between gap-2">
      <h2 class="font-display text-[21px] leading-tight text-ivory">{{ t("home.news", { tag: news.tag }) }}</h2>
      <button class="shrink-0 p-1 text-secondary hover:text-ivory" :aria-label="t('header.close')" @click="closeNews">
        <Icon name="close" :size="14" />
      </button>
    </div>
    <ReleaseNotes v-if="text" class="mt-1 [&_p>span:last-child]:line-clamp-2 [&_p]:leading-5" :text="text" />
    <button class="mt-1.5 self-start text-[13px] font-semibold text-gold-soft hover:text-ivory" @click="readAll">{{ t("home.newsAll") }}</button>
  </div>
</template>
