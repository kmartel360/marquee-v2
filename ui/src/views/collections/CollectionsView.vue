<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import {
  ChevronLeft,
  ChevronRight,
  Eye,
  EyeOff,
  Loader2,
  Plus,
  RefreshCw,
  Search,
  Settings2,
} from 'lucide-vue-next';
import AddMediaModal from '@/components/media/AddMediaModal.vue';
import CommandBar from '@/components/primitives/CommandBar.vue';
import ObiPosterPlate from '@/components/primitives/ObiPosterPlate.vue';
import type { LifecycleTone, ObiVersionChip } from '@/components/primitives/types';
import { automaticSearch } from '@/api/acquisition';
import {
  getCollection,
  listCollections,
  syncCollection,
  syncCollections,
  updateCollection,
  upsertMovie,
  type CollectionPartResponse,
  type CollectionSummaryResponse,
  type MediaLookupResult,
} from '@/api/media';
import { listQualityProfiles, type QualityProfileResponse } from '@/api/quality';
import { createTarget, type MinimumAvailability } from '@/api/targets';
import { useSseEvent } from '@/composables/useSseEvent';
import { ApiClientError } from '@/lib/api';
import { useAuthStore } from '@/stores/auth';
import { useShellStore } from '@/stores/shell';

const route = useRoute();
const router = useRouter();
const auth = useAuthStore();
const shell = useShellStore();
const canManage = computed(() => auth.hasPermission('library.manage') && auth.canWrite);

const loading = ref(true);
const syncingAll = ref(false);
const error = ref('');
const notice = ref('');
const page = ref(1);
const pageSize = 24;
const total = ref(0);
const collections = ref<CollectionSummaryResponse[]>([]);
const settingsOpenId = ref<string | null>(null);
const savingId = ref<string | null>(null);
const syncingId = ref<string | null>(null);
const addingMissingId = ref<string | null>(null);

const filterMode = ref<'all' | 'monitored' | 'missing'>('all');
const searchQuery = ref('');
const profiles = ref<QualityProfileResponse[]>([]);

const addModalOpen = ref(false);
const addSeed = ref<{
  selection?: MediaLookupResult | null;
  libraryId?: string;
}>({});

const settingsForm = reactive({
  library_id: '',
  root_folder_id: '',
  quality_profile_id: '',
  minimum_availability: 'released' as MinimumAvailability,
  search_on_add: false,
});

const movieLibraries = computed(() => shell.libraries.filter((l) => l.media_type === 'movie'));
const selectedMovieLib = computed(
  () => movieLibraries.value.find((l) => String(l.id) === settingsForm.library_id) ?? null,
);

const filteredCollections = computed(() => {
  const q = searchQuery.value.trim().toLowerCase();
  return collections.value.filter((c) => {
    if (filterMode.value === 'monitored' && !c.monitored) return false;
    if (filterMode.value === 'missing' && c.missing_count === 0) return false;
    if (q) {
      const inTitle = c.title.toLowerCase().includes(q);
      const inParts = (c.parts ?? []).some((p) => p.title.toLowerCase().includes(q));
      if (!inTitle && !inParts) return false;
    }
    return true;
  });
});

const summaryStats = computed(() => {
  let monitored = 0;
  let missing = 0;
  for (const c of collections.value) {
    if (c.monitored) monitored += 1;
    missing += c.missing_count;
  }
  return { monitored, missing };
});

const totalPages = computed(() => Math.max(1, Math.ceil(total.value / pageSize)));

function progressPct(col: CollectionSummaryResponse): number {
  if (col.part_count === 0) return 0;
  return Math.round((col.owned_count / col.part_count) * 100);
}

function wantedCount(col: CollectionSummaryResponse): number {
  return Math.max(0, col.available_count - col.owned_count);
}

function partStatus(part: CollectionPartResponse): LifecycleTone {
  if (part.media_item_id) return part.has_file ? 'ok' : 'info';
  if (part.excluded) return 'muted';
  return 'accent';
}

function partChips(part: CollectionPartResponse): ObiVersionChip[] {
  if (part.media_item_id) {
    return [
      {
        label: part.has_file ? 'On Disk' : 'Wanted',
        status: part.has_file ? 'ok' : 'info',
      },
    ];
  }
  if (part.excluded) {
    return [{ label: 'Excluded', status: 'muted' }];
  }
  return [{ label: canManage.value ? '+ Add' : 'Missing', status: 'accent' }];
}

