<script setup lang="ts">
import mark from "../assets/vectraseco-mark.png";

defineProps<{ size?: number }>();
</script>

<template>
  <img
    :src="mark"
    :width="size ?? 22"
    :height="size ?? 22"
    alt=""
    draggable="false"
    class="pointer-events-none object-contain"
  />
</template>
