<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import {
  ChevronDown,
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
import {
  getCollection,
  listCollections,
  updateCollection,
  upsertMovie,
  type CollectionDetailResponse,
  type CollectionPartResponse,
  type CollectionSummaryResponse,
} from '@/api/media';
import { listQualityProfiles, type QualityProfileResponse } from '@/api/quality';
import { createTarget, type MinimumAvailability } from '@/api/targets';
import { ApiClientError } from '@/lib/api';
import { useAuthStore } from '@/stores/auth';
import { useShellStore } from '@/stores/shell';

const route = useRoute();
const router = useRouter();
const auth = useAuthStore();
const shell = useShellStore();
const canManage = computed(() => auth.hasPermission('library.manage') && auth.canWrite);

const loading = ref(true);
const error = ref('');
const page = ref(1);
const pageSize = 24;
const total = ref(0);
const collections = ref<CollectionSummaryResponse[]>([]);
const detailsMap = ref<Record<string, CollectionDetailResponse>>({});
const loadingDetailId = ref<string | null>(null);
const expandedIds = ref<Set<string>>(new Set());
const settingsOpenId = ref<string | null>(null);
const savingId = ref<string | null>(null);
const addingMissingId = ref<string | null>(null);
const notice = ref('');

const filterMode = ref<'all' | 'monitored' | 'missing'>('all');
const searchQuery = ref('');
const profiles = ref<QualityProfileResponse[]>([]);

const addModalOpen = ref(false);
const addSeed = ref<{ query?: string; tmdbId?: number; libraryId?: string }>({});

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
    if (filterMode.value === 'missing' && c.available_count >= c.part_count) return false;
    if (q) {
      const detail = detailsMap.value[String(c.id)];
      const inTitle = c.title.toLowerCase().includes(q);
      const inParts = detail?.parts.some((p) => p.title.toLowerCase().includes(q)) ?? false;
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
    missing += Math.max(0, c.part_count - c.available_count);
  }
  return { monitored, missing };
});

const totalPages = computed(() => Math.max(1, Math.ceil(total.value / pageSize)));

async function loadPage(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    const res = await listCollections({ page: page.value, page_size: pageSize });
    collections.value = res.items;
    total.value = res.total;

    const focusId = route.query.id ? String(route.query.id) : null;
    if (focusId && res.items.some((c) => String(c.id) === focusId)) {
      await expandCollection(focusId);
    }
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load collections.';
  } finally {
    loading.value = false;
  }
}

async function expandCollection(id: string): Promise<void> {
  const next = new Set(expandedIds.value);
  if (next.has(id)) {
    next.delete(id);
    expandedIds.value = next;
    return;
  }
  next.add(id);
  expandedIds.value = next;
  if (!detailsMap.value[id]) {
    loadingDetailId.value = id;
    try {
      const detail = await getCollection(id);
      detailsMap.value = { ...detailsMap.value, [id]: detail };
    } finally {
      loadingDetailId.value = null;
    }
  }
}

