<script setup lang="ts">
import { onMounted, reactive, ref } from 'vue';
import {
  CheckCircle2,
  FlaskConical,
  Loader2,
  Pencil,
  Plus,
  RefreshCw,
  Trash2,
} from 'lucide-vue-next';
import ConfirmModal from '@/components/common/ConfirmModal.vue';
import ArchitecturalModal from '@/components/primitives/ArchitecturalModal.vue';
import {
  createMediaServer,
  deleteMediaServer,
  listMediaServers,
  refreshAllMediaServers,
  refreshMediaServer,
  testMediaServer,
  updateMediaServer,
  type MediaServerResponse,
  type MediaServerType,
} from '@/api/integrations';
import { ApiClientError } from '@/lib/api';

const loading = ref(true);
const error = ref('');
const feedback = ref('');
const servers = ref<MediaServerResponse[]>([]);
const busyId = ref<string | null>(null);
const refreshingAll = ref(false);

const modalOpen = ref(false);
const editId = ref<string | null>(null);
const saving = ref(false);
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

const deleteTarget = ref<MediaServerResponse | null>(null);
const deleting = ref(false);

async function load(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    servers.value = await listMediaServers();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load media servers.';
  } finally {
    loading.value = false;
  }
}

function openCreate(): void {
  editId.value = null;
  form.name = '';
  form.server_type = 'plex';
  form.base_url = '';
  form.api_token = '';
  form.enabled = true;
  form.allow_insecure_tls = false;
  form.notify_on_import = true;
  form.notify_on_upgrade = true;
  form.notify_on_rename = true;
  form.notify_on_delete = true;
  modalOpen.value = true;
}

function openEdit(s: MediaServerResponse): void {
  editId.value = String(s.id);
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
  modalOpen.value = true;
}

async function save(): Promise<void> {
  if (!form.name.trim() || !form.base_url.trim()) return;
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
    if (editId.value) await updateMediaServer(editId.value, body);
    else await createMediaServer(body);
    modalOpen.value = false;
    await load();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save media server.';
  } finally {
    saving.value = false;
  }
}

async function handleTest(s: MediaServerResponse): Promise<void> {
  busyId.value = String(s.id);
  error.value = '';
  feedback.value = '';
  try {
    const res = await testMediaServer(String(s.id));
    feedback.value = `Connected to ${res.server_name} (${res.server_version}) — ${res.libraries.length} libraries.`;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : `Connection failed for "${s.name}".`;
  } finally {
    busyId.value = null;
  }
}

async function handleRefresh(s: MediaServerResponse): Promise<void> {
  busyId.value = String(s.id);
  error.value = '';
  feedback.value = '';
  try {
    const res = await refreshMediaServer(String(s.id));
    feedback.value = `${res.server_name}: ${res.message}`;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : `Refresh failed for "${s.name}".`;
  } finally {
    busyId.value = null;
  }
}

async function handleRefreshAll(): Promise<void> {
  refreshingAll.value = true;
  error.value = '';
  feedback.value = '';
  try {
    const res = await refreshAllMediaServers();
    feedback.value = `Triggered refresh on ${res.length} media server(s).`;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Refresh all failed.';
  } finally {
    refreshingAll.value = false;
  }
}

async function confirmDelete(): Promise<void> {
  if (!deleteTarget.value) return;
  deleting.value = true;
  try {
    await deleteMediaServer(String(deleteTarget.value.id));
    deleteTarget.value = null;
    await load();
  } finally {
    deleting.value = false;
  }
}

onMounted(() => void load());
</script>

