<script setup lang="ts">
defineProps<{ size?: "sm" | "lg" }>();
</script>

<template>
  <span
    class="font-display inline-flex items-baseline leading-none tracking-[0.03em] uppercase"
    :class="size === 'lg' ? 'text-[40px]' : 'text-[19px]'"
  >
    <span class="font-extrabold text-ivory">Vectra</span>
    <span class="font-extrabold text-gold">Seco</span>
  </span>
</template>
