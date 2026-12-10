<script setup lang="ts">
import { computed, onMounted, ref } from 'vue';
import { RouterLink } from 'vue-router';
import { ArrowRight, Check, Copy } from 'lucide-vue-next';
import { getGeneralSettings } from '@/api/settings';

const publicUrl = ref('');
const copiedKey = ref<string | null>(null);

const baseOrigin = computed(() => {
  const configured = publicUrl.value.trim().replace(/\/+$/, '');
  if (configured) return configured;
  return typeof window !== 'undefined' ? window.location.origin : 'http://localhost:8989';
});

const endpoints = computed(() => [
  {
    key: 'radarr',
    app: 'Radarr v3 Shim (Jellyseerr / Overseerr / Bazarr / Prowlarr)',
    url: `${baseOrigin.value}/arr/radarr`,
    note: 'Authenticate with a Marquee API key via X-Api-Key header.',
  },
  {
    key: 'sonarr',
    app: 'Sonarr v3 Shim (Jellyseerr / Overseerr / Bazarr / Prowlarr)',
    url: `${baseOrigin.value}/arr/sonarr`,
    note: 'Scoped strictly to TV & Anime libraries.',
  },
  {
    key: 'generic',
    app: 'Unified *arr v3 Base',
    url: `${baseOrigin.value}/api/v3`,
    note: 'Direct v3 endpoint for Homepage widgets and generic Arr clients.',
  },
]);

async function copyUrl(key: string, url: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(url);
    copiedKey.value = key;
    setTimeout(() => (copiedKey.value = null), 2000);
  } catch {
    // Ignore clipboard failure
  }
}

onMounted(() => {
  void getGeneralSettings()
    .then((g) => (publicUrl.value = g.public_url))
    .catch(() => {});
});
</script>

<template>
  <div class="space-y-5 max-w-4xl min-w-0">
    <p class="text-sm text-muted">
      Connect external apps (Jellyseerr, Overseerr, Bazarr, Prowlarr, Homepage, Cross-Seed) using Marquee's built-in *arr v3 compatibility shims and webhook notifications.
    </p>

    <section class="border border-border bg-card rounded-ui overflow-hidden">
      <header class="flex items-center justify-between gap-2 border-b border-border bg-obi px-4 py-2.5">
        <span class="micro-label">*ARR V3 COMPATIBILITY ENDPOINTS</span>
        <RouterLink to="/settings/security" class="inline-flex items-center gap-1 font-mono text-xs text-accent hover:underline">
          <span>Manage API Keys</span>
          <ArrowRight class="h-3 w-3" />
        </RouterLink>
      </header>

      <div class="divide-y divide-border">
        <div
          v-for="ep in endpoints"
          :key="ep.key"
          class="p-4 flex flex-col sm:flex-row sm:items-center justify-between gap-3 min-w-0"
        >
          <div class="min-w-0 space-y-1">
            <div class="text-sm font-semibold text-fg">{{ ep.app }}</div>
            <div class="font-mono text-xs text-accent break-all">{{ ep.url }}</div>
            <div class="text-xs text-muted">{{ ep.note }}</div>
          </div>
          <button type="button" class="btn btn-sm shrink-0" @click="copyUrl(ep.key, ep.url)">
            <Check v-if="copiedKey === ep.key" class="h-3.5 w-3.5 text-ok" />
            <Copy v-else class="h-3.5 w-3.5" />
            <span>{{ copiedKey === ep.key ? 'Copied' : 'Copy URL' }}</span>
          </button>
        </div>
      </div>
    </section>

    <section class="border border-border bg-card rounded-ui p-4 flex flex-col sm:flex-row sm:items-center justify-between gap-3">
      <div class="space-y-1">
        <div class="text-sm font-semibold text-fg">Cross-Seed &amp; Custom Webhooks</div>
        <p class="text-xs text-muted">
          Configure signed HTTP webhooks in Notifications to trigger cross-seed or external automation on import and upgrade events.
        </p>
      </div>
      <RouterLink to="/settings/notifications" class="btn btn-sm shrink-0">
        <span>Open Notifications</span>
        <ArrowRight class="h-3 w-3" />
      </RouterLink>
    </section>
  </div>
</template>
