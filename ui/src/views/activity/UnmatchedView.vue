<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue';
import { RouterLink } from 'vue-router';
import {
  ArrowUp,
  CheckCircle2,
  FileVideo,
  Film,
  Folder,
  FolderInput,
  Link2,
  Loader2,
  RefreshCw,
  Search,
  Trash2,
  Tv,
} from 'lucide-vue-next';
import ManualImportModal from '@/components/activity/ManualImportModal.vue';
import ConfirmModal from '@/components/common/ConfirmModal.vue';
import CommandBar from '@/components/primitives/CommandBar.vue';
import PageTabs from '@/components/primitives/PageTabs.vue';
import { getQueue, type QueueEntryResponse } from '@/api/acquisition';
import { listLibraries, type LibraryResponse } from '@/api/libraries';
import {
  assignFileEpisodes,
  deleteMediaFile,
  getMedia,
  listUnmatched,
  lookupMedia,
  rematchMediaItem,
  type MediaLookupResult,
  type SeasonWithEpisodesResponse,
  type UnmatchedFileResponse,
  type UnmatchedItemResponse,
} from '@/api/media';
import { importFile } from '@/api/mediaManagement';
import { browseFilesystem, type FsEntryResponse } from '@/api/system';
import { listTargets, type VersionTargetSummaryResponse } from '@/api/targets';
import { ApiClientError } from '@/lib/api';
import { episodeCode, formatBytes } from '@/lib/format';
import { useAuthStore } from '@/stores/auth';
import { useShellStore } from '@/stores/shell';

const auth = useAuthStore();
const shell = useShellStore();
const canManage = computed(() => auth.hasPermission('library.manage') && auth.canWrite);

const activeTab = ref<'titles' | 'files' | 'queue' | 'disk'>('titles');
const loading = ref(false);
const error = ref('');
const feedback = ref('');

// Library filter for unmatched tabs
const libraries = ref<LibraryResponse[]>([]);
const selectedLibraryId = ref('');

// Tab 1 & 2: Unmatched Titles & Episode Files
const unmatchedItems = ref<UnmatchedItemResponse[]>([]);
const unmatchedFiles = ref<UnmatchedFileResponse[]>([]);

// Inline TMDB search for unmatched titles
const expandedItemId = ref<string | null>(null);
const searchQueries = ref<Record<string, string>>({});
const searchResults = ref<Record<string, MediaLookupResult[]>>({});
const searchingId = ref<string | null>(null);
const matchingId = ref<string | null>(null);

// Inline episode assignment for unmatched episode files
const seasonsCache = ref<Record<string, SeasonWithEpisodesResponse[]>>({});
const loadingSeasonsFor = ref<Record<string, boolean>>({});
const selectedEpisodeByFile = ref<Record<string, string>>({});
const assigningFileId = ref<string | null>(null);
const deleteFileTarget = ref<UnmatchedFileResponse | null>(null);
const deletingFile = ref(false);

// Tab 3: Needs Manual Import from Queue
const blockedQueue = ref<QueueEntryResponse[]>([]);
const manualImportEntry = ref<QueueEntryResponse | null>(null);

// Tab 4: Disk Folder Browser & Direct Import
const currentPath = ref('');
const parentPath = ref<string | null>(null);
const fsEntries = ref<FsEntryResponse[]>([]);
const targets = ref<VersionTargetSummaryResponse[]>([]);
const selectedFile = ref<FsEntryResponse | null>(null);
const selectedTargetId = ref('');
const importingFile = ref(false);

const totalUnmatched = computed(
  () => unmatchedItems.value.length + unmatchedFiles.value.length + blockedQueue.value.length,
);

const tabs = computed(() => [
  {
    id: 'titles',
    label: 'Unmatched Titles',
    count: unmatchedItems.value.length,
    tone: unmatchedItems.value.length > 0 ? ('warn' as const) : undefined,
  },
  {
    id: 'files',
    label: 'Unmatched Episodes',
    count: unmatchedFiles.value.length,
    tone: unmatchedFiles.value.length > 0 ? ('warn' as const) : undefined,
  },
  {
    id: 'queue',
    label: 'Queue Manual Import',
    count: blockedQueue.value.length,
    tone: blockedQueue.value.length > 0 ? ('warn' as const) : undefined,
  },
  { id: 'disk', label: 'Disk File Import' },
]);

