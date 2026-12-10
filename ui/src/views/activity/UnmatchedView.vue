<script setup lang="ts">
import { computed, onMounted, ref } from 'vue';
import {
  ArrowUp,
  CheckCircle2,
  FileVideo,
  Folder,
  FolderInput,
  Loader2,
  RefreshCw,
} from 'lucide-vue-next';
import ManualImportModal from '@/components/activity/ManualImportModal.vue';
import CommandBar from '@/components/primitives/CommandBar.vue';
import PageTabs from '@/components/primitives/PageTabs.vue';
import { getQueue, type QueueEntryResponse } from '@/api/acquisition';
import { importFile } from '@/api/mediaManagement';
import { browseFilesystem, type FsEntryResponse } from '@/api/system';
import { listTargets, type VersionTargetSummaryResponse } from '@/api/targets';
import { ApiClientError } from '@/lib/api';
import { formatBytes } from '@/lib/format';
import { useAuthStore } from '@/stores/auth';
import { useShellStore } from '@/stores/shell';

const auth = useAuthStore();
const shell = useShellStore();
const canManage = computed(() => auth.hasPermission('library.manage') && auth.canWrite);

const activeTab = ref<'queue' | 'disk'>('queue');
const loading = ref(false);
const error = ref('');
const feedback = ref('');

// Tab 1: Needs Manual Import from Queue
const blockedQueue = ref<QueueEntryResponse[]>([]);
const manualImportEntry = ref<QueueEntryResponse | null>(null);

// Tab 2: Disk Folder Browser & Direct Import
const currentPath = ref('');
const parentPath = ref<string | null>(null);
const fsEntries = ref<FsEntryResponse[]>([]);
const targets = ref<VersionTargetSummaryResponse[]>([]);
const selectedFile = ref<FsEntryResponse | null>(null);
const selectedTargetId = ref('');
const importingFile = ref(false);

const tabs = computed(() => [
  {
    id: 'queue',
    label: 'Needs Manual Import',
    count: blockedQueue.value.length,
    tone: blockedQueue.value.length > 0 ? ('warn' as const) : undefined,
  },
  { id: 'disk', label: 'Disk File Import' },
]);

async function loadBlockedQueue(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    const entries = await getQueue();
    blockedQueue.value = entries.filter(
      (e) =>
        e.tracked_download?.state === 'needs_manual_import' ||
        e.tracked_download?.state === 'failed',
    );
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load queue items.';
  } finally {
    loading.value = false;
  }
}

async function browsePath(path?: string): Promise<void> {
  loading.value = true;
  error.value = '';
  selectedFile.value = null;
  try {
    const res = await browseFilesystem(path ? { path } : undefined);
    currentPath.value = res.path;
    parentPath.value = res.parent ?? null;
    fsEntries.value = res.entries;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Unable to browse filesystem path.';
  } finally {
    loading.value = false;
  }
}

async function loadTargets(): Promise<void> {
  try {
    const page = await listTargets({ page: 1, page_size: 100 });
    targets.value = page.items;
  } catch {
    targets.value = [];
  }
}

async function handleDirectImport(): Promise<void> {
  if (!selectedFile.value || !selectedTargetId.value || !canManage.value) return;
  importingFile.value = true;
  error.value = '';
  feedback.value = '';
  try {
    await importFile({
      source_path: selectedFile.value.path,
      version_target_id: selectedTargetId.value,
    });
    feedback.value = `Imported "${selectedFile.value.name}" successfully.`;
    selectedFile.value = null;
    await browsePath(currentPath.value);
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to import file.';
  } finally {
    importingFile.value = false;
  }
}

onMounted(() => {
  void loadBlockedQueue();
  void loadTargets();
  const firstRoot = shell.libraries[0]?.root_folders[0]?.path;
  void browsePath(firstRoot);
});
</script>

