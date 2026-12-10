<script setup lang="ts">
import { onMounted, reactive, ref } from 'vue';
import { CheckCircle2, FlaskConical, Loader2, RefreshCw, Save } from 'lucide-vue-next';
import {
  getMetadataSettings,
  putMetadataSettings,
  syncAnimeMappings,
  testTmdb,
  testTvdb,
  testTvMaze,
} from '@/api/settings';
import { ApiClientError } from '@/lib/api';

const loading = ref(true);
const saving = ref(false);
const error = ref('');
const feedback = ref('');
const testing = ref<string | null>(null);

const hasTmdbKey = ref(false);
const hasTvdbKey = ref(false);
const hasTvdbPin = ref(false);

const form = reactive({
  tmdb_api_key: '',
  tvdb_api_key: '',
  tvdb_pin: '',
  language: 'en-US',
  region: 'US',
  prefer_english_titles: true,
  include_adult: false,
  default_episode_ordering: 'tmdb_aired',
  anime_mapping_sync_enabled: true,
});

async function load(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    const m = await getMetadataSettings();
    hasTmdbKey.value = m.has_tmdb_api_key;
    hasTvdbKey.value = m.has_tvdb_api_key;
    hasTvdbPin.value = m.has_tvdb_pin;
    form.language = m.language;
    form.region = m.region;
    form.prefer_english_titles = m.prefer_english_titles;
    form.include_adult = m.include_adult;
    form.default_episode_ordering = m.default_episode_ordering;
    form.anime_mapping_sync_enabled = m.anime_mapping_sync_enabled;
    form.tmdb_api_key = '';
    form.tvdb_api_key = '';
    form.tvdb_pin = '';
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load metadata settings.';
  } finally {
    loading.value = false;
  }
}

async function save(): Promise<void> {
  saving.value = true;
  error.value = '';
  feedback.value = '';
  try {
    const saved = await putMetadataSettings({
      language: form.language.trim() || 'en-US',
      region: form.region.trim() || 'US',
      prefer_english_titles: form.prefer_english_titles,
      include_adult: form.include_adult,
      default_episode_ordering: form.default_episode_ordering,
      anime_mapping_sync_enabled: form.anime_mapping_sync_enabled,
      tmdb_api_key: form.tmdb_api_key.trim() || undefined,
      tvdb_api_key: form.tvdb_api_key.trim() || undefined,
      tvdb_pin: form.tvdb_pin.trim() || undefined,
    });
    hasTmdbKey.value = saved.has_tmdb_api_key;
    hasTvdbKey.value = saved.has_tvdb_api_key;
    hasTvdbPin.value = saved.has_tvdb_pin;
    form.tmdb_api_key = '';
    form.tvdb_api_key = '';
    form.tvdb_pin = '';
    feedback.value = 'Metadata provider settings saved.';
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save metadata settings.';
  } finally {
    saving.value = false;
  }
}

async function runTest(provider: 'tmdb' | 'tvdb' | 'tvmaze'): Promise<void> {
  testing.value = provider;
  error.value = '';
  feedback.value = '';
  try {
    if (provider === 'tmdb') {
      const res = await testTmdb(form.tmdb_api_key.trim() ? { api_key: form.tmdb_api_key.trim() } : null);
      feedback.value = `TMDB OK (${res.latency_ms}ms).`;
    } else if (provider === 'tvdb') {
      const res = await testTvdb(
        form.tvdb_api_key.trim()
          ? { api_key: form.tvdb_api_key.trim(), pin: form.tvdb_pin.trim() || null }
          : null,
      );
      feedback.value = `TVDB OK (${res.mode}, ${res.latency_ms}ms).`;
    } else {
      const res = await testTvMaze();
      feedback.value = `TVMaze OK (${res.latency_ms}ms).`;
    }
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : `${provider.toUpperCase()} test failed.`;
  } finally {
    testing.value = null;
  }
}

async function handleSyncAnime(): Promise<void> {
  testing.value = 'anime';
  error.value = '';
  feedback.value = '';
  try {
    const res = await syncAnimeMappings();
    feedback.value = `Anime mapping sync queued (job #${res.job_id}).`;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Anime mapping sync failed.';
  } finally {
    testing.value = null;
  }
}

onMounted(() => void load());
</script>