async function loadPage(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    const res = await listCollections({ page: page.value, page_size: pageSize });
    collections.value = res.items;
    total.value = res.total;

    const focusId = route.query.id ? String(route.query.id) : null;
    if (focusId && res.items.some((c) => String(c.id) === focusId)) {
      const el = document.getElementById(`collection-${focusId}`);
      el?.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
    }
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load collections.';
  } finally {
    loading.value = false;
  }
}

async function handleSyncAll(): Promise<void> {
  if (!canManage.value || syncingAll.value) return;
  syncingAll.value = true;
  error.value = '';
  notice.value = '';
  try {
    const res = await syncCollections();
    notice.value = `Collection discovery & sync queued (job #${res.job_id}). Collections will refresh automatically when finished.`;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to start collection sync.';
    syncingAll.value = false;
  }
}

async function handleSyncOne(col: CollectionSummaryResponse): Promise<void> {
  if (!canManage.value || syncingId.value) return;
  const id = String(col.id);
  syncingId.value = id;
  error.value = '';
  notice.value = '';
  try {
    const updated = await syncCollection(id);
    collections.value = collections.value.map((x) => (String(x.id) === id ? updated.summary : x));
    notice.value = `Synced "${updated.summary.title}" (${updated.summary.part_count} movies).`;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to sync collection from TMDB.';
  } finally {
    syncingId.value = null;
  }
}

async function toggleMonitor(c: CollectionSummaryResponse): Promise<void> {
  if (!canManage.value) return;
  const id = String(c.id);
  savingId.value = id;
  error.value = '';
  try {
    const updated = await updateCollection(id, { monitored: !c.monitored });
    collections.value = collections.value.map((x) => (String(x.id) === id ? updated.summary : x));
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to update collection.';
  } finally {
    savingId.value = null;
  }
}

function openSettings(c: CollectionSummaryResponse): void {
  const id = String(c.id);
  if (settingsOpenId.value === id) {
    settingsOpenId.value = null;
    return;
  }
  settingsOpenId.value = id;
  settingsForm.library_id = c.library_id
    ? String(c.library_id)
    : movieLibraries.value[0]
      ? String(movieLibraries.value[0].id)
      : '';
  settingsForm.root_folder_id = c.root_folder_id ? String(c.root_folder_id) : '';
  settingsForm.quality_profile_id = c.quality_profile_id ? String(c.quality_profile_id) : '';
  settingsForm.minimum_availability = c.minimum_availability;
  settingsForm.search_on_add = c.search_on_add;
}

async function saveSettings(c: CollectionSummaryResponse): Promise<void> {
  const id = String(c.id);
  savingId.value = id;
  error.value = '';
  try {
    const updated = await updateCollection(id, {
      library_id: settingsForm.library_id || null,
      root_folder_id: settingsForm.root_folder_id || null,
      quality_profile_id: settingsForm.quality_profile_id || null,
      minimum_availability: settingsForm.minimum_availability,
      search_on_add: settingsForm.search_on_add,
    });
    collections.value = collections.value.map((x) => (String(x.id) === id ? updated.summary : x));
    settingsOpenId.value = null;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save collection settings.';
  } finally {
    savingId.value = null;
  }
}

async function handleAddAllMissing(col: CollectionSummaryResponse): Promise<void> {
  if (!canManage.value || addingMissingId.value) return;
  const id = String(col.id);
  const lib =
    movieLibraries.value.find((l) => String(l.id) === String(col.library_id)) ??
    movieLibraries.value[0];
  const rootFolder =
    lib?.root_folders.find((rf) => String(rf.id) === String(col.root_folder_id)) ??
    lib?.root_folders[0];
  if (!lib || !rootFolder) {
    error.value = 'Configure a movie library with a root folder before adding missing collection movies.';
    return;
  }

  addingMissingId.value = id;
  error.value = '';
  notice.value = '';
  try {
    const missingParts = (col.parts ?? []).filter((p) => !p.media_item_id && !p.excluded);
    let added = 0;
    const createdTargetIds: string[] = [];
    for (const part of missingParts) {
      const created = await upsertMovie({
        title: part.title,
        year: part.year ?? undefined,
        poster_url: part.poster_url ?? undefined,
        collection_id: col.id,
        external_ids: [{ provider: 'tmdb_movie', external_id: String(part.tmdb_movie_id) }],
        aliases: [],
        genres: [],
      });
      const target = await createTarget(String(created.id), {
        library_id: Number(lib.id),
        root_folder_id: Number(rootFolder.id),
        label: 'Default',
        folder_path: part.year ? `${part.title} (${part.year})` : part.title,
        quality_profile_id: col.quality_profile_id
          ? Number(col.quality_profile_id)
          : lib.default_quality_profile_id
            ? Number(lib.default_quality_profile_id)
            : null,
        monitored: true,
        monitor_preset: 'all',
        minimum_availability: col.minimum_availability,
        use_season_folders: false,
        source_kind: 'collection',
        tag_ids: [],
        inherit_library_defaults: !col.quality_profile_id,
      });
      createdTargetIds.push(String(target.summary.id));
      added += 1;
    }
    if (col.search_on_add && createdTargetIds.length > 0) {
      await Promise.allSettled(
        createdTargetIds.map((tid) => automaticSearch({ version_target_id: tid })),
      );
    }
    const refreshed = await getCollection(id);
    collections.value = collections.value.map((x) => (String(x.id) === id ? refreshed.summary : x));
    const suffix = col.search_on_add ? ' and triggered search.' : '.';
    notice.value = `Added ${added} missing movie(s) from "${col.title}"${suffix}`;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to add missing collection movies.';
  } finally {
    addingMissingId.value = null;
  }
}

