<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import { Check, Film, Loader2, Search, Sparkles, Tv } from 'lucide-vue-next';
import ArchitecturalModal from '@/components/primitives/ArchitecturalModal.vue';
import { automaticSearch } from '@/api/acquisition';
import { listLibraries, type LibraryResponse } from '@/api/libraries';
import {
  lookupMedia,
  upsertMovie,
  upsertSeries,
  type MediaLookupResult,
  type MediaType,
} from '@/api/media';
import { listQualityProfiles, type QualityProfileResponse } from '@/api/quality';
import {
  createTarget,
  type MinimumAvailability,
  type MonitorPreset,
} from '@/api/targets';
import { ApiClientError } from '@/lib/api';

const props = withDefaults(
  defineProps<{
    open: boolean;
    mediaType?: 'movie' | 'series' | 'anime' | null;
    initialQuery?: string | null;
    initialTmdbId?: number | null;
    initialSelection?: MediaLookupResult | null;
    libraryId?: string | null;
  }>(),
  {
    mediaType: null,
    initialQuery: null,
    initialTmdbId: null,
    initialSelection: null,
    libraryId: null,
  },
);

const emit = defineEmits<{ close: []; added: [mediaItemId: string] }>();

const activeType = ref<MediaType>('movie');
const searchTerm = ref('');
const searching = ref(false);
const results = ref<MediaLookupResult[]>([]);
const selected = ref<MediaLookupResult | null>(null);
const errorMsg = ref('');

const libraries = ref<LibraryResponse[]>([]);
const profiles = ref<QualityProfileResponse[]>([]);
const loadingMeta = ref(false);

const chosenLibraryId = ref<string>('');
const chosenRootFolderId = ref<string>('');
const chosenProfileId = ref<string>('');
const folderName = ref('');
const monitored = ref(true);
const searchOnAdd = ref(true);
const monitorPreset = ref<MonitorPreset>('all');
const minimumAvailability = ref<MinimumAvailability>('released');
const submitting = ref(false);

const matchingLibraries = computed(() =>
  libraries.value.filter((l) => l.media_type === activeType.value),
);

const selectedLibrary = computed(
  () => matchingLibraries.value.find((l) => String(l.id) === chosenLibraryId.value) ?? null,
);

const rootFolders = computed(() => selectedLibrary.value?.root_folders ?? []);

function syncDefaultsForLibrary(): void {
  const lib = selectedLibrary.value ?? matchingLibraries.value[0] ?? null;
  if (!lib) {
    chosenLibraryId.value = '';
    chosenRootFolderId.value = '';
    return;
  }
  chosenLibraryId.value = String(lib.id);
  chosenRootFolderId.value = lib.root_folders[0] ? String(lib.root_folders[0].id) : '';
  chosenProfileId.value = lib.default_quality_profile_id
    ? String(lib.default_quality_profile_id)
    : profiles.value[0]
      ? String(profiles.value[0].id)
      : '';
  monitorPreset.value = lib.default_monitor_preset ?? 'all';
  minimumAvailability.value = lib.default_minimum_availability ?? 'released';
}

async function loadOptions(): Promise<void> {
  loadingMeta.value = true;
  try {
    const [libs, profs] = await Promise.all([listLibraries(), listQualityProfiles()]);
    libraries.value = libs;
    profiles.value = profs;
    if (props.libraryId) {
      const targetLib = libs.find((l) => String(l.id) === props.libraryId);
      if (targetLib) {
        activeType.value = targetLib.media_type;
        chosenLibraryId.value = String(targetLib.id);
      }
    }
    syncDefaultsForLibrary();
  } catch (err) {
    errorMsg.value =
      err instanceof ApiClientError ? err.message : 'Unable to load libraries and profiles.';
  } finally {
    loadingMeta.value = false;
  }
}

let lookupTimer: ReturnType<typeof setTimeout> | null = null;
let lookupSeq = 0;

function clearLookupTimer(): void {
  if (lookupTimer !== null) {
    clearTimeout(lookupTimer);
    lookupTimer = null;
  }
}

