<script setup lang="ts">
import { computed } from "vue";

/** Headings, list items and paragraphs of a release body, all as plain text. */
const props = defineProps<{ text: string }>();

const lines = computed(() =>
  props.text.split(/\r?\n/).map((raw) => {
    const text = raw.replace(/\*\*|__|`/g, "").replace(/\[([^\]]*)\]\([^)]*\)/g, "$1");
    const heading = /^\s*#{1,6}\s+(.*)$/.exec(text);
    if (heading) return { kind: "heading", text: heading[1] };
    const item = /^\s*[-*+]\s+(.*)$/.exec(text);
    if (item) return { kind: "item", text: item[1] };
    return { kind: text.trim() ? "text" : "gap", text };
  }),
);
</script>

<template>
  <div class="notes text-[12px] leading-6 text-secondary">
    <template v-for="(line, index) in lines" :key="index">
      <h3 v-if="line.kind === 'heading'" class="mt-3 text-[13px] font-semibold text-ivory">{{ line.text }}</h3>
      <p v-else-if="line.kind === 'item'" class="flex gap-2">
        <span class="text-gold">•</span>
        <span>{{ line.text }}</span>
      </p>
      <div v-else-if="line.kind === 'gap'" class="h-2" />
      <p v-else>{{ line.text }}</p>
    </template>
  </div>
</template>