function handlePartClick(part: CollectionPartResponse, col: CollectionSummaryResponse): void {
  if (part.media_item_id) {
    void router.push(`/media/${part.media_item_id}`);
    return;
  }
  if (part.excluded || !canManage.value) return;
  addSeed.value = {
    selection: {
      media_type: 'movie',
      title: part.title,
      year: part.year ?? null,
      overview: null,
      poster_url: part.poster_url ?? null,
      tmdb_id: part.tmdb_movie_id,
      tvdb_id: null,
      imdb_id: null,
      local_media_item_id: null,
    },
    libraryId: col.library_id ? String(col.library_id) : undefined,
  };
  addModalOpen.value = true;
}

useSseEvent('job.completed', (ev) => {
  if (ev.kind === 'collection_sync') {
    syncingAll.value = false;
    notice.value = `Collection sync finished (job #${ev.job_id}).`;
    void loadPage();
  }
});

useSseEvent('job.failed', (ev) => {
  if (ev.kind === 'collection_sync') {
    syncingAll.value = false;
    error.value = ev.error || `Collection sync failed (job #${ev.job_id}).`;
  }
});

watch(page, () => void loadPage());

onMounted(() => {
  void loadPage();
  void listQualityProfiles()
    .then((p) => (profiles.value = p))
    .catch(() => {});
});
</script>