async function loadUnmatched(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    const [unm, qEntries] = await Promise.all([
      listUnmatched(selectedLibraryId.value ? { library_id: selectedLibraryId.value } : undefined),
      getQueue().catch(() => []),
    ]);
    unmatchedItems.value = unm.unmatched_items;
    unmatchedFiles.value = unm.unmatched_files;
    blockedQueue.value = qEntries.filter(
      (e) =>
        e.tracked_download?.state === 'needs_manual_import' ||
        e.tracked_download?.state === 'failed',
    );
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load unmatched items.';
  } finally {
    loading.value = false;
  }
}

function toggleExpandItem(item: UnmatchedItemResponse): void {
  const id = String(item.id);
  if (expandedItemId.value === id) {
    expandedItemId.value = null;
    return;
  }
  expandedItemId.value = id;
  if (!searchQueries.value[id]) {
    searchQueries.value = { ...searchQueries.value, [id]: item.title };
  }
  if (!searchResults.value[id]) {
    void searchTmdbForItem(item);
  }
}

async function searchTmdbForItem(item: UnmatchedItemResponse): Promise<void> {
  const id = String(item.id);
  const query = (searchQueries.value[id] ?? item.title).trim();
  if (!query) return;
  searchingId.value = id;
  error.value = '';
  try {
    const hits = await lookupMedia({ term: query, media_type: item.media_type });
    searchResults.value = { ...searchResults.value, [id]: hits };
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'TMDB lookup failed.';
  } finally {
    searchingId.value = null;
  }
}

async function applyMatch(item: UnmatchedItemResponse, hit: MediaLookupResult): Promise<void> {
  if (!hit.tmdb_id) return;
  const id = String(item.id);
  matchingId.value = `${id}:${hit.tmdb_id}`;
  error.value = '';
  feedback.value = '';
  try {
    await rematchMediaItem(id, { tmdb_id: hit.tmdb_id });
    feedback.value = `Matched "${item.title}" to "${hit.title}" (TMDB #${hit.tmdb_id}).`;
    expandedItemId.value = null;
    await loadUnmatched();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to match title.';
  } finally {
    matchingId.value = null;
  }
}

async function ensureSeasonsLoaded(mediaItemId: string): Promise<void> {
  if (seasonsCache.value[mediaItemId] || loadingSeasonsFor.value[mediaItemId]) return;
  loadingSeasonsFor.value = { ...loadingSeasonsFor.value, [mediaItemId]: true };
  try {
    const detail = await getMedia(mediaItemId);
    seasonsCache.value = { ...seasonsCache.value, [mediaItemId]: detail.seasons };
  } catch {
    seasonsCache.value = { ...seasonsCache.value, [mediaItemId]: [] };
  } finally {
    loadingSeasonsFor.value = { ...loadingSeasonsFor.value, [mediaItemId]: false };
  }
}

async function handleAssignEpisode(file: UnmatchedFileResponse): Promise<void> {
  const fid = String(file.file_id);
  const epId = selectedEpisodeByFile.value[fid];
  if (!epId) return;
  assigningFileId.value = fid;
  error.value = '';
  feedback.value = '';
  try {
    await assignFileEpisodes(fid, { episode_ids: [epId] });
    feedback.value = `Assigned "${file.relative_path}" to episode.`;
    await loadUnmatched();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to assign episode.';
  } finally {
    assigningFileId.value = null;
  }
}

async function confirmDeleteFile(): Promise<void> {
  if (!deleteFileTarget.value) return;
  deletingFile.value = true;
  error.value = '';
  feedback.value = '';
  try {
    await deleteMediaFile(String(deleteFileTarget.value.file_id));
    feedback.value = `Deleted "${deleteFileTarget.value.relative_path}".`;
    deleteFileTarget.value = null;
    await loadUnmatched();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to delete file.';
  } finally {
    deletingFile.value = false;
  }
}

