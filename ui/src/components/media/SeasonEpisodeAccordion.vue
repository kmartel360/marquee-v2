<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import {
  ChevronDown,
  ChevronRight,
  Eye,
  EyeOff,
  Loader2,
  Search,
  Zap,
} from 'lucide-vue-next';
import { type LifecycleTone, toneColorVar } from '@/components/primitives/types';
import type { EpisodeResponse, MediaFileResponse, MediaType, SeasonWithEpisodesResponse } from '@/api/media';
import {
  setEpisodesMonitoring,
  setSeasonMonitoring,
  type TargetEpisodeResponse,
  type VersionTargetDetailResponse,
} from '@/api/targets';
import { formatDate } from '@/lib/format';

const props = withDefaults(
  defineProps<{
    mediaType: MediaType;
    seasons: SeasonWithEpisodesResponse[];
    targets: VersionTargetDetailResponse[];
    activeTarget: VersionTargetDetailResponse | null;
    canManage: boolean;
    busyAction?: string | null;
  }>(),
  {
    busyAction: null,
  },
);

const emit = defineEmits<{
  changed: [];
  autoSearchScope: [scope: { targetId: string; season?: number; episode?: number }];
  interactiveSearchScope: [scope: { targetId: string; season?: number; episode?: number; label: string }];
}>();

const expandedSeasons = ref<Set<number>>(new Set());
const busyKey = ref<string | null>(null);

// Sort seasons: regular seasons descending or ascending? Standard is Season 1..N with Specials (0) at bottom.
const orderedSeasons = computed(() => {
  return [...props.seasons].sort((a, b) => {
    if (a.season_number === 0 && b.season_number !== 0) return 1;
    if (b.season_number === 0 && a.season_number !== 0) return -1;
    return b.season_number - a.season_number;
  });
});

watch(
  orderedSeasons,
  (list) => {
    if (expandedSeasons.value.size === 0 && list.length > 0) {
      const firstRegular = list.find((s) => s.season_number > 0) ?? list[0];
      expandedSeasons.value = new Set([firstRegular.season_number]);
    }
  },
  { immediate: true },
);

function toggleSeason(seasonNumber: number): void {
  const next = new Set(expandedSeasons.value);
  if (next.has(seasonNumber)) next.delete(seasonNumber);
  else next.add(seasonNumber);
  expandedSeasons.value = next;
}

// Fast lookup: targetId -> episodeId -> TargetEpisodeResponse
const targetEpisodeMap = computed(() => {
  const outer = new Map<string, Map<string, TargetEpisodeResponse>>();
  for (const t of props.targets) {
    const inner = new Map<string, TargetEpisodeResponse>();
    for (const ep of t.episodes) {
      inner.set(String(ep.episode_id), ep);
    }
    outer.set(String(t.summary.id), inner);
  }
  return outer;
});

// Fast lookup for active target files by episodeId
const activeFilesByEpisode = computed(() => {
  const map = new Map<string, MediaFileResponse[]>();
  const target = props.activeTarget;
  if (!target) return map;
  for (const file of target.files) {
    for (const epId of file.episode_ids) {
      const key = String(epId);
      const list = map.get(key) ?? [];
      list.push(file);
      map.set(key, list);
    }
  }
  return map;
});

function episodeStateForTarget(targetId: string, episodeId: string): TargetEpisodeResponse | null {
  return targetEpisodeMap.value.get(targetId)?.get(episodeId) ?? null;
}

function isUnaired(ep: EpisodeResponse): boolean {
  const raw = ep.air_timestamp ?? ep.air_date;
  if (!raw) return true;
  const ts = Date.parse(raw);
  return !Number.isNaN(ts) && ts > Date.now();
}

function episodeTone(state: TargetEpisodeResponse | null, ep: EpisodeResponse): LifecycleTone {
  if (!state || !state.monitored) return 'muted';
  if (state.cutoff_met) return 'ok';
  if (state.has_file) return 'warn';
  if (isUnaired(ep)) return 'muted';
  return 'err';
}