async function runLookup(): Promise<void> {
  clearLookupTimer();
  const term = searchTerm.value.trim();
  if (!term && !props.initialTmdbId) {
    results.value = [];
    searching.value = false;
    return;
  }
  const seq = ++lookupSeq;
  searching.value = true;
  errorMsg.value = '';
  try {
    const hits = await lookupMedia({
      term: term || undefined,
      tmdb_id: !term && props.initialTmdbId ? props.initialTmdbId : undefined,
      media_type: activeType.value,
    });
    if (seq !== lookupSeq) return;
    results.value = hits;
    if (props.initialTmdbId && !selected.value) {
      const exact = hits.find((h) => h.tmdb_id === props.initialTmdbId);
      if (exact) selectCandidate(exact);
    }
  } catch (err) {
    if (seq !== lookupSeq) return;
    errorMsg.value =
      err instanceof ApiClientError ? err.message : 'Lookup failed. Check metadata settings.';
  } finally {
    if (seq === lookupSeq) {
      searching.value = false;
    }
  }
}

function selectCandidate(hit: MediaLookupResult): void {
  selected.value = hit;
  folderName.value = hit.year ? `${hit.title} (${hit.year})` : hit.title;
  syncDefaultsForLibrary();
}

async function submitAdd(): Promise<void> {
  if (!selected.value || !selectedLibrary.value || !chosenRootFolderId.value) return;
  submitting.value = true;
  errorMsg.value = '';
  try {
    const hit = selected.value;
    const externalIds: Array<{ provider: 'tmdb_movie' | 'tmdb_tv' | 'tvdb' | 'imdb'; external_id: string }> = [];
    if (hit.tmdb_id) {
      externalIds.push({
        provider: activeType.value === 'movie' ? 'tmdb_movie' : 'tmdb_tv',
        external_id: String(hit.tmdb_id),
      });
    }
    if (hit.tvdb_id) {
      externalIds.push({ provider: 'tvdb', external_id: String(hit.tvdb_id) });
    }
    if (hit.imdb_id) {
      externalIds.push({ provider: 'imdb', external_id: hit.imdb_id });
    }

    let mediaItemId = hit.local_media_item_id ? String(hit.local_media_item_id) : '';
    if (!mediaItemId) {
      if (activeType.value === 'movie') {
        const created = await upsertMovie({
          title: hit.title,
          year: hit.year ?? undefined,
          overview: hit.overview ?? undefined,
          poster_url: hit.poster_url ?? undefined,
          external_ids: externalIds,
          aliases: [],
          genres: [],
          synced_now: false,
        });
        mediaItemId = String(created.id);
      } else {
        const created = await upsertSeries({
          media_type: activeType.value,
          title: hit.title,
          year: hit.year ?? undefined,
          overview: hit.overview ?? undefined,
          poster_url: hit.poster_url ?? undefined,
          series_type: activeType.value === 'anime' ? 'anime' : 'standard',
          episode_ordering: 'tmdb_aired',
          external_ids: externalIds,
          aliases: [],
          genres: [],
          synced_now: false,
        });
        mediaItemId = String(created.id);
      }
    }

    const createdTarget = await createTarget(mediaItemId, {
      library_id: Number(chosenLibraryId.value),
      root_folder_id: Number(chosenRootFolderId.value),
      label: 'Default',
      folder_path: folderName.value.trim() || hit.title,
      quality_profile_id: chosenProfileId.value ? Number(chosenProfileId.value) : null,
      monitored: monitored.value,
      monitor_preset: monitorPreset.value,
      minimum_availability: minimumAvailability.value,
      use_season_folders: activeType.value !== 'movie',
      source_kind: 'manual',
      tag_ids: [],
      inherit_library_defaults: !chosenProfileId.value,
    });

    if (searchOnAdd.value && monitored.value && createdTarget?.summary?.id) {
      void automaticSearch({ version_target_id: String(createdTarget.summary.id) }).catch(() => {});
    }

    emit('added', mediaItemId);
    emit('close');
  } catch (err) {
    errorMsg.value = err instanceof ApiClientError ? err.message : 'Failed to add title.';
  } finally {
    submitting.value = false;
  }
}

function clearSelection(): void {
  selected.value = null;
  if (results.value.length === 0 && searchTerm.value.trim().length >= 2) {
    void runLookup();
  }
}

