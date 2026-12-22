<script setup lang="ts">
import { computed } from "vue";

const props = defineProps<{ model: "x" | "s"; active: boolean }>();

/** Line, front, side and top. */
const paint = computed(() =>
  props.active
    ? { line: "#210a3a", front: "#ff7aa6", side: "#e02f6d", top: "#ffa3c1" }
    : { line: "#d3bfe0", front: "#42206a", side: "#2a0f47", top: "#57307f" },
);
/** The nine vents on top of the Series X. */
const vents = [0, 1, 2].flatMap((row) => [0, 1, 2].map((dot) => [36 + (row + dot) * 7, 27 + row * 3.7 - dot * 2.5]));
</script>

<template>
  <svg
    viewBox="14 12 72 126"
    width="58"
    height="102"
    aria-hidden="true"
    class="shrink-0"
    :stroke="paint.line"
    stroke-width="1.6"
    stroke-linejoin="round"
  >
    <template v-if="model === 'x'">
      <path d="M18 28 50 40v94L18 120z" :fill="paint.front" />
      <path d="M50 40l32-12v92l-32 14z" :fill="paint.side" />
      <path d="M18 28 50 16l32 12-32 12z" :fill="paint.top" />
      <g :fill="paint.line" stroke="none">
        <circle v-for="[x, y] in vents" :key="`${x} ${y}`" :cx="x" :cy="y" r="1.6" />
      </g>
      <path d="M56 52v56" fill="none" />
    </template>
    <template v-else>
      <path d="M24 24 66 40v96L24 118z" :fill="paint.front" />
      <path d="M66 40l12-6v96l-12 6z" :fill="paint.side" />
      <path d="M24 24l12-6 42 16-12 6z" :fill="paint.top" />
      <ellipse cx="45" cy="66" rx="14" ry="19" fill="#210a3a" />
      <circle cx="72" cy="52" r="1.8" :fill="paint.line" />
    </template>
  </svg>
</template>
