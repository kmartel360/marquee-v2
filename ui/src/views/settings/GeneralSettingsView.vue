<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue';
import { CheckCircle2, Loader2, Save } from 'lucide-vue-next';
import {
  getAutomationSettings,
  getGeneralSettings,
  putAutomationSettings,
  putGeneralSettings,
} from '@/api/settings';
import { ApiClientError } from '@/lib/api';

const loading = ref(true);
const savingGeneral = ref(false);
const savingAutomation = ref(false);
const error = ref('');
const feedback = ref('');

const general = reactive({
  instance_name: 'Marquee',
  public_url: '',
  timezone: 'UTC',
  language: 'en',
  log_level: 'info',
  analytics_enabled: false,
});

const automation = reactive({
  rss_sync_interval_minutes: 15,
  missing_upgrade_sweep_interval_minutes: 60,
  cdh_interval_seconds: 30,
  max_concurrent_downloads: 5,
  auto_search_on_add: true,
  auto_blocklist_on_failure: true,
  bad_groups_enabled: true,
  seadex_enabled: true,
  seadex_best_bonus: 3000,
  seadex_preferred_bonus: 1500,
});

const effectiveOrigin = computed(() => {
  const configured = general.public_url.trim().replace(/\/+$/, '');
  if (configured) return configured;
  return typeof window !== 'undefined' ? window.location.origin : 'http://localhost:8989';
});

async function load(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    const [g, a] = await Promise.all([getGeneralSettings(), getAutomationSettings()]);
    Object.assign(general, g);
    Object.assign(automation, a);
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load general settings.';
  } finally {
    loading.value = false;
  }
}

async function saveGeneral(): Promise<void> {
  savingGeneral.value = true;
  error.value = '';
  feedback.value = '';
  try {
    const saved = await putGeneralSettings({ ...general });
    Object.assign(general, saved);
    feedback.value = 'General & network settings saved.';
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save general settings.';
  } finally {
    savingGeneral.value = false;
  }
}

async function saveAutomation(): Promise<void> {
  savingAutomation.value = true;
  error.value = '';
  feedback.value = '';
  try {
    const saved = await putAutomationSettings({ ...automation });
    Object.assign(automation, saved);
    feedback.value = 'Automation settings saved.';
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save automation settings.';
  } finally {
    savingAutomation.value = false;
  }
}

onMounted(() => void load());
</script>

