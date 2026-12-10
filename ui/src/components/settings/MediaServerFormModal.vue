<script setup lang="ts">
import { reactive, ref, watch } from 'vue';
import { Loader2 } from 'lucide-vue-next';
import ArchitecturalModal from '@/components/primitives/ArchitecturalModal.vue';
import {
  createMediaServer,
  updateMediaServer,
  type MediaServerResponse,
  type MediaServerType,
} from '@/api/integrations';
import { ApiClientError } from '@/lib/api';

const props = withDefaults(
  defineProps<{
    open: boolean;
    editing?: MediaServerResponse | null;
    initialType?: MediaServerType | null;
  }>(),
  { editing: null, initialType: null },
);

const emit = defineEmits<{
  close: [];
  saved: [server: MediaServerResponse];
}>();

const saving = ref(false);
const error = ref('');

const form = reactive({
  name: '',
  server_type: 'plex' as MediaServerType,
  base_url: '',
  api_token: '',
  enabled: true,
  allow_insecure_tls: false,
  notify_on_import: true,
  notify_on_upgrade: true,
  notify_on_rename: true,
  notify_on_delete: true,
});

watch(
  () => [props.open, props.editing, props.initialType] as const,
  ([isOpen, s, initType]) => {
    if (!isOpen) return;
    error.value = '';
    if (s) {
      form.name = s.name;
      form.server_type = s.server_type;
      form.base_url = s.base_url;
      form.api_token = '';
      form.enabled = s.enabled;
      form.allow_insecure_tls = s.allow_insecure_tls;
      form.notify_on_import = s.notify_on_import;
      form.notify_on_upgrade = s.notify_on_upgrade;
      form.notify_on_rename = s.notify_on_rename;
      form.notify_on_delete = s.notify_on_delete;
    } else {
      form.name = '';
      form.server_type = initType ?? 'plex';
      form.base_url = '';
      form.api_token = '';
      form.enabled = true;
      form.allow_insecure_tls = false;
      form.notify_on_import = true;
      form.notify_on_upgrade = true;
      form.notify_on_rename = true;
      form.notify_on_delete = true;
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
    server_type: form.server_type,
    base_url: form.base_url.trim(),
    api_token: form.api_token.trim() || null,
    enabled: form.enabled,
    allow_insecure_tls: form.allow_insecure_tls,
    notify_on_import: form.notify_on_import,
    notify_on_upgrade: form.notify_on_upgrade,
    notify_on_rename: form.notify_on_rename,
    notify_on_delete: form.notify_on_delete,
  };
  try {
    const saved = props.editing
      ? await updateMediaServer(String(props.editing.id), body)
      : await createMediaServer(body);
    emit('saved', saved);
    emit('close');
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save media server.';
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <ArchitecturalModal
    :open="open"
    :title="editing ? 'Edit Media Server' : 'Add Media Server'"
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
          <span class="micro-label">Server Type</span>
          <select v-model="form.server_type" class="field text-base sm:text-sm">
            <option value="plex">Plex</option>
            <option value="jellyfin">Jellyfin</option>
            <option value="emby">Emby</option>
          </select>
        </label>
      </div>
      <label class="block space-y-1">
        <span class="micro-label">Base URL</span>
        <input
          v-model="form.base_url"
          type="url"
          class="field font-mono text-base sm:text-sm"
          placeholder="http://plex:32400"
          required
        />
      </label>
      <label class="block space-y-1">
        <span class="micro-label">API Token {{ editing ? '(leave blank to keep)' : '' }}</span>
        <input v-model="form.api_token" type="password" class="field font-mono text-base sm:text-sm" autocomplete="off" />
      </label>
      <div class="grid grid-cols-2 gap-2 pt-1">
        <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
          <input v-model="form.enabled" type="checkbox" class="accent-[var(--accent)]" />
          <span>Enabled</span>
        </label>
        <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
          <input v-model="form.notify_on_import" type="checkbox" class="accent-[var(--accent)]" />
          <span>On Import</span>
        </label>
        <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
          <input v-model="form.notify_on_upgrade" type="checkbox" class="accent-[var(--accent)]" />
          <span>On Upgrade</span>
        </label>
        <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
          <input v-model="form.notify_on_rename" type="checkbox" class="accent-[var(--accent)]" />
          <span>On Rename</span>
        </label>
        <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
          <input v-model="form.notify_on_delete" type="checkbox" class="accent-[var(--accent)]" />
          <span>On Delete</span>
        </label>
        <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
          <input v-model="form.allow_insecure_tls" type="checkbox" class="accent-[var(--accent)]" />
          <span>Allow Insecure TLS</span>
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
