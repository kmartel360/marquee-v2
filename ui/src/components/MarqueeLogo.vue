<script setup lang="ts">
import { useI18n } from 'vue-i18n';

withDefaults(
  defineProps<{
    showWordmark?: boolean;
    compact?: boolean;
  }>(),
  {
    showWordmark: true,
    compact: false,
  },
);

const { t } = useI18n();
</script>

<template>
  <div class="inline-flex items-center gap-2.5 min-w-0">
    <span
      class="flex shrink-0 items-center justify-center font-mono font-bold bg-accent text-accent-fg rounded-ui"
      :class="compact ? 'h-7 w-7 text-xs' : 'h-6 w-6 text-xs'"
      aria-hidden="true"
    >
      M
    </span>
    <span
      v-if="showWordmark"
      class="font-mono text-xs font-semibold tracking-[0.18em] uppercase text-rail-fg truncate"
    >
      {{ t('app.name') }}
    </span>
  </div>
</template>
