<script setup lang="ts">
defineProps<{ title: string; body: string }>();
</script>

<template>
  <div class="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-4 py-3.5">
    <div>
      <p class="text-[15px] font-semibold text-ivory">{{ title }}</p>
      <p class="mt-1 max-w-[38rem] text-[13px] leading-5 text-secondary">{{ body }}</p>
    </div>
    <div class="flex max-w-[420px] justify-end">
      <slot />
    </div>
  </div>
</template>
