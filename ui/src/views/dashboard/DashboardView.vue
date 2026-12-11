<script setup lang="ts">
import { computed, onMounted, ref } from 'vue';
import { RouterLink, useRouter } from 'vue-router';
import {
  ArrowRight,
  CheckCircle2,
  Circle,
  Loader2,
  Plus,
  RefreshCw,
  RotateCcw,
  SlidersHorizontal,
  X,
} from 'lucide-vue-next';
import DashboardActivityWidgets from '@/components/dashboard/DashboardActivityWidgets.vue';
import DashboardKpiStrip from '@/components/dashboard/DashboardKpiStrip.vue';
import DashboardWidgetFrame from '@/components/dashboard/DashboardWidgetFrame.vue';
import AddMediaModal from '@/components/media/AddMediaModal.vue';
import CommandBar from '@/components/primitives/CommandBar.vue';
import ObiPosterPlate from '@/components/primitives/ObiPosterPlate.vue';
import { getQueue, listDownloadClients, listIndexers, type QueueEntryResponse } from '@/api/acquisition';
import {
  getDashboard,
  getDiscoverShelves,
  getWantedCutoff,
  getWantedMissing,
  type DashboardResponse,
  type DiscoverEntryResponse,
  type WantedItemResponse,
} from '@/api/dashboard';
import { listMediaServers, listNotificationChannels } from '@/api/integrations';
import { browseLibrary, scanAllLibraries, type BrowseTargetCardResponse } from '@/api/libraries';
import type { MediaLookupResult } from '@/api/media';
import { getMetadataSettings } from '@/api/settings';
import {
  getDiskSpace,
  listSchedules,
  type DiskSpaceResponse,
  type JobScheduleResponse,
} from '@/api/system';
import { useSseEvent } from '@/composables/useSseEvent';
import { useAuthStore } from '@/stores/auth';
import { useDashboardStore, type DashboardPresetId } from '@/stores/dashboard';
import { useJobsStore } from '@/stores/jobs';
import { useShellStore } from '@/stores/shell';

const router = useRouter();
const auth = useAuthStore();
const shell = useShellStore();
const jobs = useJobsStore();
const dashStore = useDashboardStore();

const loading = ref(true);
const scanningAll = ref(false);
const addModalOpen = ref(false);
const addModalSeed = ref<{
  mediaType?: 'movie' | 'series' | 'anime';
  query?: string;
  tmdbId?: number;
  selection?: MediaLookupResult;
}>({});

const dashboard = ref<DashboardResponse | null>(null);
const queue = ref<QueueEntryResponse[]>([]);
const missingItems = ref<WantedItemResponse[]>([]);
const cutoffItems = ref<WantedItemResponse[]>([]);
const recentItems = ref<BrowseTargetCardResponse[]>([]);
const discoverItems = ref<DiscoverEntryResponse[]>([]);
const diskSpaces = ref<DiskSpaceResponse[]>([]);
const schedules = ref<JobScheduleResponse[]>([]);

const recentFilter = ref<'all' | 'movie' | 'tv'>('all');
const discoverShelf = ref<'trending' | 'tv'>('trending');

// Setup checklist state (system.settings gated)
const checklist = ref<Array<{ key: string; label: string; to: string; done: boolean }>>([]);

const canManageLibrary = computed(() => auth.hasPermission('library.manage') && auth.canWrite);
const canManageSystem = computed(() => auth.hasPermission('system.settings'));

const queueSpeedBps = computed(() =>
  queue.value.reduce((acc, e) => acc + (e.item.download_speed_bps || 0), 0),
);

const filteredRecent = computed(() => {
  if (recentFilter.value === 'all') return recentItems.value.slice(0, 12);
  if (recentFilter.value === 'movie') return recentItems.value.filter((i) => i.media_type === 'movie').slice(0, 12);
  return recentItems.value.filter((i) => i.media_type !== 'movie').slice(0, 12);
});

const showChecklist = computed(
  () =>
    canManageSystem.value &&
    !dashStore.checklistDismissed &&
    checklist.value.length > 0 &&
    checklist.value.some((item) => !item.done),
);

const presets: Array<{ id: DashboardPresetId; label: string }> = [
  { id: 'balanced', label: 'Balanced' },
  { id: 'focused', label: 'Focused' },
  { id: 'discover', label: 'Discover' },
  { id: 'complete', label: 'Complete' },
];

