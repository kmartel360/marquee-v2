import { reactive, ref } from 'vue';
import {
  getMetadataSettings,
  putMetadataSettings,
  syncAnimeMappings,
  testTmdb,
  testTvMaze,
  testTvdb,
} from '@/api/settings';
import { ApiClientError } from '@/lib/api';

/**
 * Shared metadata provider settings state & actions used by both
 * `MetadataSettingsView.vue` and the guided `SetupView.vue` wizard.
 */
export function useMetadataSettingsForm() {
  const loading = ref(false);
  const saving = ref(false);
  const testing = ref<string | null>(null);
  const error = ref('');
  const feedback = ref('');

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

  async function save(): Promise<boolean> {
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
      return true;
    } catch (err) {
      error.value = err instanceof ApiClientError ? err.message : 'Failed to save metadata settings.';
      return false;
    } finally {
      saving.value = false;
    }
  }

  async function runTest(provider: 'tmdb' | 'tvdb' | 'tvmaze'): Promise<boolean> {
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
      return true;
    } catch (err) {
      error.value = err instanceof ApiClientError ? err.message : `${provider.toUpperCase()} test failed.`;
      return false;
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

  return {
    loading,
    saving,
    testing,
    error,
    feedback,
    hasTmdbKey,
    hasTvdbKey,
    hasTvdbPin,
    form,
    load,
    save,
    runTest,
    handleSyncAnime,
  };
}
