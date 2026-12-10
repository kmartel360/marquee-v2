<script setup lang="ts">
import { computed } from 'vue';
import { ExternalLink } from 'lucide-vue-next';
import type { ExternalIdDto, MediaItemDetailResponse } from '@/api/media';
import type { VersionTargetDetailResponse } from '@/api/targets';
import { formatBytes, formatDate, formatDateTime } from '@/lib/format';

const props = withDefaults(
  defineProps<{
    media: MediaItemDetailResponse;
    targets: VersionTargetDetailResponse[];
    activeTarget: VersionTargetDetailResponse | null;
    recycleBinPath?: string | null;
    readOnlyMode?: boolean;
  }>(),
  {
    recycleBinPath: null,
    readOnlyMode: false,
  },
);

const totalBytes = computed(() =>
  props.targets.reduce((acc, t) => acc + (t.summary.total_size_bytes || 0), 0),
);
const totalFiles = computed(() =>
  props.targets.reduce((acc, t) => acc + (t.summary.file_count || 0), 0),
);

const animeIds = computed(() =>
  props.media.external_ids.filter((e) =>
    e.provider === 'anilist' || e.provider === 'mal' || e.provider === 'anidb',
  ),
);

const showAnimeBlock = computed(
  () => props.media.media_type === 'anime' || animeIds.value.length > 0,
);

function externalLink(ext: ExternalIdDto): { label: string; url: string | null } {
  switch (ext.provider) {
    case 'tmdb_movie':
      return { label: `TMDB #${ext.external_id}`, url: `https://www.themoviedb.org/movie/${ext.external_id}` };
    case 'tmdb_tv':
      return { label: `TMDB #${ext.external_id}`, url: `https://www.themoviedb.org/tv/${ext.external_id}` };
    case 'imdb':
      return { label: `IMDb ${ext.external_id}`, url: `https://www.imdb.com/title/${ext.external_id}` };
    case 'tvdb':
      return { label: `TVDB #${ext.external_id}`, url: `https://thetvdb.com/dereferrer/series/${ext.external_id}` };
    case 'anilist':
      return { label: `AniList #${ext.external_id}`, url: `https://anilist.co/anime/${ext.external_id}` };
    case 'mal':
      return { label: `MAL #${ext.external_id}`, url: `https://myanimelist.net/anime/${ext.external_id}` };
    case 'anidb':
      return { label: `AniDB #${ext.external_id}`, url: `https://anidb.net/anime/${ext.external_id}` };
    case 'tvmaze':
      return { label: `TVMaze #${ext.external_id}`, url: `https://www.tvmaze.com/shows/${ext.external_id}` };
    default:
      return { label: `${ext.provider}: ${ext.external_id}`, url: null };
  }
}

function formatOrdering(ordering: string | null | undefined): string {
  switch (ordering) {
    case 'tmdb_aired':
      return 'TMDB Aired';
    case 'tmdb_episode_group':
      return 'TMDB Episode Group';
    case 'absolute':
      return 'Absolute';
    case 'tvdb_aired':
      return 'TVDB Aired';
    default:
      return ordering || '—';
  }
}

function formatMinAvailability(val: string | null | undefined): string {
  switch (val) {
    case 'announced':
      return 'Announced';
    case 'in_cinemas':
      return 'In Cinemas';
    case 'released':
      return 'Released';
    default:
      return val || '—';
  }
}
</script>