async function loadDashboardData(): Promise<void> {
  loading.value = !dashboard.value;
  const tasks = [
    getDashboard(),
    auth.hasPermission('queue.view') ? getQueue() : Promise.resolve([] as QueueEntryResponse[]),
    getWantedMissing({ page: 1, page_size: 10 }),
    getWantedCutoff({ page: 1, page_size: 10 }),
    browseLibrary({ page: 1, page_size: 18, sort: 'added_desc' }),
    getDiscoverShelves({ shelf: discoverShelf.value }),
    canManageSystem.value ? getDiskSpace() : Promise.resolve([] as DiskSpaceResponse[]),
    canManageSystem.value ? listSchedules() : Promise.resolve([] as JobScheduleResponse[]),
  ] as const;

  const [dashRes, queueRes, missRes, cutRes, recRes, discRes, diskRes, schedRes] =
    await Promise.allSettled(tasks);

  if (dashRes.status === 'fulfilled') dashboard.value = dashRes.value;
  if (queueRes.status === 'fulfilled') queue.value = queueRes.value;
  if (missRes.status === 'fulfilled') missingItems.value = missRes.value.items;
  if (cutRes.status === 'fulfilled') cutoffItems.value = cutRes.value.items;
  if (recRes.status === 'fulfilled') recentItems.value = recRes.value.items;
  if (discRes.status === 'fulfilled') discoverItems.value = discRes.value;
  if (diskRes.status === 'fulfilled') diskSpaces.value = diskRes.value;
  if (schedRes.status === 'fulfilled') schedules.value = schedRes.value;

  loading.value = false;
}

async function loadChecklist(): Promise<void> {
  if (!canManageSystem.value || dashStore.checklistDismissed) return;
  const [metaRes, clientRes, idxRes, srvRes, notifRes] = await Promise.allSettled([
    getMetadataSettings(),
    listDownloadClients(),
    listIndexers(),
    listMediaServers(),
    listNotificationChannels(),
  ]);
  checklist.value = [
    {
      key: 'tmdb',
      label: 'TMDB Metadata',
      to: '/settings/metadata',
      done: metaRes.status === 'fulfilled' && metaRes.value.has_tmdb_api_key,
    },
    {
      key: 'libraries',
      label: 'Libraries',
      to: '/settings/libraries',
      done: shell.libraries.length > 0,
    },
    {
      key: 'clients',
      label: 'Download Clients',
      to: '/settings/downloads',
      done: clientRes.status === 'fulfilled' && clientRes.value.length > 0,
    },
    {
      key: 'indexers',
      label: 'Indexers',
      to: '/settings/indexers',
      done: idxRes.status === 'fulfilled' && idxRes.value.length > 0,
    },
    {
      key: 'servers',
      label: 'Media Servers',
      to: '/settings/media-servers',
      done: srvRes.status === 'fulfilled' && srvRes.value.length > 0,
    },
    {
      key: 'notifications',
      label: 'Notifications',
      to: '/settings/notifications',
      done: notifRes.status === 'fulfilled' && notifRes.value.length > 0,
    },
  ];
}

async function switchDiscoverKind(shelf: 'trending' | 'tv'): Promise<void> {
  discoverShelf.value = shelf;
  try {
    discoverItems.value = await getDiscoverShelves({ shelf });
  } catch {
    discoverItems.value = [];
  }
}

async function handleScanAll(): Promise<void> {
  if (!canManageLibrary.value || scanningAll.value) return;
  scanningAll.value = true;
  try {
    const res = await scanAllLibraries();
    jobs.track(String(res.job_id), 'library_scan_all');
  } finally {
    scanningAll.value = false;
  }
}

function openAddTitle(seed?: {
  mediaType?: 'movie' | 'series' | 'anime';
  query?: string;
  tmdbId?: number;
  selection?: MediaLookupResult;
}): void {
  addModalSeed.value = seed ?? {};
  addModalOpen.value = true;
}

function handleDiscoverSelect(entry: DiscoverEntryResponse): void {
  if (entry.in_library && entry.media_item_id) {
    void router.push(`/media/${entry.media_item_id}`);
    return;
  }
  if (!canManageLibrary.value) return;
  const mediaType: 'movie' | 'series' = entry.media_type === 'tv' ? 'series' : 'movie';
  const year = entry.release_date ? Number(entry.release_date.slice(0, 4)) || null : null;
  openAddTitle({
    mediaType,
    query: entry.title,
    tmdbId: entry.tmdb_id,
    selection: {
      media_type: mediaType,
      title: entry.title,
      year,
      overview: entry.overview ?? null,
      poster_url: entry.poster_url ?? null,
      tmdb_id: entry.tmdb_id,
      tvdb_id: null,
      imdb_id: null,
      local_media_item_id: entry.media_item_id ?? null,
    },
  });
}