watch(
  () => props.open,
  (isOpen) => {
    clearLookupTimer();
    if (!isOpen) {
      lookupSeq += 1;
      searching.value = false;
      return;
    }
    errorMsg.value = '';
    results.value = [];
    if (props.initialSelection) {
      activeType.value = props.mediaType ?? props.initialSelection.media_type;
      searchTerm.value = props.initialSelection.title;
      selectCandidate(props.initialSelection);
      void loadOptions().then(() => {
        syncDefaultsForLibrary();
      });
      return;
    }
    selected.value = null;
    activeType.value = props.mediaType ?? 'movie';
    searchTerm.value = props.initialQuery ?? '';
    void loadOptions().then(() => {
      if (searchTerm.value.trim() || props.initialTmdbId) {
        void runLookup();
      }
    });
  },
);

watch(searchTerm, (raw) => {
  if (!props.open) return;
  if (selected.value && raw === selected.value.title) return;
  clearLookupTimer();
  const trimmed = raw.trim();
  if (!trimmed) {
    lookupSeq += 1;
    results.value = [];
    selected.value = null;
    searching.value = false;
    errorMsg.value = '';
    return;
  }
  if (trimmed.length < 2) {
    return;
  }
  lookupTimer = setTimeout(() => {
    lookupTimer = null;
    void runLookup();
  }, 300);
});

watch(activeType, (next, prev) => {
  const switchingTvKind =
    selected.value !== null &&
    (prev === 'series' || prev === 'anime') &&
    (next === 'series' || next === 'anime');
  if (switchingTvKind) {
    syncDefaultsForLibrary();
    return;
  }
  selected.value = null;
  results.value = [];
  syncDefaultsForLibrary();
  if (props.open && searchTerm.value.trim().length >= 2) {
    void runLookup();
  }
});

onBeforeUnmount(() => {
  clearLookupTimer();
  lookupSeq += 1;
});

watch(chosenLibraryId, () => {
  const lib = selectedLibrary.value;
  if (lib) {
    chosenRootFolderId.value = lib.root_folders[0] ? String(lib.root_folders[0].id) : '';
  }
});
</script>