function seasonStats(season: SeasonWithEpisodesResponse): {
  owned: number;
  total: number;
  allMonitored: boolean;
} {
  const activeId = props.activeTarget ? String(props.activeTarget.summary.id) : null;
  let owned = 0;
  let monitoredCount = 0;
  for (const ep of season.episodes) {
    const st = activeId ? episodeStateForTarget(activeId, String(ep.id)) : null;
    if (st?.has_file) owned += 1;
    if (st?.monitored) monitoredCount += 1;
  }
  return {
    owned,
    total: season.episodes.length,
    allMonitored: season.episodes.length > 0 && monitoredCount === season.episodes.length,
  };
}

function fileSpecsSummary(files: MediaFileResponse[]): string | null {
  const f = files[0];
  if (!f) return null;
  const parts = [f.resolution, f.hdr_format, f.video_codec, f.audio_codec, f.release_group].filter(
    (p): p is string => Boolean(p),
  );
  return parts.length ? parts.join(' · ') : f.relative_path;
}

const monitorError = ref('');

async function toggleSeasonMonitor(season: SeasonWithEpisodesResponse): Promise<void> {
  if (!props.activeTarget || !props.canManage) return;
  const stats = seasonStats(season);
  const key = `season-${season.season_number}`;
  busyKey.value = key;
  monitorError.value = '';
  try {
    await setSeasonMonitoring(String(props.activeTarget.summary.id), season.season_number, {
      monitored: !stats.allMonitored,
    });
    emit('changed');
  } catch (err) {
    monitorError.value = err instanceof Error ? err.message : 'Failed to update season monitoring.';
  } finally {
    busyKey.value = null;
  }
}

async function toggleEpisodeMonitor(ep: EpisodeResponse): Promise<void> {
  if (!props.activeTarget || !props.canManage) return;
  const activeId = String(props.activeTarget.summary.id);
  const current = episodeStateForTarget(activeId, String(ep.id));
  const key = `ep-${ep.id}`;
  busyKey.value = key;
  monitorError.value = '';
  try {
    await setEpisodesMonitoring({
      version_target_id: activeId,
      episode_ids: [String(ep.id)],
      monitored: !(current?.monitored ?? false),
    });
    emit('changed');
  } catch (err) {
    monitorError.value = err instanceof Error ? err.message : 'Failed to update episode monitoring.';
  } finally {
    busyKey.value = null;
  }
}

function seasonYear(season: SeasonWithEpisodesResponse): string | null {
  if (!season.air_date) return null;
  return season.air_date.slice(0, 4);
}
</script>

