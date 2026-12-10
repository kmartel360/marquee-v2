<script setup lang="ts">
import { reactive, ref, watch } from 'vue';
import { Loader2 } from 'lucide-vue-next';
import ArchitecturalModal from '@/components/primitives/ArchitecturalModal.vue';
import {
  createDownloadClient,
  updateDownloadClient,
  type DownloadClientResponse,
  type DownloadClientType,
} from '@/api/acquisition';
import { ApiClientError } from '@/lib/api';

const props = withDefaults(
  defineProps<{
    open: boolean;
    editing?: DownloadClientResponse | null;
    initialType?: DownloadClientType | null;
  }>(),
  { editing: null, initialType: null },
);

const emit = defineEmits<{
  close: [];
  saved: [client: DownloadClientResponse];
}>();

const saving = ref(false);
const error = ref('');

const form = reactive({
  name: '',
  client_type: 'qbittorrent' as DownloadClientType,
  base_url: '',
  username: '',
  secret: '',
  category_movies: 'movies',
  category_tv: 'tv',
  category_anime: 'anime',
  priority: 1,
  enabled: true,
  remove_completed: true,
  remove_failed: true,
  ignore_tls_errors: false,
});

watch(
  () => [props.open, props.editing, props.initialType] as const,
  ([isOpen, c, initType]) => {
    if (!isOpen) return;
    error.value = '';
    if (c) {
      form.name = c.name;
      form.client_type = c.client_type;
      form.base_url = c.base_url;
      form.username = c.username ?? '';
      form.secret = '';
      form.category_movies = c.category_movies;
      form.category_tv = c.category_tv;
      form.category_anime = c.category_anime;
      form.priority = c.priority;
      form.enabled = c.enabled;
      form.remove_completed = c.remove_completed;
      form.remove_failed = c.remove_failed;
      form.ignore_tls_errors = c.ignore_tls_errors;
    } else {
      form.name = '';
      form.client_type = initType ?? 'qbittorrent';
      form.base_url = '';
      form.username = '';
      form.secret = '';
      form.category_movies = 'movies';
      form.category_tv = 'tv';
      form.category_anime = 'anime';
      form.priority = 1;
      form.enabled = true;
      form.remove_completed = true;
      form.remove_failed = true;
      form.ignore_tls_errors = false;
    }
  },
  { immediate: true },
);

async function submit(): Promise<void> {
  if (!form.name.trim() || !form.base_url.trim()) {
    error.value = 'Name and Base URL are required.';
    return;
  }
  saving.value = true;
  error.value = '';
  const body = {
    name: form.name.trim(),
    client_type: form.client_type,
    base_url: form.base_url.trim(),
    username: form.username.trim() || null,
    secret: form.secret.trim() || null,
    category_movies: form.category_movies.trim() || 'movies',
    category_tv: form.category_tv.trim() || 'tv',
    category_anime: form.category_anime.trim() || 'anime',
    priority: form.priority,
    enabled: form.enabled,
    remove_completed: form.remove_completed,
    remove_failed: form.remove_failed,
    ignore_tls_errors: form.ignore_tls_errors,
  };
  try {
    const saved = props.editing
      ? await updateDownloadClient(String(props.editing.id), body)
      : await createDownloadClient(body);
    emit('saved', saved);
    emit('close');
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save download client.';
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <ArchitecturalModal
    :open="open"
    :title="editing ? 'Edit Download Client' : 'Add Download Client'"
    size="md"
    :busy="saving"
    @close="emit('close')"
  >
    <form class="space-y-3" @submit.prevent="submit">
      <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
        <label class="block space-y-1">
          <span class="micro-label">Name</span>
          <input v-model="form.name" type="text" class="field text-base sm:text-sm" required />
        </label>
        <label class="block space-y-1">
          <span class="micro-label">Client Type</span>
          <select v-model="form.client_type" class="field text-base sm:text-sm">
            <option value="qbittorrent">qBittorrent</option>
            <option value="transmission">Transmission</option>
            <option value="deluge">Deluge</option>
            <option value="rtorrent">rTorrent</option>
            <option value="sabnzbd">SABnzbd</option>
            <option value="nzbget">NZBGet</option>
            <option value="torrent_blackhole">Torrent Blackhole</option>
            <option value="usenet_blackhole">Usenet Blackhole</option>
          </select>
        </label>
      </div>
      <label class="block space-y-1">
        <span class="micro-label">Base URL</span>
        <input
          v-model="form.base_url"
          type="url"
          class="field font-mono text-base sm:text-sm"
          placeholder="http://qbittorrent:8080"
          required
        />
      </label>
      <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
        <label class="block space-y-1">
          <span class="micro-label">Username</span>
          <input v-model="form.username" type="text" class="field text-base sm:text-sm" />
        </label>
        <label class="block space-y-1">
          <span class="micro-label">Password / API Key {{ editing ? '(leave blank to keep)' : '' }}</span>
          <input v-model="form.secret" type="password" class="field font-mono text-base sm:text-sm" autocomplete="off" />
        </label>
      </div>
      <div class="grid grid-cols-3 gap-2">
        <label class="block space-y-1">
          <span class="micro-label">Movies Cat</span>
          <input v-model="form.category_movies" type="text" class="field font-mono text-base sm:text-sm" />
        </label>
        <label class="block space-y-1">
          <span class="micro-label">TV Cat</span>
          <input v-model="form.category_tv" type="text" class="field font-mono text-base sm:text-sm" />
        </label>
        <label class="block space-y-1">
          <span class="micro-label">Anime Cat</span>
          <input v-model="form.category_anime" type="text" class="field font-mono text-base sm:text-sm" />
        </label>
      </div>
      <div class="flex flex-wrap gap-4 pt-1">
        <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
          <input v-model="form.enabled" type="checkbox" class="accent-[var(--accent)]" />
          <span>Enabled</span>
        </label>
        <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
          <input v-model="form.remove_completed" type="checkbox" class="accent-[var(--accent)]" />
          <span>Remove Completed</span>
        </label>
        <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
          <input v-model="form.remove_failed" type="checkbox" class="accent-[var(--accent)]" />
          <span>Remove Failed</span>
        </label>
      </div>

      <p v-if="error" class="alert alert-err" role="alert">{{ error }}</p>
    </form>

    <template #footer>
      <button type="button" class="btn" :disabled="saving" @click="emit('close')">Cancel</button>
      <button type="button" class="btn btn-primary" :disabled="saving" @click="submit">
        <Loader2 v-if="saving" class="h-3.5 w-3.5 animate-spin" />
        <span>Save</span>
      </button>
    </template>
  </ArchitecturalModal>
</template>