<template>
  <aside class="space-y-4 min-w-0">
    <!-- Movies: Release Windows -->
    <section
      v-if="media.media_type === 'movie'"
      class="border border-border bg-card rounded-ui overflow-hidden"
    >
      <header class="border-b border-border bg-obi px-3.5 py-2">
        <span class="micro-label">RELEASE WINDOWS</span>
      </header>
      <dl class="divide-y divide-border text-xs">
        <div class="flex items-center justify-between gap-2 px-3.5 py-2">
          <dt class="text-muted">In Cinemas</dt>
          <dd class="font-mono tabular-nums text-fg">
            {{ formatDate(media.movie_details?.in_cinemas_date) }}
          </dd>
        </div>
        <div class="flex items-center justify-between gap-2 px-3.5 py-2">
          <dt class="text-muted">Digital</dt>
          <dd class="font-mono tabular-nums text-fg">
            {{ formatDate(media.movie_details?.digital_release_date) }}
          </dd>
        </div>
        <div class="flex items-center justify-between gap-2 px-3.5 py-2">
          <dt class="text-muted">Physical</dt>
          <dd class="font-mono tabular-nums text-fg">
            {{ formatDate(media.movie_details?.physical_release_date) }}
          </dd>
        </div>
        <div v-if="activeTarget" class="flex items-center justify-between gap-2 px-3.5 py-2">
          <dt class="text-muted">Min Availability</dt>
          <dd class="font-mono text-fg">
            {{ formatMinAvailability(activeTarget.summary.minimum_availability) }}
          </dd>
        </div>
      </dl>
    </section>

    <!-- TV / Anime: Series & Ordering -->
    <section
      v-if="media.media_type !== 'movie'"
      class="border border-border bg-card rounded-ui overflow-hidden"
    >
      <header class="border-b border-border bg-obi px-3.5 py-2">
        <span class="micro-label">SERIES &amp; ORDERING</span>
      </header>
      <dl class="divide-y divide-border text-xs">
        <div class="flex items-center justify-between gap-2 px-3.5 py-2">
          <dt class="text-muted">Series Type</dt>
          <dd class="font-mono uppercase text-fg">
            {{ media.series_details?.series_type || 'standard' }}
          </dd>
        </div>
        <div class="flex items-center justify-between gap-2 px-3.5 py-2">
          <dt class="text-muted">Episode Ordering</dt>
          <dd class="font-mono text-fg">
            {{ formatOrdering(media.series_details?.episode_ordering) }}
          </dd>
        </div>
        <div v-if="activeTarget" class="flex items-center justify-between gap-2 px-3.5 py-2">
          <dt class="text-muted">Season Folders</dt>
          <dd class="font-mono text-fg">
            {{ activeTarget.summary.use_season_folders ? 'Enabled' : 'Disabled' }}
          </dd>
        </div>
        <div
          v-if="media.series_details?.network_name"
          class="flex items-center justify-between gap-2 px-3.5 py-2"
        >
          <dt class="text-muted">Network</dt>
          <dd class="font-mono text-fg truncate">{{ media.series_details.network_name }}</dd>
        </div>
        <div
          v-if="media.series_details?.broadcast_type"
          class="flex items-center justify-between gap-2 px-3.5 py-2"
        >
          <dt class="text-muted">Broadcast</dt>
          <dd class="font-mono text-fg">{{ media.series_details.broadcast_type }}</dd>
        </div>
      </dl>
    </section>

    <!-- Anime Metadata & Aliases -->
    <section
      v-if="showAnimeBlock || media.aliases.length > 0"
      class="border border-border bg-card rounded-ui overflow-hidden"
    >
      <header class="border-b border-border bg-obi px-3.5 py-2">
        <span class="micro-label">
          {{ showAnimeBlock ? 'ANIME METADATA & ALIASES' : 'TITLE ALIASES' }}
        </span>
      </header>
      <div class="p-3.5 space-y-3 text-xs">
        <div v-if="animeIds.length > 0" class="flex flex-wrap gap-1.5">
          <a
            v-for="ext in animeIds"
            :key="`${ext.provider}-${ext.external_id}`"
            :href="externalLink(ext).url || undefined"
            target="_blank"
            rel="noopener noreferrer"
            class="inline-flex items-center gap-1 px-2 py-1 font-mono text-[11px] border border-border bg-bg text-fg hover:border-border-strong rounded-chip"
          >
            <span>{{ externalLink(ext).label }}</span>
            <ExternalLink class="h-3 w-3 text-subtle" />
          </a>
        </div>

        <div v-if="media.aliases.length > 0" class="space-y-1">
          <div class="micro-label text-[10px]">ALIASES ({{ media.aliases.length }})</div>
          <ul class="space-y-1">
            <li
              v-for="(alias, i) in media.aliases.slice(0, 8)"
              :key="`${alias.alias}-${i}`"
              class="font-mono text-[11px] text-muted break-words"
            >
              {{ alias.alias }}
              <span v-if="alias.language" class="text-subtle">({{ alias.language }})</span>
            </li>
          </ul>
        </div>
      </div>
    </section>

    <!-- Storage & Footprint -->
    <section class="border border-border bg-card rounded-ui overflow-hidden">
      <header class="border-b border-border bg-obi px-3.5 py-2">
        <span class="micro-label">STORAGE &amp; FOOTPRINT</span>
      </header>
      <dl class="divide-y divide-border text-xs">
        <div class="flex items-center justify-between gap-2 px-3.5 py-2">
          <dt class="text-muted">Total Size</dt>
          <dd class="font-mono tabular-nums text-fg">{{ formatBytes(totalBytes) }}</dd>
        </div>
        <div class="flex items-center justify-between gap-2 px-3.5 py-2">
          <dt class="text-muted">Version Targets</dt>
          <dd class="font-mono tabular-nums text-fg">{{ targets.length }}</dd>
        </div>
        <div class="flex items-center justify-between gap-2 px-3.5 py-2">
          <dt class="text-muted">Owned Files</dt>
          <dd class="font-mono tabular-nums text-fg">{{ totalFiles }}</dd>
        </div>
        <div v-if="recycleBinPath" class="px-3.5 py-2 space-y-0.5">
          <dt class="text-muted">Recycle Bin</dt>
          <dd class="font-mono text-[11px] text-fg break-all">{{ recycleBinPath }}</dd>
        </div>
        <div v-if="readOnlyMode" class="flex items-center justify-between gap-2 px-3.5 py-2">
          <dt class="text-muted">Safe Mode</dt>
          <dd class="font-mono text-warn">Read-Only Active</dd>
        </div>
      </dl>
    </section>

    <!-- Identifiers & Links -->
    <section class="border border-border bg-card rounded-ui overflow-hidden">
      <header class="border-b border-border bg-obi px-3.5 py-2">
        <span class="micro-label">IDENTIFIERS &amp; LINKS</span>
      </header>
      <div class="p-3.5 space-y-3 text-xs">
        <div v-if="media.external_ids.length > 0" class="flex flex-wrap gap-1.5">
          <template v-for="ext in media.external_ids" :key="`${ext.provider}-${ext.external_id}`">
            <a
              v-if="externalLink(ext).url"
              :href="externalLink(ext).url!"
              target="_blank"
              rel="noopener noreferrer"
              class="inline-flex items-center gap-1 px-2 py-1 font-mono text-[11px] border border-border bg-bg text-fg hover:border-border-strong rounded-chip transition-colors"
            >
              <span>{{ externalLink(ext).label }}</span>
              <ExternalLink class="h-3 w-3 text-subtle" />
            </a>
            <span
              v-else
              class="px-2 py-1 font-mono text-[11px] border border-border bg-bg text-muted rounded-chip"
            >
              {{ externalLink(ext).label }}
            </span>
          </template>
        </div>
        <p v-else class="text-muted font-mono text-[11px]">No external IDs linked.</p>

        <div class="pt-2 border-t border-border flex items-center justify-between gap-2">
          <span class="text-muted">Metadata Sync</span>
          <span class="font-mono text-[11px] tabular-nums text-fg">
            {{ formatDateTime(media.last_metadata_sync_at) }}
          </span>
        </div>
      </div>
    </section>
  </aside>
</template>
