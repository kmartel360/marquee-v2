<script setup lang="ts">
import { computed } from 'vue';
import { useRoute } from 'vue-router';
import { Palette } from 'lucide-vue-next';
import { useI18n } from 'vue-i18n';

const { t } = useI18n();
const route = useRoute();

const targetPhase = computed(() => {
  const metaPhase = route.meta?.phase;
  return typeof metaPhase === 'string' || typeof metaPhase === 'number' ? String(metaPhase) : '2';
});
</script>

<template>
  <div class="mx-auto max-w-3xl">
    <div class="border border-border bg-card rounded-ui overflow-hidden">
      <div class="flex items-center justify-between border-b border-border bg-obi px-4 py-2.5">
        <span class="micro-label">{{ t('placeholder.phaseNotice', { phase: targetPhase }) }}</span>
        <span class="font-mono text-[11px] text-muted">{{ route.path }}</span>
      </div>
      <div class="p-5 space-y-4">
        <p class="text-sm text-muted">
          {{ t('placeholder.description', { route: route.path, phase: targetPhase }) }}
        </p>
        <div>
          <router-link
            to="/account/appearance"
            class="inline-flex h-10 sm:h-9 items-center gap-2 bg-accent px-3.5 text-xs font-semibold text-accent-fg rounded-ui"
          >
            <Palette class="h-3.5 w-3.5" />
            <span>{{ t('placeholder.goAppearance') }}</span>
          </router-link>
        </div>
      </div>
    </div>
  </div>
</template>