<template>
  <section v-if="orderedSeasons.length > 0" class="space-y-3">
    <div
      v-if="monitorError"
      role="alert"
      class="border border-err/40 bg-err-soft px-3 py-2 text-xs text-err rounded-ui"
    >
      {{ monitorError }}
    </div>
    <div class="flex items-center justify-between gap-2">
      <span class="micro-label">SEASONS &amp; EPISODES</span>
      <span class="font-mono text-[11px] tabular-nums text-muted">
        {{ orderedSeasons.length }} {{ orderedSeasons.length === 1 ? 'season' : 'seasons' }}
      </span>
    </div>

    <div
      v-for="season in orderedSeasons"
      :key="String(season.id)"
      class="border border-border bg-card rounded-ui overflow-hidden"
    >
      <!-- Season Accordion Header -->
      <div class="flex flex-wrap items-center justify-between gap-2 bg-obi px-3.5 py-2.5 border-b border-border">
        <button
          type="button"
          class="flex items-center gap-2 min-w-0 flex-1 text-left cursor-pointer"
          @click="toggleSeason(season.season_number)"
        >
          <ChevronDown
            v-if="expandedSeasons.has(season.season_number)"
            class="h-4 w-4 shrink-0 text-muted"
          />
          <ChevronRight v-else class="h-4 w-4 shrink-0 text-muted" />
          <span class="text-sm font-semibold text-fg truncate">
            {{ season.name || (season.season_number === 0 ? 'Specials' : `Season ${season.season_number}`) }}
          </span>
          <span
            v-if="seasonYear(season)"
            class="font-mono text-xs tabular-nums text-muted shrink-0"
          >
            {{ seasonYear(season) }}
          </span>
          <span
            class="px-1.5 py-0.5 font-mono text-[11px] tabular-nums border border-border bg-card text-fg rounded-chip shrink-0"
          >
            {{ seasonStats(season).owned }} / {{ seasonStats(season).total }}
          </span>
        </button>

        <div v-if="canManage && activeTarget" class="flex items-center gap-1.5 shrink-0">
          <button
            type="button"
            class="btn btn-sm"
            :disabled="busyKey === `season-${season.season_number}`"
            :title="seasonStats(season).allMonitored ? 'Unmonitor season' : 'Monitor season'"
            @click="toggleSeasonMonitor(season)"
          >
            <Loader2
              v-if="busyKey === `season-${season.season_number}`"
              class="h-3.5 w-3.5 animate-spin"
            />
            <Eye v-else-if="seasonStats(season).allMonitored" class="h-3.5 w-3.5 text-ok" />
            <EyeOff v-else class="h-3.5 w-3.5 text-subtle" />
          </button>

          <button
            type="button"
            class="btn btn-sm"
            :disabled="Boolean(busyAction)"
            title="Auto search season"
            @click="
              emit('autoSearchScope', {
                targetId: String(activeTarget.summary.id),
                season: season.season_number,
              })
            "
          >
            <Zap class="h-3.5 w-3.5" />
            <span class="hidden sm:inline">Auto</span>
          </button>

          <button
            type="button"
            class="btn btn-sm"
            :disabled="Boolean(busyAction)"
            title="Interactive search season"
            @click="
              emit('interactiveSearchScope', {
                targetId: String(activeTarget.summary.id),
                season: season.season_number,
                label: season.season_number === 0 ? 'Specials' : `Season ${season.season_number}`,
              })
            "
          >
            <Search class="h-3.5 w-3.5" />
            <span class="hidden sm:inline">Interactive</span>
          </button>
        </div>
      </div>

      <!-- Episode Rows -->
      <div
        v-if="expandedSeasons.has(season.season_number)"
        class="divide-y divide-border"
      >
        <div
          v-if="season.episodes.length === 0"
          class="px-4 py-4 text-xs text-muted text-center"
        >
          No episodes listed for this season.
        </div>

        <div
          v-for="ep in season.episodes"
          :key="String(ep.id)"
          class="px-3.5 py-2.5 flex flex-col sm:flex-row sm:items-center justify-between gap-2 min-w-0 hover:bg-obi/50 transition-colors"
        >
          <div class="flex items-start gap-2.5 min-w-0 flex-1">
            <!-- Episode Monitor Toggle -->
            <button
              v-if="canManage && activeTarget"
              type="button"
              class="mt-0.5 flex h-7 w-7 sm:h-6 sm:w-6 shrink-0 items-center justify-center border border-border bg-bg rounded-ui cursor-pointer hover:border-border-strong"
              :disabled="busyKey === `ep-${ep.id}`"
              :aria-label="`Toggle monitoring for episode ${ep.episode_number}`"
              @click="toggleEpisodeMonitor(ep)"
            >
              <Loader2 v-if="busyKey === `ep-${ep.id}`" class="h-3 w-3 animate-spin text-muted" />
              <Eye
                v-else-if="episodeStateForTarget(String(activeTarget.summary.id), String(ep.id))?.monitored"
                class="h-3.5 w-3.5 text-ok"
              />
              <EyeOff v-else class="h-3.5 w-3.5 text-subtle" />
            </button>

            <!-- Episode Number & Title + MediaInfo / Status -->
            <div class="min-w-0 flex-1 space-y-1">
              <div class="flex flex-wrap items-baseline gap-x-2 gap-y-0.5 min-w-0">
                <span class="font-mono text-xs font-semibold tabular-nums text-fg shrink-0">
                  E{{ String(ep.episode_number).padStart(2, '0') }}
                </span>
                <span
                  v-if="mediaType === 'anime' && ep.absolute_number != null"
                  class="font-mono text-[11px] tabular-nums text-accent shrink-0"
                >
                  #{{ ep.absolute_number }}
                </span>
                <span class="text-sm text-fg font-medium break-words min-w-0">
                  {{ ep.title || 'TBA' }}
                </span>
              </div>

              <!-- MediaInfo or status line -->
              <div class="font-mono text-[11px] text-muted break-words">
                <template v-if="activeFilesByEpisode.get(String(ep.id))?.length">
                  {{ fileSpecsSummary(activeFilesByEpisode.get(String(ep.id)) ?? []) }}
                </template>
                <template v-else-if="isUnaired(ep)">
                  <span class="text-subtle">Unaired</span>
                </template>
                <template v-else>
                  <span class="text-err">Missing</span>
                </template>
              </div>

              <!-- Per-Episode Multi-Version Status Matrix (when > 1 version target) -->
              <div v-if="targets.length > 1" class="flex flex-wrap items-center gap-1 pt-0.5">
                <span
                  v-for="t in targets"
                  :key="`${ep.id}-${t.summary.id}`"
                  class="inline-flex items-center gap-1 px-1.5 py-0.5 font-mono text-[10px] border border-border bg-bg rounded-chip"
                >
                  <span
                    class="h-1.5 w-1.5 rounded-full shrink-0"
                    :style="{
                      backgroundColor: toneColorVar(
                        episodeTone(episodeStateForTarget(String(t.summary.id), String(ep.id)), ep),
                      ),
                    }"
                  />
                  <span class="text-muted">{{ t.summary.label }}</span>
                </span>
              </div>
            </div>
          </div>

          <!-- Right: Air Date + Episode Search Triggers -->
          <div class="flex items-center justify-between sm:justify-end gap-2.5 shrink-0 pl-9 sm:pl-0">
            <span class="font-mono text-xs tabular-nums text-muted whitespace-nowrap">
              {{ formatDate(ep.air_date ?? ep.air_timestamp) }}
            </span>

            <div v-if="canManage && activeTarget" class="flex items-center gap-1">
              <button
                type="button"
                class="flex h-8 w-8 sm:h-7 sm:w-7 items-center justify-center border border-border bg-bg text-muted hover:text-fg hover:bg-obi rounded-ui cursor-pointer disabled:opacity-40"
                :disabled="Boolean(busyAction)"
                title="Auto search episode"
                aria-label="Auto search episode"
                @click="
                  emit('autoSearchScope', {
                    targetId: String(activeTarget.summary.id),
                    season: season.season_number,
                    episode: ep.episode_number,
                  })
                "
              >
                <Zap class="h-3.5 w-3.5" />
              </button>
              <button
                type="button"
                class="flex h-8 w-8 sm:h-7 sm:w-7 items-center justify-center border border-border bg-bg text-muted hover:text-fg hover:bg-obi rounded-ui cursor-pointer disabled:opacity-40"
                :disabled="Boolean(busyAction)"
                title="Interactive search episode"
                aria-label="Interactive search episode"
                @click="
                  emit('interactiveSearchScope', {
                    targetId: String(activeTarget.summary.id),
                    season: season.season_number,
                    episode: ep.episode_number,
                    label: `S${String(season.season_number).padStart(2, '0')}E${String(ep.episode_number).padStart(2, '0')}`,
                  })
                "
              >
                <Search class="h-3.5 w-3.5" />
              </button>
            </div>
          </div>
        </div>
      </div>
    </div>
  </section>
</template>