function cardTone(card: BrowseTargetCardResponse): 'ok' | 'warn' | 'err' | 'muted' {
  if (!card.monitored) return 'muted';
  if (card.cutoff_met) return 'ok';
  if (card.file_count > 0) return 'warn';
  return 'err';
}

onMounted(() => {
  dashStore.hydrateFromPreferences();
  void loadDashboardData();
  void loadChecklist();
});

useSseEvent('media.updated', () => void loadDashboardData());
useSseEvent('download.imported', () => void loadDashboardData());
useSseEvent('queue.updated', () => {
  if (auth.hasPermission('queue.view')) void getQueue().then((q) => (queue.value = q)).catch(() => {});
});
</script>

<template>
  <div class="space-y-5 min-w-0">
    <!-- Topbar Command Controls (no duplicate H1; Topbar owns OVERVIEW / Dashboard) -->
    <CommandBar
      :metrics="
        dashboard
          ? [
              { label: `${dashboard.total_targets} targets` },
              { label: `${dashboard.active_downloads} active`, tone: dashboard.active_downloads > 0 ? 'accent' : 'muted' },
            ]
          : []
      "
    >
      <template #actions>
        <button
          v-if="canManageLibrary"
          type="button"
          class="btn"
          :disabled="scanningAll"
          @click="handleScanAll"
        >
          <Loader2 v-if="scanningAll" class="h-3.5 w-3.5 animate-spin" />
          <RefreshCw v-else class="h-3.5 w-3.5" />
          <span>Scan All</span>
        </button>

        <button
          v-if="canManageLibrary"
          type="button"
          class="btn btn-primary"
          @click="openAddTitle()"
        >
          <Plus class="h-3.5 w-3.5" />
          <span>Add Title</span>
        </button>

        <button
          type="button"
          class="btn"
          :class="dashStore.customizeMode ? 'border-accent bg-obi text-fg' : ''"
          @click="dashStore.customizeMode = !dashStore.customizeMode"
        >
          <SlidersHorizontal class="h-3.5 w-3.5" />
          <span>{{ dashStore.customizeMode ? 'Done' : 'Customize' }}</span>
        </button>
      </template>

      <!-- Live SSE Scan Progress Strip -->
      <template v-if="jobs.activeScans.length > 0" #banner>
        <div
          v-for="scan in jobs.activeScans"
          :key="scan.jobId"
          class="border border-accent/40 bg-obi px-3 py-2 rounded-ui space-y-1"
        >
          <div class="flex items-center justify-between gap-2 font-mono text-xs">
            <span class="text-fg truncate">{{ scan.message || 'Scanning libraries…' }}</span>
            <span v-if="scan.total > 0" class="tabular-nums text-muted shrink-0">
              {{ scan.current }} / {{ scan.total }}
            </span>
          </div>
          <div class="h-1 w-full bg-chip rounded-[1px] overflow-hidden">
            <div
              class="h-full bg-accent transition-all"
              :style="{ width: `${scan.total > 0 ? Math.min(100, Math.round((scan.current / scan.total) * 100)) : 35}%` }"
            />
          </div>
        </div>
      </template>
    </CommandBar>

    <!-- Customize Toolbar: Presets + Hidden Widgets Tray -->
    <section
      v-if="dashStore.customizeMode"
      class="border border-dashed border-accent bg-card rounded-ui p-3.5 space-y-3"
    >
      <div class="flex flex-wrap items-center justify-between gap-2">
        <div class="flex flex-wrap items-center gap-1.5">
          <span class="micro-label mr-1">PRESETS</span>
          <button
            v-for="p in presets"
            :key="p.id"
            type="button"
            class="px-2.5 py-1 text-xs font-mono border rounded-ui cursor-pointer"
            :class="
              dashStore.preset === p.id
                ? 'border-accent bg-accent text-accent-fg'
                : 'border-border bg-bg text-muted hover:text-fg'
            "
            @click="dashStore.applyPreset(p.id)"
          >
            {{ p.label }}
          </button>
        </div>

        <button type="button" class="btn btn-sm" @click="dashStore.resetDefaults()">
          <RotateCcw class="h-3.5 w-3.5" />
          <span>Reset Defaults</span>
        </button>
      </div>

      <div v-if="dashStore.hiddenWidgets.length > 0" class="flex flex-wrap items-center gap-1.5 pt-2 border-t border-border">
        <span class="micro-label mr-1">HIDDEN WIDGETS</span>
        <button
          v-for="w in dashStore.hiddenWidgets"
          :key="w.id"
          type="button"
          class="inline-flex items-center gap-1 px-2 py-1 text-xs font-mono border border-border bg-bg text-fg hover:border-accent rounded-chip cursor-pointer"
          @click="dashStore.setEnabled(w.id, true)"
        >
          <Plus class="h-3 w-3 text-accent" />
          <span>{{ w.title }}</span>
        </button>
      </div>
    </section>

    <!-- Dismissible Setup Checklist (system.settings gated) -->
    <section
      v-if="showChecklist"
      class="border border-border bg-card rounded-ui overflow-hidden"
    >
      <header class="flex items-center justify-between gap-2 border-b border-border bg-obi px-3.5 py-2">
        <span class="micro-label">SETUP CHECKLIST</span>
        <div class="flex items-center gap-3">
          <RouterLink
            to="/setup?wizard=1"
            class="inline-flex items-center gap-1 font-mono text-[11px] text-accent hover:underline"
          >
            <span>Launch Setup Wizard</span>
            <ArrowRight class="h-3 w-3" />
          </RouterLink>
          <button
            type="button"
            class="text-muted hover:text-fg cursor-pointer"
            aria-label="Dismiss setup checklist"
            @click="dashStore.dismissChecklist()"
          >
            <X class="h-3.5 w-3.5" />
          </button>
        </div>
      </header>
      <div class="grid grid-cols-2 sm:grid-cols-3 lg:grid-cols-6 divide-y sm:divide-y-0 sm:divide-x divide-border">
        <RouterLink
          v-for="step in checklist"
          :key="step.key"
          :to="step.to"
          class="px-3 py-2.5 flex items-center gap-2 text-xs hover:bg-obi/50 transition-colors min-w-0"
        >
          <CheckCircle2 v-if="step.done" class="h-3.5 w-3.5 shrink-0 text-ok" />
          <Circle v-else class="h-3.5 w-3.5 shrink-0 text-subtle" />
          <span class="truncate" :class="step.done ? 'text-muted line-through' : 'text-fg font-medium'">
            {{ step.label }}
          </span>
        </RouterLink>
      </div>
    </section>

    <!-- 2-Column Architectural Widget Grid -->
    <div v-if="loading && !dashboard" class="py-16 flex flex-col items-center justify-center gap-2 text-muted">
      <Loader2 class="h-6 w-6 animate-spin text-accent" />
      <span class="font-mono text-xs">Loading dashboard…</span>
    </div>

    <div v-else class="grid grid-cols-1 lg:grid-cols-2 gap-4 items-stretch">
      <DashboardWidgetFrame
        v-for="(widget, idx) in dashStore.enabledWidgets"
        :key="widget.id"
        :title="widget.title"
        :title-to="widget.id === 'discover' ? '/discover' : null"
        :width="widget.width"
        :customize-mode="dashStore.customizeMode"
        :can-move-up="idx > 0"
        :can-move-down="idx < dashStore.enabledWidgets.length - 1"
        @move-up="dashStore.moveWidget(widget.id, -1)"
        @move-down="dashStore.moveWidget(widget.id, 1)"
        @toggle-width="dashStore.toggleWidth(widget.id)"
        @hide="dashStore.setEnabled(widget.id, false)"
      >
        <template #header-actions>
          <RouterLink
            v-if="widget.id === 'upcoming'"
            to="/calendar"
            class="inline-flex items-center gap-1 font-mono text-[11px] text-accent hover:underline"
          >
            <span>Calendar</span>
            <ArrowRight class="h-3 w-3" />
          </RouterLink>
          <RouterLink
            v-else-if="widget.id === 'queue'"
            to="/queue"
            class="inline-flex items-center gap-1 font-mono text-[11px] text-accent hover:underline"
          >
            <span>Full Queue</span>
            <ArrowRight class="h-3 w-3" />
          </RouterLink>
          <RouterLink
            v-else-if="widget.id === 'triage'"
            to="/wanted"
            class="inline-flex items-center gap-1 font-mono text-[11px] text-accent hover:underline"
          >
            <span>Wanted</span>
            <ArrowRight class="h-3 w-3" />
          </RouterLink>
          <div v-else-if="widget.id === 'discover'" class="flex items-center gap-1">
            <button
              type="button"
              class="px-1.5 py-0.5 font-mono text-[10px] uppercase border rounded-chip cursor-pointer"
              :class="discoverShelf === 'trending' ? 'border-border-strong bg-card text-fg' : 'border-transparent text-muted hover:text-fg'"
              @click="switchDiscoverKind('trending')"
            >
              Movies
            </button>
            <button
              type="button"
              class="px-1.5 py-0.5 font-mono text-[10px] uppercase border rounded-chip cursor-pointer"
              :class="discoverShelf === 'tv' ? 'border-border-strong bg-card text-fg' : 'border-transparent text-muted hover:text-fg'"
              @click="switchDiscoverKind('tv')"
            >
              TV Shows
            </button>
          </div>
          <div v-else-if="widget.id === 'recent'" class="flex items-center gap-1">
            <button
              v-for="tab in (['all', 'movie', 'tv'] as const)"
              :key="tab"
              type="button"
              class="px-1.5 py-0.5 font-mono text-[10px] uppercase border rounded-chip cursor-pointer"
              :class="recentFilter === tab ? 'border-border-strong bg-card text-fg' : 'border-transparent text-muted hover:text-fg'"
              @click="recentFilter = tab"
            >
              {{ tab }}
            </button>
          </div>
        </template>

        <!-- Widget 1: KPI Strip -->
        <DashboardKpiStrip
          v-if="widget.id === 'kpi'"
          :dashboard="dashboard"
          :queue-speed-bps="queueSpeedBps"
          :disk-spaces="diskSpaces"
          :health-issues="shell.healthIssues"
        />

        <!-- Widget 2: Recently Added -->
        <div v-else-if="widget.id === 'recent'">
          <div v-if="filteredRecent.length === 0" class="py-6 text-center text-xs text-muted font-mono">
            No media items in your libraries yet.
          </div>
          <div v-else class="grid grid-cols-2 sm:grid-cols-4 md:grid-cols-6 gap-3">
            <ObiPosterPlate
              v-for="item in filteredRecent"
              :key="String(item.version_target_id)"
              :title="item.title"
              :year="item.year"
              :poster-url="item.poster_url"
              :media-type="item.media_type"
              :status="cardTone(item)"
              :monitored="item.monitored"
              :versions="[{ label: item.best_resolution || item.label, tone: cardTone(item) }]"
              @select="router.push(`/media/${item.media_item_id}?target=${item.version_target_id}`)"
            />
          </div>
        </div>

        <!-- Widget 3: Discover -->
        <div v-else-if="widget.id === 'discover'">
          <div v-if="discoverItems.length === 0" class="py-6 text-center text-xs text-muted font-mono">
            Configure TMDB in Settings → Metadata to browse trending titles.
          </div>
          <div v-else class="grid grid-cols-2 sm:grid-cols-4 md:grid-cols-6 gap-3">
            <ObiPosterPlate
              v-for="entry in discoverItems.slice(0, 12)"
              :key="`${entry.media_type}-${entry.tmdb_id}`"
              :title="entry.title"
              :year="entry.release_date ? Number(entry.release_date.slice(0, 4)) : null"
              :poster-url="entry.poster_url"
              :media-type="entry.media_type === 'tv' ? 'series' : 'movie'"
              :status="entry.in_library ? 'ok' : 'accent'"
              :versions="[{ label: entry.in_library ? 'In Library' : canManageLibrary ? '+ Add' : 'TMDB', tone: entry.in_library ? 'ok' : 'accent' }]"
              @select="handleDiscoverSelect(entry)"
            />
          </div>
        </div>

        <!-- Operational Half-Width Widgets (7 widgets) -->
        <DashboardActivityWidgets
          v-else
          :widget-id="widget.id"
          :dashboard="dashboard"
          :queue="queue"
          :missing-items="missingItems"
          :cutoff-items="cutoffItems"
          :libraries="shell.libraries"
          :disk-spaces="diskSpaces"
          :health-issues="shell.healthIssues"
          :schedules="schedules"
          :can-manage-system="canManageSystem"
          @refresh="loadDashboardData()"
        />
      </DashboardWidgetFrame>
    </div>

    <!-- Add Media Modal -->
    <AddMediaModal
      :open="addModalOpen"
      :media-type="addModalSeed.mediaType ?? null"
      :initial-query="addModalSeed.query ?? null"
      :initial-tmdb-id="addModalSeed.tmdbId ?? null"
      :initial-selection="addModalSeed.selection ?? null"
      @close="addModalOpen = false"
      @added="(id) => { addModalOpen = false; router.push(`/media/${id}`); }"
    />
  </div>
</template>