<template>
  <div class="space-y-4 min-w-0">
    <CommandBar :metrics="[{ label: `${blockedQueue.length} pending manual import`, tone: blockedQueue.length > 0 ? 'warn' : 'ok' }]">
      <template #actions>
        <button
          type="button"
          class="btn"
          :disabled="loading"
          @click="activeTab === 'queue' ? loadBlockedQueue() : browsePath(currentPath)"
        >
          <Loader2 v-if="loading" class="h-3.5 w-3.5 animate-spin" />
          <RefreshCw v-else class="h-3.5 w-3.5" />
          <span>Refresh</span>
        </button>
      </template>
    </CommandBar>

    <PageTabs v-model="activeTab" :tabs="tabs" aria-label="Unmatched & manual import sections" />

    <div
      v-if="feedback"
      class="flex items-center gap-2 border border-ok/40 bg-ok-soft text-ok px-3 py-2 rounded-ui text-xs font-mono"
      role="status"
    >
      <CheckCircle2 class="h-4 w-4 shrink-0" />
      <span>{{ feedback }}</span>
    </div>
    <p v-if="error" class="alert alert-err" role="alert">{{ error }}</p>

    <!-- Tab 1: Queue Items Needing Manual Import -->
    <section v-if="activeTab === 'queue'" class="space-y-2.5">
      <div
        v-if="!loading && blockedQueue.length === 0"
        class="border border-dashed border-border rounded-ui py-12 text-center text-sm text-muted"
      >
        No downloads currently waiting for manual import.
      </div>
      <div v-else class="divide-y divide-border border border-border rounded-ui bg-card">
        <div
          v-for="entry in blockedQueue"
          :key="`${entry.item.client_id}-${entry.item.external_id}`"
          class="p-3.5 flex flex-col sm:flex-row sm:items-center justify-between gap-2.5 min-w-0"
        >
          <div class="min-w-0 flex-1 space-y-1">
            <div class="font-mono text-xs text-fg break-all">{{ entry.item.title }}</div>
            <div class="font-mono text-[11px] text-warn break-words">
              {{ entry.tracked_download?.status_message || entry.item.error_message || 'Manual import required' }}
            </div>
            <div class="font-mono text-[11px] text-muted">
              {{ entry.item.client_name }} · {{ formatBytes(entry.item.size_bytes) }}
            </div>
          </div>
          <button
            v-if="canManage && entry.tracked_download"
            type="button"
            class="btn btn-primary btn-sm shrink-0"
            @click="manualImportEntry = entry"
          >
            <FolderInput class="h-3.5 w-3.5" />
            <span>Resolve &amp; Import</span>
          </button>
        </div>
      </div>
    </section>

    <!-- Tab 2: Disk File Browser & Direct Import -->
    <section v-else class="space-y-3">
      <div class="flex flex-wrap items-center gap-2">
        <button
          v-if="parentPath"
          type="button"
          class="btn btn-sm"
          @click="browsePath(parentPath)"
        >
          <ArrowUp class="h-3.5 w-3.5" />
          <span>Up</span>
        </button>
        <input
          v-model="currentPath"
          type="text"
          class="field font-mono text-base sm:text-sm flex-1 min-w-[200px]"
          placeholder="/path/to/media"
          @keydown.enter="browsePath(currentPath)"
        />
        <button type="button" class="btn btn-sm" @click="browsePath(currentPath)">
          Open
        </button>
      </div>

      <div class="border border-border rounded-ui bg-card divide-y divide-border max-h-[420px] overflow-y-auto">
        <div v-if="fsEntries.length === 0" class="py-8 text-center text-xs text-muted font-mono">
          Empty directory.
        </div>
        <button
          v-for="entry in fsEntries"
          :key="entry.path"
          type="button"
          class="w-full px-3.5 py-2 text-left flex items-center justify-between gap-2 text-xs font-mono hover:bg-obi cursor-pointer"
          :class="selectedFile?.path === entry.path ? 'bg-obi text-fg font-semibold' : 'text-fg'"
          @click="entry.is_dir ? browsePath(entry.path) : (selectedFile = entry)"
        >
          <span class="flex items-center gap-2 min-w-0">
            <Folder v-if="entry.is_dir" class="h-3.5 w-3.5 shrink-0 text-accent" />
            <FileVideo v-else class="h-3.5 w-3.5 shrink-0 text-muted" />
            <span class="truncate">{{ entry.name }}</span>
          </span>
          <span v-if="!entry.is_dir" class="tabular-nums text-muted shrink-0">
            {{ formatBytes(entry.size_bytes) }}
          </span>
        </button>
      </div>

      <!-- Inline Import Panel for selected file -->
      <div
        v-if="selectedFile && canManage"
        class="border border-border-strong bg-card rounded-ui p-3.5 space-y-3"
      >
        <div class="font-mono text-xs text-fg break-all">
          Selected: <strong>{{ selectedFile.path }}</strong>
        </div>
        <div class="flex flex-col sm:flex-row items-stretch sm:items-center gap-2">
          <select v-model="selectedTargetId" class="field text-base sm:text-sm flex-1">
            <option value="">Choose destination version target…</option>
            <option v-for="t in targets" :key="String(t.id)" :value="String(t.id)">
              {{ t.label }} — {{ t.folder_path }}
            </option>
          </select>
          <button
            type="button"
            class="btn btn-primary shrink-0"
            :disabled="!selectedTargetId || importingFile"
            @click="handleDirectImport"
          >
            <Loader2 v-if="importingFile" class="h-3.5 w-3.5 animate-spin" />
            <FolderInput v-else class="h-3.5 w-3.5" />
            <span>Import into Target</span>
          </button>
        </div>
      </div>
    </section>

    <ManualImportModal
      :open="Boolean(manualImportEntry)"
      :entry="manualImportEntry"
      @close="manualImportEntry = null"
      @imported="loadBlockedQueue()"
    />
  </div>
</template>
