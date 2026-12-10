<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue';
import {
  CheckCircle2,
  FlaskConical,
  Loader2,
  Pencil,
  Plus,
  Trash2,
} from 'lucide-vue-next';
import ConfirmModal from '@/components/common/ConfirmModal.vue';
import ArchitecturalModal from '@/components/primitives/ArchitecturalModal.vue';
import PageTabs from '@/components/primitives/PageTabs.vue';
import {
  createDownloadClient,
  createRemotePathMapping,
  deleteDownloadClient,
  deleteRemotePathMapping,
  listDownloadClients,
  listRemotePathMappings,
  testDownloadClient,
  updateDownloadClient,
  type DownloadClientResponse,
  type DownloadClientType,
  type RemotePathMappingResponse,
} from '@/api/acquisition';
import { ApiClientError } from '@/lib/api';

const activeTab = ref<'clients' | 'mappings'>('clients');
const loading = ref(true);
const error = ref('');
const feedback = ref('');

const clients = ref<DownloadClientResponse[]>([]);
const mappings = ref<RemotePathMappingResponse[]>([]);
const testingId = ref<string | null>(null);

// Client modal
const clientModalOpen = ref(false);
const clientEditId = ref<string | null>(null);
const savingClient = ref(false);
const clientForm = reactive({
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

// Mapping form
const mappingForm = reactive({
  host: '',
  remote_path: '',
  local_path: '',
});
const savingMapping = ref(false);

const deleteTarget = ref<{ kind: 'client' | 'mapping'; id: string; label: string } | null>(null);
const deleting = ref(false);

const tabs = computed(() => [
  { id: 'clients', label: 'Download Clients', count: clients.value.length },
  { id: 'mappings', label: 'Remote Path Mappings', count: mappings.value.length },
]);

async function loadAll(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    const [c, m] = await Promise.all([listDownloadClients(), listRemotePathMappings()]);
    clients.value = c;
    mappings.value = m;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load download clients.';
  } finally {
    loading.value = false;
  }
}

function openCreateClient(): void {
  clientEditId.value = null;
  clientForm.name = '';
  clientForm.client_type = 'qbittorrent';
  clientForm.base_url = '';
  clientForm.username = '';
  clientForm.secret = '';
  clientForm.category_movies = 'movies';
  clientForm.category_tv = 'tv';
  clientForm.category_anime = 'anime';
  clientForm.priority = 1;
  clientForm.enabled = true;
  clientForm.remove_completed = true;
  clientForm.remove_failed = true;
  clientForm.ignore_tls_errors = false;
  clientModalOpen.value = true;
}

function openEditClient(c: DownloadClientResponse): void {
  clientEditId.value = String(c.id);
  clientForm.name = c.name;
  clientForm.client_type = c.client_type;
  clientForm.base_url = c.base_url;
  clientForm.username = c.username ?? '';
  clientForm.secret = '';
  clientForm.category_movies = c.category_movies;
  clientForm.category_tv = c.category_tv;
  clientForm.category_anime = c.category_anime;
  clientForm.priority = c.priority;
  clientForm.enabled = c.enabled;
  clientForm.remove_completed = c.remove_completed;
  clientForm.remove_failed = c.remove_failed;
  clientForm.ignore_tls_errors = c.ignore_tls_errors;
  clientModalOpen.value = true;
}

async function saveClient(): Promise<void> {
  if (!clientForm.name.trim() || !clientForm.base_url.trim()) return;
  savingClient.value = true;
  error.value = '';
  const body = {
    name: clientForm.name.trim(),
    client_type: clientForm.client_type,
    base_url: clientForm.base_url.trim(),
    username: clientForm.username.trim() || null,
    secret: clientForm.secret.trim() || null,
    category_movies: clientForm.category_movies.trim() || 'movies',
    category_tv: clientForm.category_tv.trim() || 'tv',
    category_anime: clientForm.category_anime.trim() || 'anime',
    priority: clientForm.priority,
    enabled: clientForm.enabled,
    remove_completed: clientForm.remove_completed,
    remove_failed: clientForm.remove_failed,
    ignore_tls_errors: clientForm.ignore_tls_errors,
  };
  try {
    if (clientEditId.value) await updateDownloadClient(clientEditId.value, body);
    else await createDownloadClient(body);
    clientModalOpen.value = false;
    await loadAll();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save download client.';
  } finally {
    savingClient.value = false;
  }
}

async function handleTestClient(c: DownloadClientResponse): Promise<void> {
  testingId.value = String(c.id);
  error.value = '';
  feedback.value = '';
  try {
    const res = await testDownloadClient(String(c.id));
    feedback.value = `Client "${c.name}" connected (${res.version || 'OK'}).`;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : `Connection test failed for "${c.name}".`;
  } finally {
    testingId.value = null;
  }
}

async function addMapping(): Promise<void> {
  if (!mappingForm.host.trim() || !mappingForm.remote_path.trim() || !mappingForm.local_path.trim()) return;
  savingMapping.value = true;
  error.value = '';
  try {
    await createRemotePathMapping({
      host: mappingForm.host.trim(),
      remote_path: mappingForm.remote_path.trim(),
      local_path: mappingForm.local_path.trim(),
    });
    mappingForm.host = '';
    mappingForm.remote_path = '';
    mappingForm.local_path = '';
    await loadAll();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to create remote path mapping.';
  } finally {
    savingMapping.value = false;
  }
}

async function confirmDelete(): Promise<void> {
  if (!deleteTarget.value) return;
  deleting.value = true;
  try {
    if (deleteTarget.value.kind === 'client') await deleteDownloadClient(deleteTarget.value.id);
    else await deleteRemotePathMapping(deleteTarget.value.id);
    deleteTarget.value = null;
    await loadAll();
  } finally {
    deleting.value = false;
  }
}

onMounted(() => void loadAll());
</script>

<template>
  <div class="space-y-4 max-w-5xl min-w-0">
    <p class="text-sm text-muted">
      Manage torrent &amp; usenet download clients and container remote path mappings.
    </p>

    <PageTabs v-model="activeTab" :tabs="tabs" aria-label="Download client sections" />

    <div
      v-if="feedback"
      class="flex items-center gap-2 border border-ok/40 bg-ok-soft text-ok px-3.5 py-2 rounded-ui text-xs font-mono"
      role="status"
    >
      <CheckCircle2 class="h-4 w-4 shrink-0" />
      <span>{{ feedback }}</span>
    </div>
    <p v-if="error" class="alert alert-err" role="alert">{{ error }}</p>

    <div v-if="loading" class="py-12 text-center text-xs font-mono text-muted">Loading download clients…</div>

    <!-- Tab 1: Download Clients -->
    <section v-else-if="activeTab === 'clients'" class="space-y-3">
      <div class="flex justify-end">
        <button type="button" class="btn btn-primary" @click="openCreateClient">
          <Plus class="h-3.5 w-3.5" />
          <span>Add Download Client</span>
        </button>
      </div>

      <div
        v-if="clients.length === 0"
        class="border border-dashed border-border rounded-ui py-10 text-center text-sm text-muted"
      >
        No download clients configured yet.
      </div>
      <div v-else class="divide-y divide-border border border-border rounded-ui bg-card">
        <div
          v-for="c in clients"
          :key="String(c.id)"
          class="p-3.5 flex flex-col sm:flex-row sm:items-center justify-between gap-2 min-w-0"
        >
          <div class="min-w-0 space-y-0.5">
            <div class="flex flex-wrap items-center gap-2">
              <span class="text-sm font-semibold text-fg">{{ c.name }}</span>
              <span class="px-1.5 py-0.5 font-mono text-[10px] uppercase border border-border bg-obi text-muted rounded-chip">
                {{ c.client_type }}
              </span>
              <span class="px-1.5 py-0.5 font-mono text-[10px] uppercase border border-border bg-bg text-muted rounded-chip">
                {{ c.protocol }}
              </span>
            </div>
            <div class="font-mono text-xs text-muted break-all">{{ c.base_url }}</div>
            <div v-if="c.last_error" class="font-mono text-[11px] text-err break-words">{{ c.last_error }}</div>
          </div>

          <div class="flex items-center gap-1.5 shrink-0">
            <button
              type="button"
              class="btn btn-sm"
              :disabled="testingId === String(c.id)"
              @click="handleTestClient(c)"
            >
              <Loader2 v-if="testingId === String(c.id)" class="h-3.5 w-3.5 animate-spin" />
              <FlaskConical v-else class="h-3.5 w-3.5" />
              <span>Test</span>
            </button>
            <button type="button" class="btn btn-sm" @click="openEditClient(c)">
              <Pencil class="h-3.5 w-3.5" />
            </button>
            <button
              type="button"
              class="btn btn-sm text-err"
              @click="deleteTarget = { kind: 'client', id: String(c.id), label: c.name }"
            >
              <Trash2 class="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      </div>
    </section>

    <!-- Tab 2: Remote Path Mappings -->
    <section v-else class="space-y-4">
      <form class="border border-border bg-card rounded-ui p-4 space-y-3" @submit.prevent="addMapping">
        <div class="micro-label">ADD REMOTE PATH MAPPING</div>
        <div class="grid grid-cols-1 sm:grid-cols-3 gap-3">
          <input v-model="mappingForm.host" type="text" class="field font-mono text-base sm:text-sm" placeholder="Host (e.g. qbittorrent)" required />
          <input v-model="mappingForm.remote_path" type="text" class="field font-mono text-base sm:text-sm" placeholder="Remote path (/downloads)" required />
          <input v-model="mappingForm.local_path" type="text" class="field font-mono text-base sm:text-sm" placeholder="Local path (/data/torrents)" required />
        </div>
        <div class="flex justify-end">
          <button type="submit" class="btn btn-primary btn-sm" :disabled="savingMapping">
            <Plus class="h-3.5 w-3.5" />
            <span>Add Mapping</span>
          </button>
        </div>
      </form>

      <div class="divide-y divide-border border border-border rounded-ui bg-card">
        <div v-if="mappings.length === 0" class="py-8 text-center text-xs font-mono text-muted">
          No remote path mappings configured.
        </div>
        <div
          v-for="m in mappings"
          :key="String(m.id)"
          class="p-3.5 flex items-center justify-between gap-2 font-mono text-xs min-w-0"
        >
          <div class="min-w-0 space-y-0.5">
            <div class="text-fg font-semibold">{{ m.host }}</div>
            <div class="text-muted break-all">{{ m.remote_path }} → {{ m.local_path }}</div>
          </div>
          <button
            type="button"
            class="btn btn-sm text-err shrink-0"
            @click="deleteTarget = { kind: 'mapping', id: String(m.id), label: `${m.host}: ${m.remote_path}` }"
          >
            <Trash2 class="h-3.5 w-3.5" />
          </button>
        </div>
      </div>
    </section>

    <!-- Client Modal -->
    <ArchitecturalModal
      :open="clientModalOpen"
      :title="clientEditId ? 'Edit Download Client' : 'Add Download Client'"
      size="md"
      :busy="savingClient"
      @close="clientModalOpen = false"
    >
      <form class="space-y-3" @submit.prevent="saveClient">
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Name</span>
            <input v-model="clientForm.name" type="text" class="field text-base sm:text-sm" required />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Client Type</span>
            <select v-model="clientForm.client_type" class="field text-base sm:text-sm">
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
          <input v-model="clientForm.base_url" type="url" class="field font-mono text-base sm:text-sm" placeholder="http://qbittorrent:8080" required />
        </label>
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Username</span>
            <input v-model="clientForm.username" type="text" class="field text-base sm:text-sm" />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Password / API Key {{ clientEditId ? '(leave blank to keep)' : '' }}</span>
            <input v-model="clientForm.secret" type="password" class="field font-mono text-base sm:text-sm" autocomplete="off" />
          </label>
        </div>
        <div class="grid grid-cols-3 gap-2">
          <label class="block space-y-1">
            <span class="micro-label">Movies Cat</span>
            <input v-model="clientForm.category_movies" type="text" class="field font-mono text-base sm:text-sm" />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">TV Cat</span>
            <input v-model="clientForm.category_tv" type="text" class="field font-mono text-base sm:text-sm" />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Anime Cat</span>
            <input v-model="clientForm.category_anime" type="text" class="field font-mono text-base sm:text-sm" />
          </label>
        </div>
        <div class="flex flex-wrap gap-4 pt-1">
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="clientForm.enabled" type="checkbox" class="accent-[var(--accent)]" />
            <span>Enabled</span>
          </label>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="clientForm.remove_completed" type="checkbox" class="accent-[var(--accent)]" />
            <span>Remove Completed</span>
          </label>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="clientForm.remove_failed" type="checkbox" class="accent-[var(--accent)]" />
            <span>Remove Failed</span>
          </label>
        </div>
      </form>
      <template #footer>
        <button type="button" class="btn" @click="clientModalOpen = false">Cancel</button>
        <button type="button" class="btn btn-primary" :disabled="savingClient" @click="saveClient">Save</button>
      </template>
    </ArchitecturalModal>

    <ConfirmModal
      :open="Boolean(deleteTarget)"
      title="Confirm Deletion"
      :message="deleteTarget ? `Delete '${deleteTarget.label}'?` : null"
      confirm-label="Delete"
      danger
      :busy="deleting"
      @close="deleteTarget = null"
      @confirm="confirmDelete"
    />
  </div>
</template>
