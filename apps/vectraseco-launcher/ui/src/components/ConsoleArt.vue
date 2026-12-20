<script setup lang="ts">
defineProps<{ model: "x" | "s"; active: boolean }>();
</script>

<template>
  <svg
    viewBox="0 0 100 140"
    width="86"
    height="120"
    aria-hidden="true"
    class="shrink-0 transition-[filter,color,opacity] duration-150"
    :class="
      active
        ? 'text-gold opacity-100 drop-shadow-[0_0_12px_rgba(255,94,156,0.52)]'
        : 'text-secondary opacity-55 group-hover:opacity-85'
    "
    stroke="currentColor"
    :stroke-width="active ? 1.4 : 1.1"
    stroke-linejoin="round"
  >
    <template v-if="model === 'x'">
      <path d="M18 28 50 40v94L18 120z" :fill="active ? '#271a40' : '#1b122d'" />
      <path d="M50 40l32-12v92l-32 14z" :fill="active ? '#181028' : '#120b1f'" />
      <path d="M18 28 50 16l32 12-32 12z" :fill="active ? '#372657' : '#261b3d'" />
      <g fill="currentColor" stroke="none">
        <circle v-for="dot in 5" :key="`a${dot}`" :cx="30 + dot * 6" :cy="30 - dot * 2.2" r="1.4" />
        <circle v-for="dot in 5" :key="`b${dot}`" :cx="34 + dot * 6" :cy="33 - dot * 2.2" r="1.4" />
        <circle v-for="dot in 5" :key="`c${dot}`" :cx="38 + dot * 6" :cy="36 - dot * 2.2" r="1.4" />
        <circle cx="42" cy="47" r="2.2" />
      </g>
      <path d="M56 52v56" fill="none" />
    </template>
    <template v-else>
      <path d="M24 24 66 40v96L24 118z" :fill="active ? '#271a40' : '#1b122d'" />
      <path d="M66 40l12-6v96l-12 6z" :fill="active ? '#181028' : '#120b1f'" />
      <path d="M24 24l12-6 42 16-12 6z" :fill="active ? '#372657' : '#261b3d'" />
      <ellipse cx="45" cy="60" rx="15" ry="19" fill="#0b0714" />
      <circle cx="72" cy="52" r="1.8" fill="currentColor" />
      <path d="M72 62v10" fill="none" />
    </template>
  </svg>
</template>