<template>
  <div class="space-y-4 min-w-0">
    <CommandBar
      :metrics="[
        { label: `${total} collections` },
        { label: `${summaryStats.monitored} monitored`, tone: 'ok' },
        { label: `${summaryStats.missing} missing movies`, tone: summaryStats.missing > 0 ? 'warn' : 'ok' },
      ]"
    >
      <template #filters>
        <div class="flex flex-wrap items-center gap-1">
          <button
            v-for="mode in (['all', 'monitored', 'missing'] as const)"
            :key="mode"
            type="button"
            class="px-2.5 py-1 text-xs font-mono uppercase border rounded-ui cursor-pointer"
            :class="
              filterMode === mode
                ? 'border-border-strong bg-obi text-fg font-semibold'
                : 'border-border bg-card text-muted hover:text-fg'
            "
            @click="filterMode = mode"
          >
            {{ mode }}
          </button>
        </div>

        <div class="relative w-full sm:w-56">
          <Search class="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 h-3.5 w-3.5 text-subtle" />
          <input
            v-model="searchQuery"
            type="search"
            class="field pl-8 text-base sm:text-sm"
            placeholder="Filter collections or movies…"
          />
        </div>
      </template>

      <template #actions>
        <button
          v-if="canManage"
          type="button"
          class="btn btn-primary"
          :disabled="syncingAll || loading"
          @click="handleSyncAll"
        >
          <Loader2 v-if="syncingAll" class="h-3.5 w-3.5 animate-spin" />
          <RefreshCw v-else class="h-3.5 w-3.5" />
          <span>Sync Collections</span>
        </button>
        <button type="button" class="btn" :disabled="loading" @click="loadPage">
          <Loader2 v-if="loading" class="h-3.5 w-3.5 animate-spin" />
          <RefreshCw v-else class="h-3.5 w-3.5" />
          <span>Refresh</span>
        </button>
      </template>
    </CommandBar>

    <p v-if="notice" class="alert alert-ok font-mono text-xs" role="status">{{ notice }}</p>
    <p v-if="error" class="alert alert-err" role="alert">{{ error }}</p>

    <div
      v-if="loading && collections.length === 0"
      class="border border-border bg-card rounded-ui py-12 flex items-center justify-center gap-2 text-xs font-mono text-muted"
    >
      <Loader2 class="h-4 w-4 animate-spin text-accent" />
      <span>Loading collections…</span>
    </div>

    <div
      v-else-if="filteredCollections.length === 0"
      class="border border-dashed border-border rounded-ui py-12 px-4 text-center space-y-2 text-sm text-muted"
    >
      <template v-if="total === 0">
        <p>
          No movie collections discovered yet. Scan or add TMDB-matched movies, then click
          <strong class="text-fg">Sync Collections</strong> to discover franchises from your library.
        </p>
        <button
          v-if="canManage"
          type="button"
          class="btn btn-primary mt-2"
          :disabled="syncingAll"
          @click="handleSyncAll"
        >
          <Loader2 v-if="syncingAll" class="h-3.5 w-3.5 animate-spin" />
          <RefreshCw v-else class="h-3.5 w-3.5" />
          <span>Sync Collections</span>
        </button>
      </template>
      <p v-else>No collections match the current filter.</p>
    </div>

    <div v-else class="space-y-4">
      <article
        v-for="col in filteredCollections"
        :id="`collection-${col.id}`"
        :key="String(col.id)"
        class="border border-border bg-card rounded-ui overflow-hidden"
      >
        <!-- Compact Architectural Header Strip -->
        <header class="flex flex-col sm:flex-row sm:items-center justify-between gap-3 bg-obi px-4 py-3 border-b border-border">
          <div class="min-w-0 flex-1 space-y-1.5">
            <div class="flex flex-wrap items-center gap-2">
              <h2 class="text-sm sm:text-base font-semibold tracking-tight text-fg break-words">
                {{ col.title }}
              </h2>
              <span
                v-if="col.missing_count > 0"
                class="px-1.5 py-0.5 font-mono text-[10px] font-semibold uppercase tabular-nums bg-warn-soft text-warn border border-warn/30 rounded-chip shrink-0"
              >
                {{ col.missing_count }} missing
              </span>
              <span
                v-else-if="col.part_count > 0"
                class="px-1.5 py-0.5 font-mono text-[10px] font-semibold uppercase bg-ok-soft text-ok border border-ok/30 rounded-chip shrink-0"
              >
                Complete
              </span>
              <span class="font-mono text-[11px] tabular-nums text-muted">
                {{ col.owned_count }}/{{ col.part_count }} on disk
                <template v-if="wantedCount(col) > 0">
                  · {{ wantedCount(col) }} wanted
                </template>
              </span>
            </div>

            <!-- Slim Progress Bar -->
            <div class="flex items-center gap-2.5">
              <div class="h-1.5 w-full max-w-xs overflow-hidden bg-border rounded-chip">
                <div
                  class="h-full transition-all"
                  :class="col.missing_count === 0 && col.part_count > 0 ? 'bg-ok' : 'bg-accent'"
                  :style="{ width: `${progressPct(col)}%` }"
                />
              </div>
              <span class="font-mono text-[11px] tabular-nums text-muted">
                {{ progressPct(col) }}%
              </span>
            </div>
          </div>

          <div v-if="canManage" class="flex flex-wrap items-center gap-1.5 shrink-0">
            <button
              v-if="col.missing_count > 0"
              type="button"
              class="btn btn-sm btn-primary"
              :disabled="addingMissingId === String(col.id)"
              @click="handleAddAllMissing(col)"
            >
              <Loader2 v-if="addingMissingId === String(col.id)" class="h-3.5 w-3.5 animate-spin" />
              <Plus v-else class="h-3.5 w-3.5" />
              <span>
                {{ col.search_on_add ? `Add & Search (${col.missing_count})` : `Add Missing (${col.missing_count})` }}
              </span>
            </button>

            <button
              type="button"
              class="btn btn-sm"
              :disabled="savingId === String(col.id)"
              @click="toggleMonitor(col)"
            >
              <Eye v-if="col.monitored" class="h-3.5 w-3.5 text-ok" />
              <EyeOff v-else class="h-3.5 w-3.5 text-subtle" />
              <span>{{ col.monitored ? 'Monitored' : 'Unmonitored' }}</span>
            </button>

            <button
              type="button"
              class="btn btn-sm"
              :class="settingsOpenId === String(col.id) ? 'border-accent' : ''"
              :aria-expanded="settingsOpenId === String(col.id)"
              @click="openSettings(col)"
            >
              <Settings2 class="h-3.5 w-3.5" />
              <span>Settings</span>
            </button>
          </div>
        </header>

        <!-- Collapsible Settings & Single-Collection Sync Drawer -->
        <div
          v-if="settingsOpenId === String(col.id)"
          class="p-4 border-b border-border bg-bg space-y-3"
        >
          <p v-if="col.overview" class="text-xs text-muted leading-relaxed">
            {{ col.overview }}
          </p>
          <div class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-3">
            <label class="block space-y-1">
              <span class="micro-label">Target Library</span>
              <select v-model="settingsForm.library_id" class="field text-base sm:text-sm">
                <option value="">Default Movie Library</option>
                <option v-for="l in movieLibraries" :key="String(l.id)" :value="String(l.id)">
                  {{ l.name }}
                </option>
              </select>
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Root Folder</span>
              <select v-model="settingsForm.root_folder_id" class="field text-base sm:text-sm">
                <option value="">Default</option>
                <option
                  v-for="rf in selectedMovieLib?.root_folders ?? []"
                  :key="String(rf.id)"
                  :value="String(rf.id)"
                >
                  {{ rf.path }}
                </option>
              </select>
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Quality Profile</span>
              <select v-model="settingsForm.quality_profile_id" class="field text-base sm:text-sm">
                <option value="">Library Default</option>
                <option v-for="p in profiles" :key="String(p.id)" :value="String(p.id)">
                  {{ p.name }}
                </option>
              </select>
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Min Availability</span>
              <select v-model="settingsForm.minimum_availability" class="field text-base sm:text-sm">
                <option value="announced">Announced</option>
                <option value="in_cinemas">In Cinemas</option>
                <option value="released">Released</option>
              </select>
            </label>
          </div>
          <div class="flex flex-wrap items-center justify-between gap-2 pt-1 border-t border-border">
            <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
              <input v-model="settingsForm.search_on_add" type="checkbox" class="accent-[var(--accent)]" />
              <span>Search automatically when missing movies are added</span>
            </label>
            <div class="flex items-center gap-2">
              <button
                type="button"
                class="btn btn-sm"
                :disabled="syncingId === String(col.id)"
                @click="handleSyncOne(col)"
              >
                <Loader2 v-if="syncingId === String(col.id)" class="h-3.5 w-3.5 animate-spin" />
                <RefreshCw v-else class="h-3.5 w-3.5" />
                <span>Sync TMDB</span>
              </button>
              <button
                type="button"
                class="btn btn-primary btn-sm"
                :disabled="savingId === String(col.id)"
                @click="saveSettings(col)"
              >
                Save Settings
              </button>
            </div>
          </div>
        </div>

        <!-- Always-Visible Horizontal Poster Strip (v1 Option A in Modernist Obi) -->
        <div class="p-4">
          <div
            v-if="col.parts && col.parts.length > 0"
            class="flex max-w-full gap-3 overflow-x-auto pb-1"
          >
            <div
              v-for="part in col.parts"
              :key="part.tmdb_movie_id"
              class="w-[120px] sm:w-[132px] shrink-0"
              :class="part.excluded && !part.media_item_id ? 'opacity-60' : ''"
            >
              <ObiPosterPlate
                :title="part.title"
                :year="part.year"
                :poster-url="part.poster_url"
                media-type="movie"
                :status="partStatus(part)"
                :versions="partChips(part)"
                @select="handlePartClick(part, col)"
              />
            </div>
          </div>
          <div v-else class="py-4 text-center text-xs text-muted font-mono">
            No parts synced for this collection yet. Open Settings and click Sync TMDB.
          </div>
        </div>
      </article>
    </div>

    <!-- Pagination -->
    <div v-if="totalPages > 1" class="flex items-center justify-between gap-2 pt-2">
      <button type="button" class="btn btn-sm" :disabled="page <= 1" @click="page -= 1">
        <ChevronLeft class="h-3.5 w-3.5" />
        <span>Previous</span>
      </button>
      <span class="font-mono text-xs tabular-nums text-muted">Page {{ page }} / {{ totalPages }}</span>
      <button type="button" class="btn btn-sm" :disabled="page >= totalPages" @click="page += 1">
        <span>Next</span>
        <ChevronRight class="h-3.5 w-3.5" />
      </button>
    </div>

    <AddMediaModal
      :open="addModalOpen"
      media-type="movie"
      :initial-selection="addSeed.selection ?? null"
      :library-id="addSeed.libraryId ?? null"
      @close="addModalOpen = false"
      @added="() => { addModalOpen = false; void loadPage(); }"
    />
  </div>
</template>
