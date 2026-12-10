<script setup lang="ts">
import { reactive, ref, watch } from 'vue';
import { Loader2 } from 'lucide-vue-next';
import ArchitecturalModal from '@/components/primitives/ArchitecturalModal.vue';
import {
  createIndexer,
  updateIndexer,
  type FreeleechMode,
  type IndexerProtocol,
  type IndexerResponse,
} from '@/api/acquisition';
import { ApiClientError } from '@/lib/api';

const props = withDefaults(
  defineProps<{
    open: boolean;
    editing?: IndexerResponse | null;
  }>(),
  { editing: null },
);

const emit = defineEmits<{
  close: [];
  saved: [indexer: IndexerResponse];
}>();

const saving = ref(false);
const error = ref('');

const form = reactive({
  name: '',
  protocol: 'torznab' as IndexerProtocol,
  base_url: '',
  api_path: '/api',
  api_key: '',
  enabled: true,
  enable_rss: true,
  enable_automatic_search: true,
  enable_interactive_search: true,
  priority: 25,
  minimum_seeders: 1,
  freeleech_mode: 'none' as FreeleechMode,
  allow_insecure_tls: false,
});

watch(
  () => [props.open, props.editing] as const,
  ([isOpen, i]) => {
    if (!isOpen) return;
    error.value = '';
    if (i) {
      form.name = i.name;
      form.protocol = i.protocol;
      form.base_url = i.base_url;
      form.api_path = i.api_path;
      form.api_key = '';
      form.enabled = i.enabled;
      form.enable_rss = i.enable_rss;
      form.enable_automatic_search = i.enable_automatic_search;
      form.enable_interactive_search = i.enable_interactive_search;
      form.priority = i.priority;
      form.minimum_seeders = i.minimum_seeders;
      form.freeleech_mode = i.freeleech_mode;
      form.allow_insecure_tls = i.allow_insecure_tls;
    } else {
      form.name = '';
      form.protocol = 'torznab';
      form.base_url = '';
      form.api_path = '/api';
      form.api_key = '';
      form.enabled = true;
      form.enable_rss = true;
      form.enable_automatic_search = true;
      form.enable_interactive_search = true;
      form.priority = 25;
      form.minimum_seeders = 1;
      form.freeleech_mode = 'none';
      form.allow_insecure_tls = false;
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
    protocol: form.protocol,
    base_url: form.base_url.trim(),
    api_path: form.api_path.trim() || '/api',
    api_key: form.api_key.trim() || null,
    enabled: form.enabled,
    enable_rss: form.enable_rss,
    enable_automatic_search: form.enable_automatic_search,
    enable_interactive_search: form.enable_interactive_search,
    priority: form.priority,
    minimum_seeders: form.minimum_seeders,
    freeleech_mode: form.freeleech_mode,
    allow_insecure_tls: form.allow_insecure_tls,
  };
  try {
    const saved = props.editing
      ? await updateIndexer(String(props.editing.id), body)
      : await createIndexer(body);
    emit('saved', saved);
    emit('close');
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save indexer.';
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <ArchitecturalModal
    :open="open"
    :title="editing ? 'Edit Indexer' : 'Add Indexer'"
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
          <span class="micro-label">Protocol</span>
          <select v-model="form.protocol" class="field text-base sm:text-sm">
            <option value="torznab">Torznab</option>
            <option value="newznab">Newznab</option>
            <option value="torrent_rss">Torrent RSS</option>
          </select>
        </label>
      </div>
      <label class="block space-y-1">
        <span class="micro-label">Base URL</span>
        <input
          v-model="form.base_url"
          type="url"
          class="field font-mono text-base sm:text-sm"
          placeholder="https://prowlarr.local/1/"
          required
        />
      </label>
      <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
        <label class="block space-y-1">
          <span class="micro-label">API Path</span>
          <input v-model="form.api_path" type="text" class="field font-mono text-base sm:text-sm" />
        </label>
        <label class="block space-y-1">
          <span class="micro-label">API Key {{ editing ? '(leave blank to keep)' : '' }}</span>
          <input v-model="form.api_key" type="password" class="field font-mono text-base sm:text-sm" autocomplete="off" />
        </label>
      </div>
      <div class="grid grid-cols-2 gap-3">
        <label class="block space-y-1">
          <span class="micro-label">Priority</span>
          <input v-model.number="form.priority" type="number" class="field font-mono text-base sm:text-sm" />
        </label>
        <label class="block space-y-1">
          <span class="micro-label">Min Seeders</span>
          <input v-model.number="form.minimum_seeders" type="number" min="0" class="field font-mono text-base sm:text-sm" />
        </label>
      </div>
      <div class="flex flex-wrap gap-4 pt-1">
        <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
          <input v-model="form.enabled" type="checkbox" class="accent-[var(--accent)]" />
          <span>Enabled</span>
        </label>
        <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
          <input v-model="form.enable_rss" type="checkbox" class="accent-[var(--accent)]" />
          <span>RSS</span>
        </label>
        <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
          <input v-model="form.enable_automatic_search" type="checkbox" class="accent-[var(--accent)]" />
          <span>Auto Search</span>
        </label>
        <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
          <input v-model="form.enable_interactive_search" type="checkbox" class="accent-[var(--accent)]" />
          <span>Interactive</span>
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
