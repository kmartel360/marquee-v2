<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue';
import { CheckCircle2, FlaskConical, FolderSearch, Loader2, Pencil, Plus, Trash2 } from 'lucide-vue-next';
import ConfirmModal from '@/components/common/ConfirmModal.vue';
import FolderBrowser from '@/components/common/FolderBrowser.vue';
import PageTabs from '@/components/primitives/PageTabs.vue';
import DownloadClientFormModal from '@/components/settings/DownloadClientFormModal.vue';
import {
  createRemotePathMapping,
  deleteDownloadClient,
  deleteRemotePathMapping,
  listDownloadClients,
  listRemotePathMappings,
  testDownloadClient,
  type DownloadClientResponse,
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

const clientModalOpen = ref(false);
const clientEditing = ref<DownloadClientResponse | null>(null);

const mappingForm = reactive({ host: '', remote_path: '', local_path: '' });
const savingMapping = ref(false);
const showMappingBrowser = ref(false);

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

    <section v-else-if="activeTab === 'clients'" class="space-y-3">
      <div class="flex justify-end">
        <button
          type="button"
          class="btn btn-primary"
          @click="clientEditing = null; clientModalOpen = true"
        >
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
            <button
              type="button"
              class="btn btn-sm"
              @click="clientEditing = c; clientModalOpen = true"
            >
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

    <section v-else class="space-y-4">
      <form class="border border-border bg-card rounded-ui p-4 space-y-3" @submit.prevent="addMapping">
        <div class="micro-label">ADD REMOTE PATH MAPPING</div>
        <div class="grid grid-cols-1 sm:grid-cols-3 gap-3">
          <input v-model="mappingForm.host" type="text" class="field font-mono text-base sm:text-sm" placeholder="Host (e.g. qbittorrent)" required />
          <input v-model="mappingForm.remote_path" type="text" class="field font-mono text-base sm:text-sm" placeholder="Remote path (/downloads)" required />
          <div class="flex gap-1.5">
            <input v-model="mappingForm.local_path" type="text" class="field flex-1 font-mono text-base sm:text-sm" placeholder="Local path (/data/torrents)" required />
            <button type="button" class="btn btn-sm shrink-0" title="Browse local path" @click="showMappingBrowser = !showMappingBrowser">
              <FolderSearch class="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
        <FolderBrowser
          v-if="showMappingBrowser"
          :initial-path="mappingForm.local_path || '/'"
          @select="(p) => { mappingForm.local_path = p; showMappingBrowser = false; }"
          @cancel="showMappingBrowser = false"
        />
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

    <DownloadClientFormModal
      :open="clientModalOpen"
      :editing="clientEditing"
      @close="clientModalOpen = false"
      @saved="loadAll()"
    />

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