<template>
  <div class="space-y-5 max-w-4xl min-w-0">
    <p class="text-sm text-muted">
      Instance identity, public reverse-proxy URL, callback diagnostics, and background automation intervals.
    </p>

    <div
      v-if="feedback"
      class="flex items-center gap-2 border border-ok/40 bg-ok-soft text-ok px-3.5 py-2.5 rounded-ui text-xs font-mono"
      role="status"
    >
      <CheckCircle2 class="h-4 w-4 shrink-0" />
      <span>{{ feedback }}</span>
    </div>
    <p v-if="error" class="alert alert-err" role="alert">{{ error }}</p>

    <div v-if="loading" class="py-12 flex items-center justify-center gap-2 text-muted font-mono text-xs">
      <Loader2 class="h-5 w-5 animate-spin text-accent" />
      <span>Loading settings…</span>
    </div>

    <template v-else>
      <!-- Instance & Network URLs -->
      <form
        class="border border-border bg-card rounded-ui overflow-hidden"
        @submit.prevent="saveGeneral"
      >
        <header class="border-b border-border bg-obi px-4 py-2.5">
          <span class="micro-label">INSTANCE &amp; PUBLIC URL</span>
        </header>

        <div class="p-4 space-y-4">
          <div class="grid grid-cols-1 sm:grid-cols-2 gap-4">
            <label class="block space-y-1">
              <span class="micro-label">Instance Name</span>
              <input v-model="general.instance_name" type="text" class="field text-base sm:text-sm" required />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Public URL (Reverse Proxy / Subpath)</span>
              <input
                v-model="general.public_url"
                type="url"
                class="field font-mono text-base sm:text-sm"
                placeholder="https://marquee.example.com"
              />
            </label>
          </div>

          <div class="grid grid-cols-1 sm:grid-cols-3 gap-4">
            <label class="block space-y-1">
              <span class="micro-label">Timezone</span>
              <input v-model="general.timezone" type="text" class="field font-mono text-base sm:text-sm" />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Default Language</span>
              <input v-model="general.language" type="text" class="field font-mono text-base sm:text-sm" />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Log Level</span>
              <select v-model="general.log_level" class="field text-base sm:text-sm">
                <option value="error">error</option>
                <option value="warn">warn</option>
                <option value="info">info</option>
                <option value="debug">debug</option>
                <option value="trace">trace</option>
              </select>
            </label>
          </div>

          <!-- Derived Callback Endpoints -->
          <div class="border border-border bg-bg rounded-ui p-3 space-y-1.5 font-mono text-xs">
            <div class="micro-label text-[10px]">DERIVED ENDPOINTS</div>
            <div class="flex flex-col sm:flex-row sm:items-center justify-between gap-1">
              <span class="text-muted">OIDC Redirect URI</span>
              <span class="text-fg break-all">{{ effectiveOrigin }}/auth/oidc/callback</span>
            </div>
            <div class="flex flex-col sm:flex-row sm:items-center justify-between gap-1">
              <span class="text-muted">*arr v3 Shim Base</span>
              <span class="text-fg break-all">{{ effectiveOrigin }}/api/v3</span>
            </div>
          </div>
        </div>

        <footer class="border-t border-border bg-obi px-4 py-2.5 flex justify-end">
          <button type="submit" class="btn btn-primary" :disabled="savingGeneral">
            <Loader2 v-if="savingGeneral" class="h-3.5 w-3.5 animate-spin" />
            <Save v-else class="h-3.5 w-3.5" />
            <span>Save General Settings</span>
          </button>
        </footer>
      </form>

      <!-- Automation & Acquisition Defaults -->
      <form
        class="border border-border bg-card rounded-ui overflow-hidden"
        @submit.prevent="saveAutomation"
      >
        <header class="border-b border-border bg-obi px-4 py-2.5">
          <span class="micro-label">AUTOMATION &amp; SCORING DEFAULTS</span>
        </header>

        <div class="p-4 space-y-4">
          <div class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-3">
            <label class="block space-y-1">
              <span class="micro-label">RSS Sync (min)</span>
              <input v-model.number="automation.rss_sync_interval_minutes" type="number" min="5" class="field font-mono text-base sm:text-sm" />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Sweep Interval (min)</span>
              <input v-model.number="automation.missing_upgrade_sweep_interval_minutes" type="number" min="10" class="field font-mono text-base sm:text-sm" />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">CDH Poll (sec)</span>
              <input v-model.number="automation.cdh_interval_seconds" type="number" min="10" class="field font-mono text-base sm:text-sm" />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Max Concurrent DLs</span>
              <input v-model.number="automation.max_concurrent_downloads" type="number" min="1" class="field font-mono text-base sm:text-sm" />
            </label>
          </div>

          <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <label class="block space-y-1">
              <span class="micro-label">SeaDex Best Bonus</span>
              <input v-model.number="automation.seadex_best_bonus" type="number" class="field font-mono text-base sm:text-sm" />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">SeaDex Alt Bonus</span>
              <input v-model.number="automation.seadex_preferred_bonus" type="number" class="field font-mono text-base sm:text-sm" />
            </label>
          </div>

          <div class="grid grid-cols-1 sm:grid-cols-2 gap-2.5 pt-1">
            <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
              <input v-model="automation.auto_search_on_add" type="checkbox" class="accent-[var(--accent)]" />
              <span>Automatically search when adding new titles</span>
            </label>
            <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
              <input v-model="automation.auto_blocklist_on_failure" type="checkbox" class="accent-[var(--accent)]" />
              <span>Auto-blocklist failed downloads</span>
            </label>
            <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
              <input v-model="automation.bad_groups_enabled" type="checkbox" class="accent-[var(--accent)]" />
              <span>Enable Community Bad Groups filter</span>
            </label>
            <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
              <input v-model="automation.seadex_enabled" type="checkbox" class="accent-[var(--accent)]" />
              <span>Enable SeaDex anime release scoring</span>
            </label>
          </div>
        </div>

        <footer class="border-t border-border bg-obi px-4 py-2.5 flex justify-end">
          <button type="submit" class="btn btn-primary" :disabled="savingAutomation">
            <Loader2 v-if="savingAutomation" class="h-3.5 w-3.5 animate-spin" />
            <Save v-else class="h-3.5 w-3.5" />
            <span>Save Automation</span>
          </button>
        </footer>
      </form>
    </template>
  </div>
</template>