async function toggleMonitor(c: CollectionSummaryResponse): Promise<void> {
  if (!canManage.value) return;
  const id = String(c.id);
  savingId.value = id;
  try {
    const updated = await updateCollection(id, { monitored: !c.monitored });
    collections.value = collections.value.map((x) => (String(x.id) === id ? updated.summary : x));
    detailsMap.value = { ...detailsMap.value, [id]: updated };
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
  settingsForm.library_id = c.library_id ? String(c.library_id) : movieLibraries.value[0] ? String(movieLibraries.value[0].id) : '';
  settingsForm.root_folder_id = c.root_folder_id ? String(c.root_folder_id) : '';
  settingsForm.quality_profile_id = c.quality_profile_id ? String(c.quality_profile_id) : '';
  settingsForm.minimum_availability = c.minimum_availability;
  settingsForm.search_on_add = c.search_on_add;
}

async function saveSettings(c: CollectionSummaryResponse): Promise<void> {
  const id = String(c.id);
  savingId.value = id;
  try {
    const updated = await updateCollection(id, {
      library_id: settingsForm.library_id || null,
      root_folder_id: settingsForm.root_folder_id || null,
      quality_profile_id: settingsForm.quality_profile_id || null,
      minimum_availability: settingsForm.minimum_availability,
      search_on_add: settingsForm.search_on_add,
    });
    collections.value = collections.value.map((x) => (String(x.id) === id ? updated.summary : x));
    detailsMap.value = { ...detailsMap.value, [id]: updated };
    settingsOpenId.value = null;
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
    const detail = detailsMap.value[id] ?? (await getCollection(id));
    detailsMap.value = { ...detailsMap.value, [id]: detail };
    const missingParts = detail.parts.filter((p) => !p.media_item_id);
    let added = 0;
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
      await createTarget(String(created.id), {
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
      added += 1;
    }
    const refreshed = await getCollection(id);
    detailsMap.value = { ...detailsMap.value, [id]: refreshed };
    collections.value = collections.value.map((x) => (String(x.id) === id ? refreshed.summary : x));
    notice.value = `Added ${added} missing movie(s) from "${col.title}".`;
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
  if (!canManage.value) return;
  addSeed.value = {
    query: part.title,
    tmdbId: part.tmdb_movie_id,
    libraryId: col.library_id ? String(col.library_id) : undefined,
  };
  addModalOpen.value = true;
}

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
        { label: `${summaryStats.missing} missing parts`, tone: summaryStats.missing > 0 ? 'warn' : 'ok' },
      ]"
    >
      <template #filters>
        <div class="flex items-center gap-1">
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
            placeholder="Search collections…"
          />
        </div>
      </template>

      <template #actions>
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
      v-if="!loading && filteredCollections.length === 0"
      class="border border-dashed border-border rounded-ui py-12 text-center text-sm text-muted"
    >
      No collections match the current filter.
    </div>

    <div v-else class="space-y-3">
      <article
        v-for="col in filteredCollections"
        :key="String(col.id)"
        class="border border-border bg-card rounded-ui overflow-hidden"
      >
        <!-- Header Strip -->
        <header class="flex flex-wrap items-center justify-between gap-2 bg-obi px-4 py-2.5 border-b border-border">
          <button
            type="button"
            class="flex items-center gap-2 min-w-0 flex-1 text-left cursor-pointer"
            @click="expandCollection(String(col.id))"
          >
            <ChevronDown
              v-if="expandedIds.has(String(col.id))"
              class="h-4 w-4 shrink-0 text-muted"
            />
            <ChevronRight v-else class="h-4 w-4 shrink-0 text-muted" />
            <span class="text-sm font-semibold text-fg truncate">{{ col.title }}</span>
            <span class="px-1.5 py-0.5 font-mono text-[11px] tabular-nums border border-border bg-card text-fg rounded-chip shrink-0">
              {{ col.available_count }} / {{ col.part_count }}
            </span>
            <span
              v-if="col.part_count - col.available_count > 0"
              class="px-1.5 py-0.5 font-mono text-[10px] tabular-nums bg-warn-soft text-warn border border-warn/30 rounded-chip shrink-0"
            >
              {{ col.part_count - col.available_count }} missing
            </span>
          </button>

          <div v-if="canManage" class="flex items-center gap-1.5 shrink-0">
            <button
              v-if="col.part_count - col.available_count > 0"
              type="button"
              class="btn btn-sm btn-primary"
              :disabled="addingMissingId === String(col.id)"
              @click="handleAddAllMissing(col)"
            >
              <Loader2 v-if="addingMissingId === String(col.id)" class="h-3.5 w-3.5 animate-spin" />
              <Plus v-else class="h-3.5 w-3.5" />
              <span>Add Missing</span>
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
              @click="openSettings(col)"
            >
              <Settings2 class="h-3.5 w-3.5" />
              <span>Settings</span>
            </button>
          </div>
        </header>

        <!-- Inline Settings Drawer -->
        <div
          v-if="settingsOpenId === String(col.id)"
          class="p-4 border-b border-border bg-bg space-y-3"
        >
          <div class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-3">
            <label class="block space-y-1">
              <span class="micro-label">Library</span>
              <select v-model="settingsForm.library_id" class="field text-base sm:text-sm">
                <option value="">Default</option>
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
                <option value="">Default</option>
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
          <div class="flex flex-wrap items-center justify-between gap-2">
            <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
              <input v-model="settingsForm.search_on_add" type="checkbox" class="accent-[var(--accent)]" />
              <span>Search automatically when missing movies are added</span>
            </label>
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

        <!-- Parts Rail -->
        <div v-if="expandedIds.has(String(col.id))" class="p-4">
          <div
            v-if="loadingDetailId === String(col.id)"
            class="py-6 flex items-center justify-center gap-2 text-xs font-mono text-muted"
          >
            <Loader2 class="h-4 w-4 animate-spin text-accent" />
            <span>Loading collection movies…</span>
          </div>
          <div
            v-else-if="detailsMap[String(col.id)]?.parts.length"
            class="grid grid-cols-2 sm:grid-cols-4 md:grid-cols-6 gap-3"
          >
            <ObiPosterPlate
              v-for="part in detailsMap[String(col.id)].parts"
              :key="part.tmdb_movie_id"
              :title="part.title"
              :year="part.year"
              :poster-url="part.poster_url"
              media-type="movie"
              :status="part.media_item_id ? 'ok' : 'accent'"
              :versions="[
                {
                  label: part.media_item_id ? 'In Library' : canManage ? '+ Add' : 'Missing',
                  tone: part.media_item_id ? 'ok' : 'accent',
                },
              ]"
              @select="handlePartClick(part, col)"
            />
          </div>
          <div v-else class="py-4 text-center text-xs text-muted font-mono">
            No parts synced for this collection.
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
      :initial-query="addSeed.query ?? null"
      :initial-tmdb-id="addSeed.tmdbId ?? null"
      :library-id="addSeed.libraryId ?? null"
      @close="addModalOpen = false"
      @added="() => { addModalOpen = false; void loadPage(); }"
    />
  </div>
</template>