<template>
  <div class="space-y-4 max-w-5xl min-w-0">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <p class="text-sm text-muted">
        Connect Plex, Jellyfin, or Emby servers to trigger targeted library refreshes on import, upgrade, rename, or delete.
      </p>
      <div class="flex items-center gap-2 shrink-0">
        <button
          v-if="servers.length > 0"
          type="button"
          class="btn btn-sm"
          :disabled="refreshingAll"
          @click="handleRefreshAll"
        >
          <Loader2 v-if="refreshingAll" class="h-3.5 w-3.5 animate-spin" />
          <RefreshCw v-else class="h-3.5 w-3.5" />
          <span>Refresh All</span>
        </button>
        <button type="button" class="btn btn-primary" @click="openCreate">
          <Plus class="h-3.5 w-3.5" />
          <span>Add Media Server</span>
        </button>
      </div>
    </div>

    <div
      v-if="feedback"
      class="flex items-center gap-2 border border-ok/40 bg-ok-soft text-ok px-3.5 py-2 rounded-ui text-xs font-mono"
      role="status"
    >
      <CheckCircle2 class="h-4 w-4 shrink-0" />
      <span>{{ feedback }}</span>
    </div>
    <p v-if="error" class="alert alert-err" role="alert">{{ error }}</p>

    <div v-if="loading" class="py-12 text-center text-xs font-mono text-muted">Loading media servers…</div>
    <div
      v-else-if="servers.length === 0"
      class="border border-dashed border-border rounded-ui py-10 text-center text-sm text-muted"
    >
      No media servers connected yet.
    </div>
    <div v-else class="divide-y divide-border border border-border rounded-ui bg-card">
      <div
        v-for="s in servers"
        :key="String(s.id)"
        class="p-3.5 flex flex-col sm:flex-row sm:items-center justify-between gap-2 min-w-0"
      >
        <div class="min-w-0 space-y-0.5">
          <div class="flex flex-wrap items-center gap-2">
            <span class="text-sm font-semibold text-fg">{{ s.name }}</span>
            <span class="px-1.5 py-0.5 font-mono text-[10px] uppercase border border-border bg-obi text-muted rounded-chip">
              {{ s.server_type }}
            </span>
            <span v-if="s.server_version" class="font-mono text-[11px] text-muted">v{{ s.server_version }}</span>
          </div>
          <div class="font-mono text-xs text-muted break-all">{{ s.base_url }}</div>
          <div v-if="s.last_error" class="font-mono text-[11px] text-err break-words">{{ s.last_error }}</div>
        </div>

        <div class="flex items-center gap-1.5 shrink-0">
          <button type="button" class="btn btn-sm" :disabled="busyId === String(s.id)" @click="handleTest(s)">
            <FlaskConical class="h-3.5 w-3.5" />
            <span>Test</span>
          </button>
          <button type="button" class="btn btn-sm" :disabled="busyId === String(s.id)" @click="handleRefresh(s)">
            <RefreshCw class="h-3.5 w-3.5" />
            <span>Refresh</span>
          </button>
          <button type="button" class="btn btn-sm" @click="openEdit(s)">
            <Pencil class="h-3.5 w-3.5" />
          </button>
          <button type="button" class="btn btn-sm text-err" @click="deleteTarget = s">
            <Trash2 class="h-3.5 w-3.5" />
          </button>
        </div>
      </div>
    </div>

    <ArchitecturalModal
      :open="modalOpen"
      :title="editId ? 'Edit Media Server' : 'Add Media Server'"
      size="md"
      :busy="saving"
      @close="modalOpen = false"
    >
      <form class="space-y-3" @submit.prevent="save">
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
          <input v-model="form.base_url" type="url" class="field font-mono text-base sm:text-sm" placeholder="http://plex:32400" required />
        </label>
        <label class="block space-y-1">
          <span class="micro-label">API Token {{ editId ? '(leave blank to keep)' : '' }}</span>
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
      </form>
      <template #footer>
        <button type="button" class="btn" @click="modalOpen = false">Cancel</button>
        <button type="button" class="btn btn-primary" :disabled="saving" @click="save">Save</button>
      </template>
    </ArchitecturalModal>

    <ConfirmModal
      :open="Boolean(deleteTarget)"
      title="Delete Media Server"
      :message="deleteTarget ? `Remove '${deleteTarget.name}'?` : null"
      confirm-label="Delete"
      danger
      :busy="deleting"
      @close="deleteTarget = null"
      @confirm="confirmDelete"
    />
  </div>
</template>