<template>
  <ArchitecturalModal :open="open" title="Add Title" size="lg" @close="emit('close')">
    <div class="space-y-4">
      <!-- Media Type Switcher (hidden for pre-selected movies; Series/Anime toggle shown for TV) -->
      <div v-if="!selected || selected.media_type !== 'movie'" class="flex flex-wrap items-center gap-1.5">
        <button
          v-for="opt in (selected
            ? [
                { value: 'series', label: 'Series', icon: Tv },
                { value: 'anime', label: 'Anime', icon: Sparkles },
              ]
            : [
                { value: 'movie', label: 'Movie', icon: Film },
                { value: 'series', label: 'Series', icon: Tv },
                { value: 'anime', label: 'Anime', icon: Sparkles },
              ]) as ReadonlyArray<{ value: MediaType; label: string; icon: typeof Film }>"
          :key="opt.value"
          type="button"
          class="inline-flex h-9 items-center gap-1.5 border px-3 text-xs font-medium rounded-ui cursor-pointer"
          :class="
            activeType === opt.value
              ? 'border-accent bg-accent text-accent-fg'
              : 'border-border bg-bg text-fg hover:border-border-strong'
          "
          @click="activeType = opt.value"
        >
          <component :is="opt.icon" class="h-3.5 w-3.5" />
          {{ opt.label }}
        </button>
      </div>

      <!-- Search Form (shown only when choosing a title) -->
      <form v-if="!selected" class="flex flex-col gap-2 sm:flex-row" @submit.prevent="runLookup">
        <div class="relative flex-1">
          <Search class="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-muted" />
          <input
            v-model="searchTerm"
            type="text"
            placeholder="Search by title, tmdb:12345, or imdb:tt..."
            class="h-10 sm:h-9 w-full border border-border bg-bg pl-9 pr-9 text-base sm:text-sm text-fg rounded-ui focus:border-border-strong focus:outline-none"
          />
          <Loader2
            v-if="searching"
            class="pointer-events-none absolute right-3 top-1/2 h-3.5 w-3.5 -translate-y-1/2 animate-spin text-muted"
          />
        </div>
        <button
          type="submit"
          :disabled="searching || !searchTerm.trim()"
          class="inline-flex h-10 sm:h-9 items-center justify-center gap-1.5 bg-accent px-4 text-xs font-semibold text-accent-fg rounded-ui cursor-pointer disabled:opacity-50"
        >
          <Loader2 v-if="searching" class="h-3.5 w-3.5 animate-spin" />
          Search
        </button>
      </form>

      <div
        v-if="errorMsg"
        role="alert"
        class="border border-err/50 bg-err-soft px-3 py-2 text-xs text-err rounded-ui"
      >
        {{ errorMsg }}
      </div>

      <!-- Selected Candidate Configuration -->
      <div v-if="selected" class="space-y-4 border border-border-strong bg-obi p-4 rounded-ui">
        <div class="flex items-start justify-between gap-3">
          <div class="flex items-start gap-3 min-w-0">
            <img
              v-if="selected.poster_url"
              :src="selected.poster_url"
              :alt="selected.title"
              class="h-20 w-14 shrink-0 border border-border object-cover rounded-ui"
            />
            <div class="min-w-0 space-y-1">
              <div class="flex flex-wrap items-center gap-2">
                <h3 class="text-sm font-semibold text-fg">{{ selected.title }}</h3>
                <span v-if="selected.year" class="font-mono text-xs text-muted tabular-nums">
                  {{ selected.year }}
                </span>
              </div>
              <p v-if="selected.overview" class="line-clamp-3 text-xs text-muted">
                {{ selected.overview }}
              </p>
            </div>
          </div>
          <button
            type="button"
            class="shrink-0 text-xs text-muted hover:text-fg underline cursor-pointer"
            @click="clearSelection"
          >
            Change
          </button>
        </div>

        <div v-if="matchingLibraries.length === 0" class="border border-warn/50 bg-warn-soft p-3 text-xs text-warn rounded-ui">
          No {{ activeType }} library is configured yet. Create one in Settings → Libraries first.
        </div>

        <div v-else class="grid gap-3 sm:grid-cols-2">
          <div class="space-y-1">
            <label class="block font-mono text-[10px] uppercase tracking-wider text-muted">
              Library
            </label>
            <select
              v-model="chosenLibraryId"
              class="h-10 sm:h-9 w-full border border-border bg-bg px-2.5 text-base sm:text-sm text-fg rounded-ui"
            >
              <option v-for="lib in matchingLibraries" :key="String(lib.id)" :value="String(lib.id)">
                {{ lib.name }}
              </option>
            </select>
          </div>

          <div class="space-y-1">
            <label class="block font-mono text-[10px] uppercase tracking-wider text-muted">
              Root Folder
            </label>
            <select
              v-model="chosenRootFolderId"
              class="h-10 sm:h-9 w-full border border-border bg-bg px-2.5 text-base sm:text-sm text-fg rounded-ui"
            >
              <option v-for="rf in rootFolders" :key="String(rf.id)" :value="String(rf.id)">
                {{ rf.path }}
              </option>
            </select>
          </div>

          <div class="space-y-1">
            <label class="block font-mono text-[10px] uppercase tracking-wider text-muted">
              Quality Profile
            </label>
            <select
              v-model="chosenProfileId"
              class="h-10 sm:h-9 w-full border border-border bg-bg px-2.5 text-base sm:text-sm text-fg rounded-ui"
            >
              <option value="">Library Default</option>
              <option v-for="p in profiles" :key="String(p.id)" :value="String(p.id)">
                {{ p.name }}
              </option>
            </select>
          </div>

          <div class="space-y-1">
            <label class="block font-mono text-[10px] uppercase tracking-wider text-muted">
              Folder Name
            </label>
            <input
              v-model="folderName"
              type="text"
              class="h-10 sm:h-9 w-full border border-border bg-bg px-2.5 text-base sm:text-sm text-fg rounded-ui"
            />
          </div>

          <div v-if="activeType === 'movie'" class="space-y-1">
            <label class="block font-mono text-[10px] uppercase tracking-wider text-muted">
              Minimum Availability
            </label>
            <select
              v-model="minimumAvailability"
              class="h-10 sm:h-9 w-full border border-border bg-bg px-2.5 text-base sm:text-sm text-fg rounded-ui"
            >
              <option value="announced">Announced</option>
              <option value="in_cinemas">In Cinemas</option>
              <option value="released">Released</option>
            </select>
          </div>

          <div v-else class="space-y-1">
            <label class="block font-mono text-[10px] uppercase tracking-wider text-muted">
              Monitor Preset
            </label>
            <select
              v-model="monitorPreset"
              class="h-10 sm:h-9 w-full border border-border bg-bg px-2.5 text-base sm:text-sm text-fg rounded-ui"
            >
              <option value="all">All Episodes</option>
              <option value="future">Future Episodes</option>
              <option value="missing">Missing Episodes</option>
              <option value="first_season">First Season</option>
              <option value="latest_season">Latest Season</option>
              <option value="pilot">Pilot Only</option>
              <option value="none">None</option>
            </select>
          </div>

          <div class="space-y-2 pt-3 sm:col-span-2">
            <label class="flex items-center gap-2 text-xs text-fg cursor-pointer">
              <input v-model="monitored" type="checkbox" class="h-4 w-4 accent-accent" />
              Monitor for automatic downloads
            </label>
            <label class="flex items-center gap-2 text-xs text-fg cursor-pointer">
              <input v-model="searchOnAdd" type="checkbox" class="h-4 w-4 accent-accent" :disabled="!monitored" />
              Search for missing media immediately after adding
            </label>
          </div>
        </div>
      </div>

      <!-- Lookup Results List -->
      <div v-else-if="results.length > 0" class="max-h-80 divide-y divide-border overflow-y-auto border border-border rounded-ui">
        <button
          v-for="hit in results"
          :key="`${hit.media_type}:${hit.tmdb_id ?? hit.title}`"
          type="button"
          class="flex w-full items-start gap-3 bg-card p-3 text-left hover:bg-obi cursor-pointer"
          @click="selectCandidate(hit)"
        >
          <img
            v-if="hit.poster_url"
            :src="hit.poster_url"
            :alt="hit.title"
            class="h-16 w-11 shrink-0 border border-border object-cover rounded-ui"
          />
          <div v-else class="flex h-16 w-11 shrink-0 items-center justify-center border border-border bg-obi text-muted rounded-ui">
            <Film v-if="hit.media_type === 'movie'" class="h-4 w-4" />
            <Tv v-else class="h-4 w-4" />
          </div>
          <div class="min-w-0 flex-1 space-y-1">
            <div class="flex flex-wrap items-center gap-2">
              <span class="truncate text-xs font-semibold text-fg">{{ hit.title }}</span>
              <span v-if="hit.year" class="font-mono text-[11px] text-muted tabular-nums">
                {{ hit.year }}
              </span>
              <span
                v-if="hit.local_media_item_id"
                class="inline-flex items-center gap-1 border border-ok/40 bg-ok-soft px-1.5 py-0.5 font-mono text-[10px] text-ok rounded-ui"
              >
                <Check class="h-2.5 w-2.5" />
                In Catalog
              </span>
            </div>
            <p v-if="hit.overview" class="line-clamp-2 text-xs text-muted">
              {{ hit.overview }}
            </p>
          </div>
        </button>
      </div>

      <p v-else-if="!searching && !loadingMeta" class="text-xs text-muted">
        Search for a movie, series, or anime to add to one of your libraries.
      </p>
    </div>

    <template #footer>
      <div class="flex items-center justify-end gap-2">
        <button
          type="button"
          class="h-9 border border-border bg-bg px-3.5 text-xs font-medium text-fg hover:border-border-strong rounded-ui cursor-pointer"
          @click="emit('close')"
        >
          Cancel
        </button>
        <button
          type="button"
          :disabled="!selected || !chosenRootFolderId || submitting"
          class="inline-flex h-9 items-center gap-1.5 bg-accent px-4 text-xs font-semibold text-accent-fg rounded-ui cursor-pointer disabled:opacity-50"
          @click="submitAdd"
        >
          <Loader2 v-if="submitting" class="h-3.5 w-3.5 animate-spin" />
          Add to Library
        </button>
      </div>
    </template>
  </ArchitecturalModal>
</template>
