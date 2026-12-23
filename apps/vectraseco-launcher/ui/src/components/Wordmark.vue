<script setup lang="ts">
defineProps<{ size?: "sm" | "lg" }>();
</script>

<template>
  <span class="font-display whitespace-nowrap leading-none text-ivory" :class="size === 'lg' ? 'text-[46px]' : 'text-[22px]'">VectraSeco</span>
</template>