async function browsePath(path?: string): Promise<void> {
  loading.value = true;
  error.value = '';
  selectedFile.value = null;
  try {
    const res = await browseFilesystem({ path: path || undefined, include_files: true });
    currentPath.value = res.path;
    parentPath.value = res.parent ?? null;
    fsEntries.value = res.entries;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Unable to browse filesystem path.';
  } finally {
    loading.value = false;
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

watch(selectedLibraryId, () => void loadUnmatched());

onMounted(async () => {
  const [libs, tPage] = await Promise.all([
    listLibraries().catch(() => []),
    listTargets({ page: 1, page_size: 100 }).catch(() => ({ items: [] })),
  ]);
  libraries.value = libs;
  targets.value = tPage.items;
  await loadUnmatched();
  const firstRoot = shell.libraries[0]?.root_folders[0]?.path;
  void browsePath(firstRoot);
});
</script>

<template>
  <div class="space-y-4 min-w-0">
    <CommandBar
      :metrics="[
        { label: `${totalUnmatched} items needing attention`, tone: totalUnmatched > 0 ? 'warn' : 'ok' },
      ]"
    >
      <template #actions>
        <select
          v-if="activeTab === 'titles' || activeTab === 'files'"
          v-model="selectedLibraryId"
          class="field w-auto text-base sm:text-sm"
          aria-label="Filter by library"
        >
          <option value="">All Libraries</option>
          <option v-for="lib in libraries" :key="String(lib.id)" :value="String(lib.id)">
            {{ lib.name }}
          </option>
        </select>

        <button
          type="button"
          class="btn"
          :disabled="loading"
          @click="activeTab === 'disk' ? browsePath(currentPath) : loadUnmatched()"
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

    <!-- Tab 1: Unmatched Titles -->
    <section v-if="activeTab === 'titles'" class="space-y-2.5">
      <div
        v-if="!loading && unmatchedItems.length === 0"
        class="border border-dashed border-border rounded-ui py-12 text-center text-sm text-muted"
      >
        All scanned titles are matched to TMDB.
      </div>
      <div v-else class="divide-y divide-border border border-border rounded-ui bg-card">
        <div v-for="item in unmatchedItems" :key="String(item.id)" class="p-3.5 space-y-3">
          <div class="flex flex-col sm:flex-row sm:items-center justify-between gap-2.5">
            <div class="min-w-0 space-y-0.5">
              <div class="flex flex-wrap items-center gap-2">
                <component :is="item.media_type === 'movie' ? Film : Tv" class="h-3.5 w-3.5 text-accent shrink-0" />
                <RouterLink :to="`/media/${item.id}`" class="text-sm font-semibold text-fg hover:underline">
                  {{ item.title }}
                </RouterLink>
                <span v-if="item.year" class="font-mono text-xs text-muted">({{ item.year }})</span>
                <span v-if="item.library_name" class="px-1.5 py-0.5 font-mono text-[10px] border border-border bg-obi text-muted rounded-chip">
                  {{ item.library_name }}
                </span>
              </div>
              <div class="font-mono text-[11px] text-muted break-all">
                {{ item.folder_path || item.sample_file || 'No folder path' }} · {{ item.file_count }} file(s) · {{ formatBytes(item.total_size_bytes) }}
              </div>
            </div>
            <button
              v-if="canManage"
              type="button"
              class="btn btn-sm btn-primary shrink-0"
              @click="toggleExpandItem(item)"
            >
              <Link2 class="h-3.5 w-3.5" />
              <span>{{ expandedItemId === String(item.id) ? 'Close Match' : 'Match TMDB' }}</span>
            </button>
          </div>

          <div
            v-if="expandedItemId === String(item.id)"
            class="border border-border bg-bg rounded-ui p-3 space-y-3"
          >
            <form class="flex gap-2" @submit.prevent="searchTmdbForItem(item)">
              <input
                v-model="searchQueries[String(item.id)]"
                type="search"
                class="field text-base sm:text-sm flex-1"
                placeholder="Search TMDB title…"
              />
              <button type="submit" class="btn btn-sm" :disabled="searchingId === String(item.id)">
                <Loader2 v-if="searchingId === String(item.id)" class="h-3.5 w-3.5 animate-spin" />
                <Search v-else class="h-3.5 w-3.5" />
                <span>Search</span>
              </button>
            </form>

            <div v-if="(searchResults[String(item.id)] ?? []).length === 0 && searchingId !== String(item.id)" class="text-xs font-mono text-muted">
              No TMDB results yet. Try refining the title.
            </div>
            <div v-else class="divide-y divide-border border border-border rounded-ui bg-card max-h-64 overflow-y-auto">
              <div
                v-for="hit in searchResults[String(item.id)] ?? []"
                :key="`${hit.tmdb_id}-${hit.title}`"
                class="p-2.5 flex items-center justify-between gap-3 text-xs"
              >
                <div class="flex items-center gap-2.5 min-w-0">
                  <img
                    v-if="hit.poster_url"
                    :src="hit.poster_url"
                    :alt="hit.title"
                    loading="lazy"
                    decoding="async"
                    class="h-12 w-8 object-cover rounded-[2px] border border-border shrink-0"
                  />
                  <div class="min-w-0">
                    <div class="font-semibold text-fg truncate">
                      {{ hit.title }} <span v-if="hit.year" class="font-mono text-muted">({{ hit.year }})</span>
                    </div>
                    <div v-if="hit.overview" class="text-[11px] text-muted line-clamp-2">{{ hit.overview }}</div>
                  </div>
                </div>
                <button
                  type="button"
                  class="btn btn-sm btn-primary shrink-0"
                  :disabled="!hit.tmdb_id || matchingId === `${item.id}:${hit.tmdb_id}`"
                  @click="applyMatch(item, hit)"
                >
                  <Loader2 v-if="matchingId === `${item.id}:${hit.tmdb_id}`" class="h-3.5 w-3.5 animate-spin" />
                  <span>Select</span>
                </button>
              </div>
            </div>
          </div>
        </div>
      </div>
    </section>

    <!-- Tab 2: Unmatched Episode Files -->
    <section v-else-if="activeTab === 'files'" class="space-y-2.5">
      <div
        v-if="!loading && unmatchedFiles.length === 0"
        class="border border-dashed border-border rounded-ui py-12 text-center text-sm text-muted"
      >
        All series and anime files are linked to episodes.
      </div>
      <div v-else class="divide-y divide-border border border-border rounded-ui bg-card">
        <div
          v-for="file in unmatchedFiles"
          :key="String(file.file_id)"
          class="p-3.5 flex flex-col lg:flex-row lg:items-center justify-between gap-3 min-w-0"
        >
          <div class="min-w-0 space-y-0.5">
            <div class="flex flex-wrap items-center gap-2">
              <RouterLink :to="`/media/${file.media_item_id}`" class="text-sm font-semibold text-fg hover:underline">
                {{ file.media_title }}
              </RouterLink>
              <span class="px-1.5 py-0.5 font-mono text-[10px] border border-border bg-obi text-muted rounded-chip">
                {{ file.library_name }} · {{ file.version_label }}
              </span>
            </div>
            <div class="font-mono text-xs text-fg break-all">{{ file.relative_path }}</div>
            <div class="font-mono text-[11px] text-muted">
              {{ formatBytes(file.size_bytes) }}
              <template v-if="file.resolution"> · {{ file.resolution }}</template>
              <template v-if="file.video_codec"> · {{ file.video_codec }}</template>
            </div>
          </div>

          <div v-if="canManage" class="flex flex-wrap items-center gap-2 shrink-0">
            <select
              v-model="selectedEpisodeByFile[String(file.file_id)]"
              class="field text-base sm:text-sm w-56"
              @focus="ensureSeasonsLoaded(String(file.media_item_id))"
            >
              <option value="">
                {{ loadingSeasonsFor[String(file.media_item_id)] ? 'Loading episodes…' : 'Select episode…' }}
              </option>
              <optgroup
                v-for="season in seasonsCache[String(file.media_item_id)] ?? []"
                :key="season.season_number"
                :label="season.name || `Season ${season.season_number}`"
              >
                <option v-for="ep in season.episodes" :key="String(ep.id)" :value="String(ep.id)">
                  {{ episodeCode(ep.season_number, ep.episode_number) }}{{ ep.title ? ` — ${ep.title}` : '' }}
                </option>
              </optgroup>
            </select>
            <button
              type="button"
              class="btn btn-sm btn-primary"
              :disabled="!selectedEpisodeByFile[String(file.file_id)] || assigningFileId === String(file.file_id)"
              @click="handleAssignEpisode(file)"
            >
              <Loader2 v-if="assigningFileId === String(file.file_id)" class="h-3.5 w-3.5 animate-spin" />
              <span>Assign</span>
            </button>
            <button type="button" class="btn btn-sm text-err" @click="deleteFileTarget = file">
              <Trash2 class="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      </div>
    </section>

    <!-- Tab 3: Queue Items Needing Manual Import -->
    <section v-else-if="activeTab === 'queue'" class="space-y-2.5">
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

    <!-- Tab 4: Disk File Browser & Direct Import -->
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
      @imported="loadUnmatched()"
    />

    <ConfirmModal
      :open="Boolean(deleteFileTarget)"
      title="Delete Unmatched File"
      :message="deleteFileTarget ? `Delete '${deleteFileTarget.relative_path}' from disk?` : null"
      confirm-label="Delete File"
      danger
      :busy="deletingFile"
      @close="deleteFileTarget = null"
      @confirm="confirmDeleteFile"
    />
  </div>
</template>