<template>
  <div class="space-y-4 max-w-4xl min-w-0">
    <p class="text-sm text-muted">
      Configure TMDB, TVDB, TVMaze, and Anime ID mapping providers. API keys are encrypted at rest and never returned in plaintext.
    </p>

    <div
      v-if="feedback"
      class="flex items-center gap-2 border border-ok/40 bg-ok-soft text-ok px-3.5 py-2 rounded-ui text-xs font-mono"
      role="status"
    >
      <CheckCircle2 class="h-4 w-4 shrink-0" />
      <span>{{ feedback }}</span>
    </div>
    <p v-if="error" class="alert alert-err" role="alert">{{ error }}</p>

    <div v-if="loading" class="py-12 text-center text-xs font-mono text-muted">Loading metadata settings…</div>

    <form v-else class="border border-border bg-card rounded-ui overflow-hidden" @submit.prevent="save">
      <header class="border-b border-border bg-obi px-4 py-2.5">
        <span class="micro-label">METADATA PROVIDERS &amp; CREDENTIALS</span>
      </header>

      <div class="p-4 space-y-4">
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-4">
          <label class="block space-y-1">
            <span class="micro-label">
              TMDB API Key / Read Token
              <span v-if="hasTmdbKey" class="text-ok ml-1">(Configured)</span>
            </span>
            <input
              v-model="form.tmdb_api_key"
              type="password"
              class="field font-mono text-base sm:text-sm"
              :placeholder="hasTmdbKey ? '•••••••• (leave blank to keep)' : 'Enter TMDB v3 key or v4 token'"
              autocomplete="off"
            />
          </label>

          <label class="block space-y-1">
            <span class="micro-label">
              TVDB API Key (optional)
              <span v-if="hasTvdbKey" class="text-ok ml-1">(Configured)</span>
            </span>
            <input
              v-model="form.tvdb_api_key"
              type="password"
              class="field font-mono text-base sm:text-sm"
              :placeholder="hasTvdbKey ? '•••••••• (leave blank to keep)' : 'Enter TVDB v4 key'"
              autocomplete="off"
            />
          </label>
        </div>

        <div class="grid grid-cols-1 sm:grid-cols-3 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">TVDB Subscriber PIN</span>
            <input
              v-model="form.tvdb_pin"
              type="password"
              class="field font-mono text-base sm:text-sm"
              :placeholder="hasTvdbPin ? '••••••••' : 'Optional'"
              autocomplete="off"
            />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Metadata Language</span>
            <input v-model="form.language" type="text" class="field font-mono text-base sm:text-sm" />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Region</span>
            <input v-model="form.region" type="text" class="field font-mono text-base sm:text-sm" />
          </label>
        </div>

        <label class="block space-y-1 max-w-xs">
          <span class="micro-label">Default Episode Ordering</span>
          <select v-model="form.default_episode_ordering" class="field text-base sm:text-sm">
            <option value="tmdb_aired">TMDB Aired</option>
            <option value="tmdb_episode_group">TMDB Episode Group</option>
            <option value="absolute">Absolute</option>
            <option value="tvdb_aired">TVDB Aired</option>
          </select>
        </label>

        <div class="flex flex-wrap gap-4 pt-1">
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="form.prefer_english_titles" type="checkbox" class="accent-[var(--accent)]" />
            <span>Prefer English Titles</span>
          </label>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="form.include_adult" type="checkbox" class="accent-[var(--accent)]" />
            <span>Include Adult Content in Search</span>
          </label>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="form.anime_mapping_sync_enabled" type="checkbox" class="accent-[var(--accent)]" />
            <span>Auto-Sync Anime ID Mappings (Fribb)</span>
          </label>
        </div>

        <div class="flex flex-wrap items-center gap-2 pt-2 border-t border-border">
          <button type="button" class="btn btn-sm" :disabled="Boolean(testing)" @click="runTest('tmdb')">
            <FlaskConical class="h-3.5 w-3.5" />
            <span>Test TMDB</span>
          </button>
          <button type="button" class="btn btn-sm" :disabled="Boolean(testing)" @click="runTest('tvdb')">
            <FlaskConical class="h-3.5 w-3.5" />
            <span>Test TVDB</span>
          </button>
          <button type="button" class="btn btn-sm" :disabled="Boolean(testing)" @click="runTest('tvmaze')">
            <FlaskConical class="h-3.5 w-3.5" />
            <span>Test TVMaze</span>
          </button>
          <button type="button" class="btn btn-sm" :disabled="Boolean(testing)" @click="handleSyncAnime">
            <RefreshCw class="h-3.5 w-3.5" />
            <span>Sync Anime Mappings</span>
          </button>
        </div>
      </div>

      <footer class="border-t border-border bg-obi px-4 py-2.5 flex justify-end">
        <button type="submit" class="btn btn-primary" :disabled="saving">
          <Loader2 v-if="saving" class="h-3.5 w-3.5 animate-spin" />
          <Save v-else class="h-3.5 w-3.5" />
          <span>Save Metadata Settings</span>
        </button>
      </footer>
    </form>
  </div>
</template>
