<script setup lang="ts">
import {
  Check,
  ChevronDown,
  ChevronRight,
  FlaskConical,
  HardDrive,
  Loader2,
  Plus,
  RefreshCw,
  RotateCcw,
  Save,
  Search,
  ShieldAlert,
  Sparkles,
  Trash2,
  X,
} from 'lucide-vue-next';
import { computed, onMounted, reactive, ref, watch } from 'vue';
import ConfirmModal from '@/components/common/ConfirmModal.vue';
import ArchitecturalModal from '@/components/primitives/ArchitecturalModal.vue';
import {
  applyQualitySizePreset,
  createCustomFormat,
  createQualityProfile,
  deleteQualityProfile,
  getBadGroupsFeed,
  listAnimePresets,
  refreshBadGroupsFeed,
  simulateQualityProfile,
  updateBadGroupsFeed,
  updateCustomFormat,
  updateQualityProfile,
  type AnimeSimplePreset,
  type BadGroupsFeed,
  type CustomFormatResponse,
  type QualityDefinitionResponse,
  type QualityProfileResponse,
  type QualityTierConfig,
  type SimpleProfileConfig,
  type SimulationResponse,
} from '@/api/quality';
import type { VirtualMediaType } from '@/api/libraries';
import { ApiClientError } from '@/lib/api';
import { formatRelative } from '@/lib/format';
import {
  CATEGORY_LABELS,
  CATEGORY_ORDER,
  STANCES,
  formatSizeFromMbMin,
  qualityDisplayLabel,
  scoreToStance,
} from '@/lib/quality';

const props = defineProps<{
  mode: 'simple' | 'advanced';
  profiles: QualityProfileResponse[];
  formats: CustomFormatResponse[];
  definitions: QualityDefinitionResponse[];
  initialProfileId?: string | null;
}>();

const emit = defineEmits<{
  reload: [];
  openSync: [];
  openSizeLimits: [];
  definitionsUpdated: [definitions: QualityDefinitionResponse[]];
  notify: [message: string];
  error: [message: string];
}>();

const SIZE_STRATEGY_PRESETS = [
  {
    key: 'trash' as const,
    name: 'TRaSH Guides',
    badge: 'Recommended',
    tagline: 'Community-tested floors & ceilings that block micro-encodes without clipping high-bitrate discs.',
    signature: { remuxMin: 187.4, remuxMax: null as number | null, bluray1080Min: 50.8, bluray1080Max: 255.0 },
  },
  {
    key: 'balanced' as const,
    name: 'Balanced',
    badge: 'Everyday',
    tagline: 'Moderate caps for mixed 1080p/4K libraries with predictable disk usage.',
    signature: { remuxMin: 180.0, remuxMax: 520.0 as number | null, bluray1080Min: 35.0, bluray1080Max: 150.0 },
  },
  {
    key: 'compact' as const,
    name: 'Compact',
    badge: 'Space Saver',
    tagline: 'Tighter ceilings tuned for x265 / smaller NAS pools.',
    signature: { remuxMin: 150.0, remuxMax: 400.0 as number | null, bluray1080Min: 15.0, bluray1080Max: 85.0 },
  },
  {
    key: 'relaxed' as const,
    name: 'Relaxed',
    badge: 'Permissive',
    tagline: 'Safety floors only — unlimited maximums so Remux & IMAX releases never get rejected.',
    signature: { remuxMin: 60.0, remuxMax: null as number | null, bluray1080Min: 5.0, bluray1080Max: null as number | null },
  },
];

const applyingSizePreset = ref<string | null>(null);

function approxEq(a: number | null | undefined, b: number | null | undefined): boolean {
  if (a == null && b == null) return true;
  if (a == null || b == null) return false;
  return Math.abs(a - b) < 0.2;
}

const activeSizeStrategy = computed<'trash' | 'balanced' | 'compact' | 'relaxed' | 'custom'>(() => {
  const remux = props.definitions.find((d) => d.quality_name.toLowerCase() === 'remux-2160p');
  const bd1080 = props.definitions.find((d) => d.quality_name.toLowerCase() === 'bluray-1080p');
  if (!remux || !bd1080) return 'custom';
  for (const preset of SIZE_STRATEGY_PRESETS) {
    if (
      approxEq(remux.min_mb_per_min, preset.signature.remuxMin) &&
      approxEq(remux.max_mb_per_min, preset.signature.remuxMax) &&
      approxEq(bd1080.min_mb_per_min, preset.signature.bluray1080Min) &&
      approxEq(bd1080.max_mb_per_min, preset.signature.bluray1080Max)
    ) {
      return preset.key;
    }
  }
  return 'custom';
});

async function handleApplySizeStrategy(presetKey: 'trash' | 'balanced' | 'compact' | 'relaxed'): Promise<void> {
  if (applyingSizePreset.value) return;
  applyingSizePreset.value = presetKey;
  try {
    const updated = await applyQualitySizePreset({ preset: presetKey });
    emit('definitionsUpdated', updated);
    const label = SIZE_STRATEGY_PRESETS.find((p) => p.key === presetKey)?.name ?? presetKey;
    emit('notify', `Applied "${label}" global size strategy.`);
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to apply size strategy.');
  } finally {
    applyingSizePreset.value = null;
  }
}

const lifecycleRuntimeBasis = computed(() => {
  const mt = draft.value?.media_type ?? 'movie';
  if (mt === 'anime') return { mins: 24, label: '24m anime episode' };
  if (mt === 'series') return { mins: 45, label: '45m episode' };
  return { mins: 120, label: '2h movie' };
});

function stageSizeRange(stage: LifecycleStage): string | null {
  const def = props.definitions.find(
    (d) => d.quality_name.toLowerCase() === stage.canonical.toLowerCase(),
  );
  if (!def) return null;
  const { mins } = lifecycleRuntimeBasis.value;
  const minStr = formatSizeFromMbMin(def.min_mb_per_min, mins);
  if (def.max_mb_per_min === null || def.max_mb_per_min === undefined) {
    return `${minStr}+`;
  }
  const maxStr = formatSizeFromMbMin(def.max_mb_per_min, mins);
  return `${minStr} – ${maxStr}`;
}

const CANONICAL_ORDER = [
  'Remux-2160p',
  'Bluray-2160p',
  'WEBDL-2160p',
  'WEBRip-2160p',
  'Remux-1080p',
  'Bluray-1080p',
  'WEBDL-1080p',
  'WEBRip-1080p',
  'Bluray-720p',
  'WEBDL-720p',
  'WEBRip-720p',
  'HDTV-1080p',
  'HDTV-720p',
  'SD',
  'Telesync',
  'CAM',
] as const;

interface LifecycleStage {
  id: string;
  label: string;
  shortLabel: string;
  hint: string;
  canonical: string;
  tiers: string[];
  group?: string | null;
}

const MOVIE_STAGES: LifecycleStage[] = [
  { id: 'cam', label: 'CAM / Workprint', shortLabel: 'CAM / WP', hint: 'Rough theater / workprint rips', canonical: 'CAM', tiers: ['CAM'] },
  { id: 'telesync', label: 'Telesync / Screener', shortLabel: 'TS / Screener', hint: 'TS, TC, DVDSCR early leaks', canonical: 'Telesync', tiers: ['Telesync'] },
  { id: 'sd', label: 'SD / DVD', shortLabel: 'SD / DVD', hint: '480p / DVD releases', canonical: 'SD', tiers: ['SD'] },
  { id: '720p', label: '720p HD', shortLabel: '720p', hint: '720p WEB / Blu-ray / HDTV', canonical: 'WEBDL-720p', tiers: ['Bluray-720p', 'WEBDL-720p', 'WEBRip-720p', 'HDTV-720p'], group: '720p HD' },
  { id: '1080p_web', label: '1080p WEB-DL', shortLabel: '1080p WEB', hint: 'Streaming release (Netflix, Apple, Amazon)', canonical: 'WEBDL-1080p', tiers: ['WEBDL-1080p', 'WEBRip-1080p'], group: 'WEB 1080p' },
  { id: '1080p_bluray', label: '1080p Blu-ray', shortLabel: '1080p Disc', hint: 'Physical disc encode', canonical: 'Bluray-1080p', tiers: ['Bluray-1080p', 'Remux-1080p'], group: 'Bluray 1080p' },
  { id: '4k_web', label: '4K WEB-DL', shortLabel: '4K WEB', hint: '4K HDR streaming release', canonical: 'WEBDL-2160p', tiers: ['WEBDL-2160p', 'WEBRip-2160p'], group: 'WEB 2160p' },
  { id: '4k_bluray', label: '4K Blu-ray', shortLabel: '4K Disc', hint: 'UHD Blu-ray encode', canonical: 'Bluray-2160p', tiers: ['Bluray-2160p'] },
  { id: '4k_remux', label: '4K Remux', shortLabel: '4K Remux', hint: 'Lossless untouched UHD disc', canonical: 'Remux-2160p', tiers: ['Remux-2160p'] },
];

const TV_STAGES: LifecycleStage[] = [
  { id: 'sd_tv', label: 'SD / 720p HDTV', shortLabel: 'SD / HDTV', hint: 'Fastest broadcast capture', canonical: 'HDTV-720p', tiers: ['HDTV-720p', 'SD'], group: 'SD / HDTV' },
  { id: '720p_web', label: '720p WEB-DL', shortLabel: '720p WEB', hint: 'Compact 720p streaming', canonical: 'WEBDL-720p', tiers: ['Bluray-720p', 'WEBDL-720p', 'WEBRip-720p'], group: 'WEB 720p' },
  { id: '1080p_hdtv', label: '1080p HDTV', shortLabel: '1080p TV', hint: 'Air-night 1080p broadcast', canonical: 'HDTV-1080p', tiers: ['HDTV-1080p'] },
  { id: '1080p_web', label: '1080p WEB-DL', shortLabel: '1080p WEB', hint: 'Clean streaming episode (recommended)', canonical: 'WEBDL-1080p', tiers: ['WEBDL-1080p', 'WEBRip-1080p'], group: 'WEB 1080p' },
  { id: '1080p_bluray', label: '1080p Blu-ray', shortLabel: '1080p Disc', hint: 'Season boxset Blu-ray upgrade', canonical: 'Bluray-1080p', tiers: ['Remux-1080p', 'Bluray-1080p'], group: 'Bluray 1080p' },
  { id: '4k_web', label: '4K WEB-DL', shortLabel: '4K WEB', hint: '4K HDR streaming (Apple TV+, Netflix)', canonical: 'WEBDL-2160p', tiers: ['WEBDL-2160p', 'WEBRip-2160p'], group: 'WEB 2160p' },
  { id: '4k_bluray', label: '4K Blu-ray', shortLabel: '4K Disc', hint: '4K UHD season boxset', canonical: 'Bluray-2160p', tiers: ['Remux-2160p', 'Bluray-2160p'], group: 'Bluray 2160p' },
];

interface SimplePreset {
  id: string;
  label: string;
  desc: string;
  startStage: string;
  targetStage: string;
}

const MOVIE_PRESETS: SimplePreset[] = [
  { id: 'movie_asap', label: 'Watch ASAP', desc: 'CAM → 1080p WEB', startStage: 'cam', targetStage: '1080p_web' },
  { id: 'movie_1080p', label: '1080p Only', desc: '1080p WEB → 1080p Disc', startStage: '1080p_web', targetStage: '1080p_bluray' },
  { id: 'movie_4k_only', label: '4K Only', desc: '4K WEB → 4K Disc', startStage: '4k_web', targetStage: '4k_bluray' },
  { id: 'movie_4k_living', label: '4K Living Room', desc: '1080p WEB → 4K WEB', startStage: '1080p_web', targetStage: '4k_web' },
  { id: 'movie_collector', label: 'Collector', desc: '1080p WEB → 4K Remux', startStage: '1080p_web', targetStage: '4k_remux' },
];

const TV_PRESETS: SimplePreset[] = [
  { id: 'tv_airnight', label: 'Air-Night Fast', desc: '720p WEB → 1080p WEB', startStage: '720p_web', targetStage: '1080p_web' },
  { id: 'tv_1080p_stream', label: '1080p Streaming', desc: '1080p WEB only', startStage: '1080p_web', targetStage: '1080p_web' },
  { id: 'tv_1080p_archive', label: '1080p Archive', desc: '1080p WEB → 1080p Disc', startStage: '1080p_web', targetStage: '1080p_bluray' },
  { id: 'tv_4k_prestige', label: '4K Prestige TV', desc: '1080p WEB → 4K WEB', startStage: '1080p_web', targetStage: '4k_web' },
];

const QUICK_FILL_TEMPLATES = [
  { name: '1080p Movies', media: 'movie' as VirtualMediaType, preset: 'movie_1080p' },
  { name: '4K Movies', media: 'movie' as VirtualMediaType, preset: 'movie_4k_only' },
  { name: 'Watch ASAP (Movies)', media: 'movie' as VirtualMediaType, preset: 'movie_asap' },
  { name: '4K Living Room', media: 'movie' as VirtualMediaType, preset: 'movie_4k_living' },
  { name: 'TV Air-Night', media: 'series' as VirtualMediaType, preset: 'tv_airnight' },
  { name: '4K Prestige TV', media: 'series' as VirtualMediaType, preset: 'tv_4k_prestige' },
];

function defaultSimpleConfig(enabled: boolean): SimpleProfileConfig {
  return {
    enabled,
    codec: 'any',
    language: 'english_prefer',
    prefer_hdr: true,
    avoid_incompatible: true,
    prefer_surround: false,
    block_junk: true,
    block_known_bad_groups: true,
    avoid_groups: [],
    prefer_groups: [],
    anime_preset: null,
    prefer_seadex: false,
  };
}

function stageGroupForTier(stages: LifecycleStage[], tierName: string): string | null {
  const lower = tierName.toLowerCase();
  const stage = stages.find((s) => s.tiers.some((t) => t.toLowerCase() === lower));
  return stage?.group ?? null;
}

function defaultTiers(allowedNames: string[], stages?: LifecycleStage[]): QualityTierConfig[] {
  const allowedSet = new Set(allowedNames.map((n) => n.toLowerCase()));
  return CANONICAL_ORDER.map((name) => ({
    name,
    allowed: allowedSet.has(name.toLowerCase()),
    min_mb_per_min: null,
    max_mb_per_min: null,
    group: stages ? stageGroupForTier(stages, name) : null,
  }));
}

interface DraftState {
  id: string;
  name: string;
  media_type: VirtualMediaType;
  mode: 'simple' | 'advanced';
  source: string;
  upgrade_allowed: boolean;
  cutoff_quality: string;
  min_format_score: number;
  cutoff_format_score: number;
  min_upgrade_increment: number;
  qualities: QualityTierConfig[];
  format_scores: Record<string, number>;
  simple_config: SimpleProfileConfig;
}

const selectedId = ref<string>('');
const draft = ref<DraftState | null>(null);
const dirty = ref(false);
const saving = ref(false);
const deleting = ref(false);
const confirmDeleteOpen = ref(false);
const profileSearch = ref('');
const profilesExpanded = ref(false);

// Advanced mode controls
const showRawScores = ref(false);
const editingLimitsTier = ref<string | null>(null);
const togglingFormatId = ref<string | null>(null);
const showNewFormat = ref(false);
const newFormat = reactive({
  name: '',
  condition_type: 'release_title',
  pattern: '',
  negate: false,
  include_when_renaming: false,
});

// Simple mode — Community Bad Groups feed & Anime presets
const badGroupsFeed = ref<BadGroupsFeed>({
  source: 'trash',
  custom_url: null,
  groups: [],
  last_synced_at: null,
  last_error: null,
});
const badGroupsSource = ref('trash');
const badGroupsCustomUrl = ref('');
const refreshingBadGroups = ref(false);
const animePresets = ref<AnimeSimplePreset[]>([]);

// Group chip inputs (Simple mode)
const avoidGroupInput = ref('');
const preferGroupInput = ref('');

// Custom Format filter (Advanced mode)
const formatSearch = ref('');
const formatFilter = ref<'active' | 'preferred' | 'blocked' | 'all'>('active');
const expandedCategories = ref<Record<string, boolean>>({});

// Live simulator
const simulation = ref<SimulationResponse | null>(null);
const simulating = ref(false);
const customReleaseTitle = ref('');
const customSizeGb = ref('14');
const simRuntimeMins = ref(120);

// Create new profile modal
const createModalOpen = ref(false);
const creating = ref(false);
const createForm = reactive({
  name: '',
  media_type: 'movie' as VirtualMediaType,
  preset: 'movie_1080p',
});

watch(
  () => createForm.media_type,
  (mt) => {
    createForm.preset = mt === 'series' || mt === 'anime' ? 'tv_airnight' : 'movie_1080p';
  },
);

const modeProfiles = computed(() =>
  props.profiles.filter((p) => (props.mode === 'simple' ? p.mode === 'simple' : p.mode !== 'simple')),
);

const filteredProfiles = computed(() => {
  const q = profileSearch.value.trim().toLowerCase();
  if (!q) return modeProfiles.value;
  return modeProfiles.value.filter(
    (p) => p.name.toLowerCase().includes(q) || p.source.toLowerCase().includes(q),
  );
});

const isTvProfile = computed(() => {
  const mt = draft.value?.media_type ?? 'movie';
  return mt === 'series' || mt === 'anime';
});

const activeStages = computed(() => (isTvProfile.value ? TV_STAGES : MOVIE_STAGES));

function toDraft(p: QualityProfileResponse): DraftState {
  const stages = p.media_type === 'series' || p.media_type === 'anime' ? TV_STAGES : MOVIE_STAGES;
  const existingQualities = p.qualities?.length ? p.qualities.map((q) => ({ ...q })) : [];
  for (const name of CANONICAL_ORDER) {
    if (!existingQualities.some((q) => q.name.toLowerCase() === name.toLowerCase())) {
      existingQualities.push({
        name,
        allowed: false,
        min_mb_per_min: null,
        max_mb_per_min: null,
        group: p.mode === 'simple' ? stageGroupForTier(stages, name) : null,
      });
    }
  }
  if (p.mode === 'simple') {
    for (const q of existingQualities) {
      q.group = stageGroupForTier(stages, q.name);
    }
    const allowedGroups = new Set(
      existingQualities
        .filter((q) => q.allowed && q.group)
        .map((q) => q.group!.toLowerCase()),
    );
    for (const q of existingQualities) {
      if (q.group && allowedGroups.has(q.group.toLowerCase())) {
        q.allowed = true;
      }
    }
  }
  const simpleCfg = p.simple_config
    ? {
        ...defaultSimpleConfig(p.mode === 'simple'),
        ...p.simple_config,
        avoid_groups: [...(p.simple_config.avoid_groups ?? [])],
        prefer_groups: [...(p.simple_config.prefer_groups ?? [])],
      }
    : defaultSimpleConfig(p.mode === 'simple');

  return {
    id: String(p.id),
    name: p.name,
    media_type: p.media_type,
    mode: p.mode,
    source: p.source,
    upgrade_allowed: p.upgrade_allowed,
    cutoff_quality: p.cutoff_quality,
    min_format_score: p.min_format_score,
    cutoff_format_score: p.cutoff_format_score,
    min_upgrade_increment: p.min_upgrade_increment || 1,
    qualities: existingQualities,
    format_scores: { ...(p.format_scores ?? {}) },
    simple_config: simpleCfg,
  };
}

function resetExpandedGroupsForCount(activeCount: number): void {
  const defaultOpen = activeCount <= 15;
  const next: Record<string, boolean> = {};
  for (const cat of CATEGORY_ORDER) {
    next[cat] = defaultOpen;
  }
  expandedCategories.value = next;
}

watch(
  [modeProfiles, () => props.initialProfileId],
  ([list, initId]) => {
    if (!list.length) {
      selectedId.value = '';
      draft.value = null;
      simulation.value = null;
      profilesExpanded.value = false;
      return;
    }
    if (!selectedId.value) {
      profilesExpanded.value = list.length <= 4;
    }
    const requested = initId ? list.find((p) => String(p.id) === String(initId)) : undefined;
    const existing = list.find((p) => String(p.id) === selectedId.value);
    const target = requested ?? existing ?? list[0];
    selectedId.value = String(target.id);
    if (!dirty.value || requested) {
      draft.value = toDraft(target);
      dirty.value = false;
      const activeCount = Object.values(target.format_scores ?? {}).filter((s) => s !== 0).length;
      formatFilter.value = activeCount > 0 ? 'active' : 'all';
      resetExpandedGroupsForCount(activeCount);
      simRuntimeMins.value = target.media_type === 'series' || target.media_type === 'anime' ? 50 : 120;
      void runSimulation();
    }
  },
  { immediate: true },
);

function selectProfile(p: QualityProfileResponse): void {
  selectedId.value = String(p.id);
  draft.value = toDraft(p);
  dirty.value = false;
  formatSearch.value = '';
  editingLimitsTier.value = null;
  if (modeProfiles.value.length > 4) {
    profilesExpanded.value = false;
  }
  const activeCount = Object.values(p.format_scores ?? {}).filter((s) => s !== 0).length;
  formatFilter.value = activeCount > 0 ? 'active' : 'all';
  resetExpandedGroupsForCount(activeCount);
  simRuntimeMins.value = p.media_type === 'series' || p.media_type === 'anime' ? 50 : 120;
  void runSimulation();
}

function selectProfileById(id: string): void {
  const found = modeProfiles.value.find((p) => String(p.id) === id);
  if (found) selectProfile(found);
}

function discardChanges(): void {
  const original = modeProfiles.value.find((p) => String(p.id) === selectedId.value);
  if (!original) return;
  draft.value = toDraft(original);
  dirty.value = false;
  void runSimulation();
}

function markDirty(): void {
  dirty.value = true;
  scheduleSimulation();
}

function profileTargetLabel(p: QualityProfileResponse): string {
  const allowed = (p.qualities ?? []).filter((q) => q.allowed);
  if (!allowed.length) return 'No qualities';
  const highest = qualityDisplayLabel(allowed[0].name);
  const lowest = allowed[allowed.length - 1].name;
  if (
    allowed.length > 1 &&
    p.cutoff_quality.toLowerCase() === lowest.toLowerCase() &&
    p.mode !== 'simple' &&
    p.cutoff_format_score > 0
  ) {
    return `Up to ${highest}`;
  }
  return `Target: ${qualityDisplayLabel(p.cutoff_quality)}`;
}

// ── Simple Mode stage logic & Anime presets ────────────────────────────────

function stageIndexForTier(stages: LifecycleStage[], tierName: string): number {
  const lower = tierName.toLowerCase();
  const idx = stages.findIndex((s) => s.tiers.some((t) => t.toLowerCase() === lower));
  return idx >= 0 ? idx : Math.min(3, stages.length - 1);
}

function isStageAllowed(stage: LifecycleStage): boolean {
  if (!draft.value) return false;
  const tierSet = new Set(stage.tiers.map((t) => t.toLowerCase()));
  return draft.value.qualities.some((q) => q.allowed && tierSet.has(q.name.toLowerCase()));
}

const allowedStages = computed(() => activeStages.value.filter((s) => isStageAllowed(s)));

const currentTargetStageId = computed(() => {
  if (!draft.value) return activeStages.value[activeStages.value.length - 1].id;
  const idx = stageIndexForTier(activeStages.value, draft.value.cutoff_quality);
  const candidate = activeStages.value[idx];
  if (candidate && isStageAllowed(candidate)) return candidate.id;
  const fallback = allowedStages.value[allowedStages.value.length - 1];
  return fallback?.id ?? candidate?.id ?? activeStages.value[0].id;
});

function applyLifecycleRange(startStageId: string, targetStageId: string): void {
  if (!draft.value) return;
  const stages = activeStages.value;
  let sIdx = stages.findIndex((s) => s.id === startStageId);
  let tIdx = stages.findIndex((s) => s.id === targetStageId);
  if (sIdx < 0) sIdx = 0;
  if (tIdx < 0) tIdx = stages.length - 1;
  if (sIdx > tIdx) tIdx = sIdx;

  const allowedSet = new Set<string>();
  for (let i = sIdx; i <= tIdx; i++) {
    for (const tier of stages[i].tiers) allowedSet.add(tier.toLowerCase());
  }
  draft.value.qualities = draft.value.qualities.map((q) => ({
    ...q,
    allowed: allowedSet.has(q.name.toLowerCase()),
  }));
  draft.value.cutoff_quality = stages[tIdx].canonical;
  markDirty();
}

function stageState(stageId: string): 'blocked' | 'allowed' | 'target' | 'single' {
  const stage = activeStages.value.find((s) => s.id === stageId);
  if (!stage || !isStageAllowed(stage)) return 'blocked';
  if (allowedStages.value.length === 1) return 'single';
  if (stageId === currentTargetStageId.value) return 'target';
  return 'allowed';
}

function onStagePillClick(stageId: string): void {
  if (!draft.value) return;
  const stages = activeStages.value;
  const idx = stages.findIndex((s) => s.id === stageId);
  if (idx < 0) return;
  const stage = stages[idx];
  const currentlyAllowed = isStageAllowed(stage);
  const tierSet = new Set(stage.tiers.map((t) => t.toLowerCase()));

  if (currentlyAllowed) {
    // Keep at least one quality stage allowed
    if (allowedStages.value.length <= 1) return;
    draft.value.qualities = draft.value.qualities.map((q) =>
      tierSet.has(q.name.toLowerCase()) ? { ...q, allowed: false } : q,
    );
    if (stageId === currentTargetStageId.value) {
      const remaining = stages.filter((s) => s.id !== stageId && isStageAllowed(s));
      const nextTarget = remaining[remaining.length - 1];
      if (nextTarget) draft.value.cutoff_quality = nextTarget.canonical;
    }
  } else {
    const prevTargetIdx = stages.findIndex((s) => s.id === currentTargetStageId.value);
    const hadAnyAllowed = allowedStages.value.length > 0;
    draft.value.qualities = draft.value.qualities.map((q) =>
      tierSet.has(q.name.toLowerCase()) ? { ...q, allowed: true } : q,
    );
    if (!hadAnyAllowed || idx > prevTargetIdx) {
      draft.value.cutoff_quality = stage.canonical;
    }
  }
  markDirty();
}

function setTargetStage(stageId: string): void {
  if (!draft.value) return;
  const stage = activeStages.value.find((s) => s.id === stageId);
  if (!stage) return;
  const tierSet = new Set(stage.tiers.map((t) => t.toLowerCase()));
  draft.value.qualities = draft.value.qualities.map((q) =>
    tierSet.has(q.name.toLowerCase()) ? { ...q, allowed: true } : q,
  );
  draft.value.cutoff_quality = stage.canonical;
  markDirty();
}

function applyAnimePreset(preset: AnimeSimplePreset): void {
  if (!draft.value) return;
  draft.value.simple_config = {
    ...defaultSimpleConfig(true),
    ...preset.config,
    avoid_groups: [...(preset.config.avoid_groups ?? [])],
    prefer_groups: [...(preset.config.prefer_groups ?? [])],
  };
  draft.value.upgrade_allowed = true;
  const targetStageId = preset.recommended_cutoff === 'Bluray-1080p' ? '1080p_bluray' : '1080p_web';
  applyLifecycleRange('1080p_web', targetStageId);
}

function addGroupChip(listKey: 'avoid_groups' | 'prefer_groups'): void {
  if (!draft.value) return;
  const raw = listKey === 'avoid_groups' ? avoidGroupInput.value : preferGroupInput.value;
  const entries = raw.split(/[,\s]+/).map((s) => s.trim()).filter(Boolean);
  if (!entries.length) return;
  const list = draft.value.simple_config[listKey];
  for (const name of entries) {
    if (!list.some((g) => g.toLowerCase() === name.toLowerCase())) {
      list.push(name);
    }
  }
  if (listKey === 'avoid_groups') avoidGroupInput.value = '';
  else preferGroupInput.value = '';
  markDirty();
}

function removeGroupChip(listKey: 'avoid_groups' | 'prefer_groups', name: string): void {
  if (!draft.value) return;
  draft.value.simple_config[listKey] = draft.value.simple_config[listKey].filter((g) => g !== name);
  markDirty();
}

async function loadBadGroups(): Promise<void> {
  try {
    const feed = await getBadGroupsFeed();
    badGroupsFeed.value = feed;
    badGroupsSource.value = feed.source || 'trash';
    badGroupsCustomUrl.value = feed.custom_url ?? '';
  } catch {
    // Non-fatal
  }
}

async function saveAndRefreshBadGroups(): Promise<void> {
  refreshingBadGroups.value = true;
  try {
    const feed = await updateBadGroupsFeed({
      source: badGroupsSource.value,
      custom_url: badGroupsSource.value === 'custom' ? badGroupsCustomUrl.value.trim() || null : null,
      refresh: true,
    });
    badGroupsFeed.value = feed;
    if (feed.last_error) emit('error', `Blocklist sync warning: ${feed.last_error}`);
    else emit('notify', `Synced ${feed.groups.length} community bad release groups.`);
    void runSimulation();
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to update bad-groups feed.');
  } finally {
    refreshingBadGroups.value = false;
  }
}

async function onBadGroupsSourceChange(): Promise<void> {
  if (badGroupsSource.value === 'custom' && !badGroupsCustomUrl.value.trim()) return;
  await saveAndRefreshBadGroups();
}

async function refreshBadGroupsNow(): Promise<void> {
  refreshingBadGroups.value = true;
  try {
    const feed = await refreshBadGroupsFeed();
    badGroupsFeed.value = feed;
    if (feed.last_error) emit('error', `Blocklist sync warning: ${feed.last_error}`);
    else emit('notify', `Refreshed ${feed.groups.length} community bad release groups.`);
    void runSimulation();
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to refresh bad-groups feed.');
  } finally {
    refreshingBadGroups.value = false;
  }
}

// ── Advanced Mode tier limits, groups & CF scoring ─────────────────────────

function toggleTierAllowed(idx: number): void {
  if (!draft.value) return;
  const tier = draft.value.qualities[idx];
  if (tier.allowed) {
    const others = draft.value.qualities.filter((q, i) => i !== idx && q.allowed);
    if (!others.length) {
      emit('error', 'At least one quality tier must remain allowed.');
      return;
    }
    tier.allowed = false;
    if (draft.value.cutoff_quality === tier.name) {
      draft.value.cutoff_quality = others[0].name;
    }
  } else {
    tier.allowed = true;
  }
  markDirty();
}

function setCutoff(name: string): void {
  if (!draft.value) return;
  const tier = draft.value.qualities.find((q) => q.name === name);
  if (tier && !tier.allowed) tier.allowed = true;
  draft.value.cutoff_quality = name;
  markDirty();
}

function tierSizeHint(tier: QualityTierConfig): { label: string; isOverride: boolean } {
  const globalDef = props.definitions.find(
    (d) => d.quality_name.toLowerCase() === tier.name.toLowerCase(),
  );
  const hasOverride =
    (tier.min_mb_per_min !== null && tier.min_mb_per_min !== undefined) ||
    (tier.max_mb_per_min !== null && tier.max_mb_per_min !== undefined);
  const effMin = tier.min_mb_per_min ?? globalDef?.min_mb_per_min ?? 0;
  const effMax =
    tier.max_mb_per_min !== null && tier.max_mb_per_min !== undefined
      ? tier.max_mb_per_min
      : (globalDef?.max_mb_per_min ?? null);
  if (!hasOverride && !globalDef) return { label: '', isOverride: false };
  const mins = isTvProfile.value ? 50 : 120;
  return {
    label: `${formatSizeFromMbMin(effMin, mins)} – ${formatSizeFromMbMin(effMax, mins)}`,
    isOverride: hasOverride,
  };
}

function updateTierLimit(idx: number, field: 'min_mb_per_min' | 'max_mb_per_min', raw: string): void {
  if (!draft.value) return;
  const trimmed = raw.trim();
  if (trimmed === '') {
    draft.value.qualities[idx][field] = null;
  } else {
    const parsed = Number(trimmed);
    if (Number.isFinite(parsed) && parsed >= 0) {
      draft.value.qualities[idx][field] = parsed;
    }
  }
  markDirty();
}

function updateTierGroup(idx: number, raw: string): void {
  if (!draft.value) return;
  const trimmed = raw.trim();
  draft.value.qualities[idx].group = trimmed || null;
  markDirty();
}

function resetTierLimits(idx: number): void {
  if (!draft.value) return;
  draft.value.qualities[idx].min_mb_per_min = null;
  draft.value.qualities[idx].max_mb_per_min = null;
  markDirty();
}

function getFormatScore(cfId: string): number {
  return draft.value?.format_scores[cfId] ?? 0;
}

function setFormatScore(cfId: string, score: number): void {
  if (!draft.value) return;
  if (!Number.isFinite(score) || score === 0) {
    delete draft.value.format_scores[cfId];
  } else {
    draft.value.format_scores[cfId] = Math.round(score);
  }
  markDirty();
}

const activeFormatCount = computed(() =>
  props.formats.filter((f) => getFormatScore(String(f.id)) !== 0).length,
);
const preferredFormatCount = computed(() =>
  props.formats.filter((f) => getFormatScore(String(f.id)) > 0).length,
);
const blockedFormatCount = computed(() =>
  props.formats.filter((f) => getFormatScore(String(f.id)) < 0).length,
);

const groupedFormats = computed(() => {
  const q = formatSearch.value.trim().toLowerCase();
  const buckets = new Map<string, CustomFormatResponse[]>();
  for (const cf of props.formats) {
    const score = getFormatScore(String(cf.id));
    if (formatFilter.value === 'active' && score === 0) continue;
    if (formatFilter.value === 'preferred' && score <= 0) continue;
    if (formatFilter.value === 'blocked' && score >= 0) continue;
    if (
      q &&
      !cf.name.toLowerCase().includes(q) &&
      !(cf.description?.toLowerCase().includes(q) ?? false) &&
      !cf.category.toLowerCase().includes(q)
    ) {
      continue;
    }
    const cat = cf.category || 'other';
    const arr = buckets.get(cat) ?? [];
    arr.push(cf);
    buckets.set(cat, arr);
  }

  const orderedKeys = [
    ...CATEGORY_ORDER.filter((k) => buckets.has(k)),
    ...Array.from(buckets.keys())
      .filter((k) => !(CATEGORY_ORDER as readonly string[]).includes(k))
      .sort(),
  ];

  return orderedKeys.map((key) => {
    const items = (buckets.get(key) ?? []).sort((a, b) => {
      const sa = getFormatScore(String(a.id));
      const sb = getFormatScore(String(b.id));
      const absDiff = Math.abs(sb) - Math.abs(sa);
      if (absDiff !== 0) return absDiff;
      if (sb !== sa) return sb - sa;
      return a.name.localeCompare(b.name);
    });
    return {
      key,
      label: CATEGORY_LABELS[key] ?? key,
      items,
      preferredCount: items.filter((f) => getFormatScore(String(f.id)) > 0).length,
      blockedCount: items.filter((f) => getFormatScore(String(f.id)) < 0).length,
    };
  });
});

function isCategoryOpen(cat: string): boolean {
  if (formatSearch.value.trim().length > 0) return true;
  if (cat in expandedCategories.value) return expandedCategories.value[cat];
  return groupedFormats.value.length <= 4;
}

function toggleCategory(cat: string): void {
  expandedCategories.value = {
    ...expandedCategories.value,
    [cat]: !isCategoryOpen(cat),
  };
}

const allGroupsExpanded = computed(
  () => groupedFormats.value.length > 0 && groupedFormats.value.every((g) => isCategoryOpen(g.key)),
);

function toggleAllGroups(): void {
  const nextState = !allGroupsExpanded.value;
  const next: Record<string, boolean> = { ...expandedCategories.value };
  for (const g of groupedFormats.value) next[g.key] = nextState;
  expandedCategories.value = next;
}

async function createInlineFormat(): Promise<void> {
  if (!newFormat.name.trim() || !newFormat.pattern.trim()) return;
  saving.value = true;
  try {
    await createCustomFormat({
      name: newFormat.name.trim(),
      description: null,
      include_when_renaming: newFormat.include_when_renaming,
      conditions: [
        {
          name: newFormat.name.trim(),
          condition_type: newFormat.condition_type,
          pattern: newFormat.pattern.trim(),
          negate: newFormat.negate,
          required: true,
        },
      ],
    });
    newFormat.name = '';
    newFormat.pattern = '';
    newFormat.negate = false;
    newFormat.include_when_renaming = false;
    showNewFormat.value = false;
    emit('notify', 'Created custom format.');
    emit('reload');
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to create custom format.');
  } finally {
    saving.value = false;
  }
}

async function toggleFormatIncludeWhenRenaming(cf: CustomFormatResponse): Promise<void> {
  togglingFormatId.value = String(cf.id);
  try {
    const next = !cf.include_when_renaming;
    await updateCustomFormat(String(cf.id), {
      name: cf.name,
      description: cf.description ?? null,
      include_when_renaming: next,
      conditions: cf.conditions,
    });
    emit('notify', `${next ? 'Enabled' : 'Disabled'} rename tag for "${cf.name}".`);
    emit('reload');
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to update custom format.');
  } finally {
    togglingFormatId.value = null;
  }
}

// ── Live Simulator ─────────────────────────────────────────────────────────

let simTimer: ReturnType<typeof setTimeout> | null = null;
function scheduleSimulation(): void {
  if (simTimer) clearTimeout(simTimer);
  simTimer = setTimeout(() => void runSimulation(), 180);
}

async function runSimulation(): Promise<void> {
  if (!draft.value) return;
  simulating.value = true;
  try {
    const parsedGb = Number(customSizeGb.value);
    simulation.value = await simulateQualityProfile({
      draft_profile: {
        name: draft.value.name,
        media_type: draft.value.media_type,
        mode: draft.value.mode,
        upgrade_allowed: draft.value.upgrade_allowed,
        cutoff_quality: draft.value.cutoff_quality,
        min_format_score: draft.value.min_format_score,
        cutoff_format_score: draft.value.cutoff_format_score,
        min_upgrade_increment: draft.value.min_upgrade_increment,
        qualities: draft.value.qualities,
        format_scores: draft.value.format_scores,
        simple_config: draft.value.mode === 'simple' ? draft.value.simple_config : null,
      },
      custom_release_title: customReleaseTitle.value.trim() || null,
      custom_size_gb: Number.isFinite(parsedGb) && parsedGb > 0 ? parsedGb : null,
      runtime_mins: simRuntimeMins.value,
    });
  } catch {
    // Non-fatal during editing
  } finally {
    simulating.value = false;
  }
}

// ── Save / Create / Delete ─────────────────────────────────────────────────

async function saveDraft(): Promise<void> {
  if (!draft.value || !draft.value.name.trim()) return;
  saving.value = true;
  try {
    await updateQualityProfile(draft.value.id, {
      name: draft.value.name.trim(),
      media_type: draft.value.media_type,
      mode: draft.value.mode,
      upgrade_allowed: draft.value.upgrade_allowed,
      cutoff_quality: draft.value.cutoff_quality,
      min_format_score: draft.value.min_format_score,
      cutoff_format_score: draft.value.mode === 'simple' ? 0 : draft.value.cutoff_format_score,
      min_upgrade_increment: draft.value.min_upgrade_increment,
      qualities: draft.value.qualities,
      format_scores: draft.value.format_scores,
      simple_config: draft.value.mode === 'simple' ? draft.value.simple_config : null,
    });
    dirty.value = false;
    emit('notify', `Saved quality profile "${draft.value.name.trim()}".`);
    emit('reload');
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to save quality profile.');
  } finally {
    saving.value = false;
  }
}

async function createNewProfile(): Promise<void> {
  if (!createForm.name.trim()) return;
  creating.value = true;
  try {
    const isSimple = props.mode === 'simple';
    const isTv = createForm.media_type === 'series' || createForm.media_type === 'anime';
    const stages = isTv ? TV_STAGES : MOVIE_STAGES;
    const presets = isTv ? TV_PRESETS : MOVIE_PRESETS;
    const preset = presets.find((p) => p.id === createForm.preset) ?? presets[0];

    const sIdx = Math.max(0, stages.findIndex((s) => s.id === preset.startStage));
    const tIdx = Math.max(sIdx, stages.findIndex((s) => s.id === preset.targetStage));
    const allowed: string[] = [];
    for (let i = sIdx; i <= tIdx; i++) allowed.push(...stages[i].tiers);

    const created = await createQualityProfile({
      name: createForm.name.trim(),
      media_type: createForm.media_type,
      mode: props.mode,
      upgrade_allowed: preset.startStage !== preset.targetStage,
      cutoff_quality: stages[tIdx].canonical,
      min_format_score: 0,
      cutoff_format_score: isSimple ? 0 : 10000,
      min_upgrade_increment: 1,
      qualities: defaultTiers(allowed, isSimple ? stages : undefined),
      format_scores: {},
      simple_config: isSimple ? defaultSimpleConfig(true) : null,
    });
    selectedId.value = String(created.id);
    createModalOpen.value = false;
    createForm.name = '';
    emit('notify', `Created profile "${created.name}".`);
    emit('reload');
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to create profile.');
  } finally {
    creating.value = false;
  }
}

async function handleDeleteProfile(): Promise<void> {
  if (!draft.value) return;
  deleting.value = true;
  try {
    const name = draft.value.name;
    await deleteQualityProfile(draft.value.id);
    confirmDeleteOpen.value = false;
    dirty.value = false;
    emit('notify', `Deleted profile "${name}".`);
    emit('reload');
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to delete profile.');
  } finally {
    deleting.value = false;
  }
}

onMounted(() => {
  void loadBadGroups();
  void listAnimePresets()
    .then((list) => {
      animePresets.value = list;
    })
    .catch(() => {});
});
</script>

<template>
  <div class="space-y-4">
    <!-- Top Profile Selector Bar -->
    <div class="space-y-3">
      <div class="flex flex-wrap items-center justify-between gap-2">
        <div class="flex flex-wrap items-center gap-2 min-w-0">
          <span class="micro-label">
            {{ mode === 'simple' ? 'SIMPLE PROFILES' : 'ADVANCED PROFILES' }} ({{ modeProfiles.length }})
          </span>
          <select
            v-if="modeProfiles.length > 1 && !profilesExpanded"
            :value="selectedId"
            aria-label="Select quality profile"
            class="field w-auto min-w-[190px] max-w-[280px] text-base sm:text-xs"
            @change="selectProfileById(($event.target as HTMLSelectElement).value)"
          >
            <option v-for="p in modeProfiles" :key="String(p.id)" :value="String(p.id)">
              {{ p.name }} ({{ p.media_type }})
            </option>
          </select>
          <button
            v-if="modeProfiles.length > 1"
            type="button"
            class="btn btn-sm"
            @click="profilesExpanded = !profilesExpanded"
          >
            <ChevronDown v-if="profilesExpanded" class="h-3.5 w-3.5" />
            <ChevronRight v-else class="h-3.5 w-3.5" />
            <span>{{ profilesExpanded ? 'Collapse' : `Browse All (${modeProfiles.length})` }}</span>
          </button>
          <input
            v-if="profilesExpanded && modeProfiles.length > 4"
            v-model="profileSearch"
            type="text"
            placeholder="Filter profiles…"
            class="field w-44 text-base sm:text-xs"
          />
        </div>

        <div class="flex flex-wrap items-center gap-2 shrink-0">
          <label
            v-if="mode === 'advanced'"
            class="inline-flex items-center gap-2 rounded-ui border border-border bg-card px-2.5 py-1.5 text-xs text-fg cursor-pointer select-none"
          >
            <input v-model="showRawScores" type="checkbox" class="accent-[var(--accent)]" />
            <span>Show Raw Scores</span>
          </label>
          <button v-if="mode === 'advanced'" type="button" class="btn btn-sm" @click="emit('openSync')">
            <Sparkles class="h-3.5 w-3.5" />
            <span>Sync from Community</span>
          </button>
          <button type="button" class="btn btn-sm btn-primary" @click="createModalOpen = true">
            <Plus class="h-3.5 w-3.5" />
            <span>New {{ mode === 'simple' ? 'Simple' : 'Advanced' }} Profile</span>
          </button>
        </div>
      </div>

      <!-- Collapsible Profile Cards Grid -->
      <div v-if="profilesExpanded && modeProfiles.length" class="grid gap-2 sm:grid-cols-2 lg:grid-cols-4">
        <button
          v-for="p in filteredProfiles"
          :key="String(p.id)"
          type="button"
          class="text-left rounded-ui border p-3 transition-colors cursor-pointer"
          :class="
            String(p.id) === selectedId
              ? 'border-accent bg-accent/10 ring-1 ring-accent/40'
              : 'border-border bg-card hover:border-border-strong'
          "
          @click="selectProfile(p)"
        >
          <div class="flex items-center justify-between gap-2">
            <span class="text-xs font-semibold text-fg truncate">{{ p.name }}</span>
            <span class="chip uppercase text-[9px] shrink-0">{{ p.source }}</span>
          </div>
          <div class="mt-1 flex items-center justify-between gap-2 text-[11px] text-muted">
            <span class="truncate">{{ profileTargetLabel(p) }}</span>
            <span class="uppercase shrink-0">{{ p.media_type }}</span>
          </div>
        </button>
      </div>
    </div>

    <!-- Empty State -->
    <div
      v-if="!draft"
      class="border border-dashed border-border rounded-ui p-8 text-center space-y-3"
    >
      <p class="text-sm text-muted">
        No {{ mode === 'simple' ? 'Simple Lifecycle' : 'Advanced (TRaSH / Profilarr)' }} profiles yet.
      </p>
      <div class="flex justify-center gap-2">
        <button type="button" class="btn btn-primary btn-sm" @click="createModalOpen = true">
          <Plus class="h-3.5 w-3.5" />
          <span>Create Profile</span>
        </button>
        <button v-if="mode === 'advanced'" type="button" class="btn btn-sm" @click="emit('openSync')">
          <Sparkles class="h-3.5 w-3.5" />
          <span>Browse TRaSH / Profilarr Catalog</span>
        </button>
      </div>
    </div>

    <!-- Active Profile Unified Workspace -->
    <template v-else>
      <!-- Plain-English Outcome Banner -->
      <div class="plate">
        <div class="plate-header flex-wrap gap-2">
          <div class="flex flex-wrap items-center gap-2 min-w-0 flex-1">
            <input
              v-model="draft.name"
              type="text"
              aria-label="Profile name"
              class="field w-auto min-w-[180px] font-semibold text-base sm:text-sm"
              @input="markDirty"
            />
            <select
              v-model="draft.media_type"
              aria-label="Media type"
              class="field w-auto text-base sm:text-xs"
              @change="markDirty"
            >
              <option value="any">Movies &amp; TV</option>
              <option value="movie">Movies</option>
              <option value="series">TV Series</option>
              <option value="anime">Anime</option>
            </select>
            <span class="chip uppercase">{{ draft.source }}</span>
            <span v-if="dirty" class="chip text-warn">UNSAVED</span>
          </div>
          <div class="flex items-center gap-1.5 shrink-0">
            <button
              v-if="dirty"
              type="button"
              class="btn btn-sm"
              :disabled="saving"
              @click="discardChanges"
            >
              <RotateCcw class="h-3.5 w-3.5" />
              <span>Discard</span>
            </button>
            <button
              type="button"
              class="btn btn-sm btn-primary"
              :disabled="saving || !dirty"
              @click="saveDraft"
            >
              <Loader2 v-if="saving" class="h-3.5 w-3.5 animate-spin" />
              <Save v-else class="h-3.5 w-3.5" />
              <span>Save Profile</span>
            </button>
            <button
              type="button"
              class="btn btn-sm btn-danger"
              :disabled="saving"
              title="Delete profile"
              @click="confirmDeleteOpen = true"
            >
              <Trash2 class="h-3.5 w-3.5" />
            </button>
          </div>
        </div>

        <div class="plate-body space-y-3">
          <p class="text-xs text-fg leading-relaxed">
            {{ simulation?.summary.narrative ?? 'Evaluating profile behavior…' }}
          </p>

          <div v-if="simulation?.summary" class="grid gap-3 md:grid-cols-3 pt-2 border-t border-border">
            <div class="rounded-ui border border-border bg-bg p-2.5 space-y-1.5">
              <div class="text-[11px] font-semibold text-ok">Will Download</div>
              <div class="flex flex-wrap gap-1">
                <span
                  v-for="q in simulation.summary.will_download"
                  :key="q"
                  class="chip text-ok text-[10px]"
                >
                  {{ q }}
                </span>
                <span v-if="!simulation.summary.will_download.length" class="text-[11px] text-muted">
                  Nothing allowed
                </span>
              </div>
            </div>

            <div class="rounded-ui border border-border bg-bg p-2.5 space-y-1.5">
              <div class="text-[11px] font-semibold text-err">Always Blocked</div>
              <div class="flex flex-wrap gap-1">
                <span
                  v-for="b in simulation.summary.will_block"
                  :key="b"
                  class="chip text-err text-[10px]"
                >
                  {{ b }}
                </span>
                <span v-if="!simulation.summary.will_block.length" class="text-[11px] text-muted">
                  None
                </span>
              </div>
            </div>

            <div class="rounded-ui border border-border bg-bg p-2.5 space-y-1">
              <div class="text-[11px] font-semibold text-accent">Upgrade Story</div>
              <p class="text-[11px] text-muted leading-relaxed">
                {{ simulation.summary.upgrade_story }}
              </p>
            </div>
          </div>
        </div>
      </div>

      <!-- Two-Column Workspace: Left = Editor, Right = Sticky Live Release Simulator -->
      <div class="grid gap-5 lg:grid-cols-12 items-start">
        <div class="min-w-0 lg:col-span-7 space-y-4">
          <!-- ==================== SIMPLE LIFECYCLE MODE ==================== -->
          <template v-if="mode === 'simple'">
            <!-- Step 1: Global Size Strategy -->
            <div class="plate">
              <div class="plate-header flex-wrap gap-2">
                <div class="flex items-center gap-2">
                  <span class="chip">STEP 1</span>
                  <HardDrive class="h-3.5 w-3.5 text-muted" />
                  <span class="micro-label">GLOBAL SIZE STRATEGY</span>
                  <span v-if="activeSizeStrategy === 'custom'" class="chip text-warn">CUSTOM</span>
                </div>
                <button
                  type="button"
                  class="text-[11px] font-mono text-muted hover:text-fg underline-offset-2 hover:underline cursor-pointer"
                  @click="emit('openSizeLimits')"
                >
                  Fine-tune in Size Limits →
                </button>
              </div>
              <div class="plate-body space-y-3">
                <p class="text-xs text-muted">
                  Choose your default file size floors and ceilings across all quality tiers. Approximate file sizes update immediately in Step 2 below.
                </p>
                <div class="grid grid-cols-1 sm:grid-cols-2 gap-2">
                  <button
                    v-for="preset in SIZE_STRATEGY_PRESETS"
                    :key="preset.key"
                    type="button"
                    :disabled="applyingSizePreset !== null"
                    class="rounded-ui border p-2.5 text-left transition-colors cursor-pointer disabled:opacity-60"
                    :class="
                      activeSizeStrategy === preset.key
                        ? 'border-accent border-l-2 border-l-[var(--accent)] bg-accent/10'
                        : 'border-border bg-bg hover:border-accent/50'
                    "
                    @click="handleApplySizeStrategy(preset.key)"
                  >
                    <div class="flex items-center justify-between gap-2">
                      <span class="text-xs font-semibold text-fg flex items-center gap-1.5">
                        <Loader2
                          v-if="applyingSizePreset === preset.key"
                          class="h-3 w-3 animate-spin text-accent"
                        />
                        <Check
                          v-else-if="activeSizeStrategy === preset.key"
                          class="h-3 w-3 text-accent"
                        />
                        <span>{{ preset.name }}</span>
                      </span>
                      <span
                        class="font-mono text-[10px] px-1.5 py-0.5 rounded-chip border"
                        :class="
                          activeSizeStrategy === preset.key
                            ? 'border-accent/50 bg-accent/15 text-fg'
                            : 'border-border bg-chip text-muted'
                        "
                      >
                        {{ preset.badge }}
                      </span>
                    </div>
                    <p class="mt-1 text-[11px] text-muted leading-snug">{{ preset.tagline }}</p>
                  </button>
                </div>
              </div>
            </div>

            <!-- Step 2: Lifecycle Timeline -->
            <div class="plate">
              <div class="plate-header flex-wrap gap-2">
                <div class="flex items-center gap-2">
                  <span class="chip">STEP 2</span>
                  <span class="micro-label">
                    {{ isTvProfile ? 'TV / ANIME QUALITY LIFECYCLE' : 'MOVIE QUALITY LIFECYCLE' }}
                  </span>
                </div>
                <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
                  <input
                    v-model="draft.upgrade_allowed"
                    type="checkbox"
                    class="accent-[var(--accent)]"
                    @change="markDirty"
                  />
                  <span>Auto-upgrade over time</span>
                </label>
              </div>

              <div class="plate-body space-y-3.5">
                <!-- Curated Anime Presets when media_type === anime -->
                <div v-if="draft.media_type === 'anime' && animePresets.length" class="space-y-1.5">
                  <span class="micro-label block">CURATED ANIME PRESETS</span>
                  <div class="grid gap-2 sm:grid-cols-3">
                    <button
                      v-for="ap in animePresets"
                      :key="ap.id"
                      type="button"
                      class="rounded-ui border p-2.5 text-left transition-colors cursor-pointer"
                      :class="
                        draft.simple_config.anime_preset === ap.id
                          ? 'border-accent bg-accent/10 ring-1 ring-accent/40'
                          : 'border-border bg-bg hover:border-border-strong'
                      "
                      @click="applyAnimePreset(ap)"
                    >
                      <div class="text-xs font-semibold text-fg">{{ ap.name }}</div>
                      <div class="text-[10px] text-muted mt-0.5 leading-snug">{{ ap.description }}</div>
                    </button>
                  </div>
                </div>

                <div class="flex flex-wrap items-center justify-between gap-2 text-xs text-muted">
                  <span>Click any quality below to allow or skip it individually, then choose your upgrade cutoff.</span>
                  <span class="font-mono text-[10px] tabular-nums">
                    Est. size per {{ lifecycleRuntimeBasis.label }}
                  </span>
                </div>

                <!-- Individual Quality Stage Toggles -->
                <div class="grid grid-cols-2 gap-2 sm:grid-cols-3">
                  <button
                    v-for="stage in activeStages"
                    :key="stage.id"
                    type="button"
                    class="rounded-ui border p-2 text-left transition-colors cursor-pointer"
                    :class="
                      stageState(stage.id) === 'target' || stageState(stage.id) === 'single'
                        ? 'border-ok/60 bg-ok-soft'
                        : stageState(stage.id) === 'allowed'
                          ? 'border-accent bg-accent/10'
                          : 'border-dashed border-border bg-bg opacity-55 hover:opacity-90'
                    "
                    :title="stage.hint"
                    @click="onStagePillClick(stage.id)"
                  >
                    <div class="flex items-center justify-between gap-1">
                      <span class="text-xs font-semibold text-fg truncate">{{ stage.shortLabel }}</span>
                      <span
                        class="font-mono text-[9px] font-semibold shrink-0"
                        :class="
                          stageState(stage.id) === 'target' || stageState(stage.id) === 'single'
                            ? 'text-ok'
                            : stageState(stage.id) === 'allowed'
                              ? 'text-accent'
                              : 'text-muted'
                        "
                      >
                        {{
                          stageState(stage.id) === 'single'
                            ? 'ONLY'
                            : stageState(stage.id) === 'target'
                              ? 'TARGET'
                              : stageState(stage.id) === 'allowed'
                                ? 'ALLOWED'
                                : 'SKIP'
                        }}
                      </span>
                    </div>
                    <div class="mt-0.5 text-[10px] text-muted truncate">{{ stage.hint }}</div>
                    <div
                      v-if="stageSizeRange(stage)"
                      class="mt-1 font-mono text-[10px] tabular-nums text-fg/80 truncate"
                    >
                      ≈ {{ stageSizeRange(stage) }}
                    </div>
                  </button>
                </div>

                <!-- Target Cutoff Dropdown -->
                <div class="pt-1 max-w-sm">
                  <label class="block space-y-1">
                    <span class="micro-label">Upgrade Until (Target Cutoff)</span>
                    <select
                      :value="currentTargetStageId"
                      class="field text-base sm:text-xs"
                      :disabled="allowedStages.length <= 1"
                      @change="setTargetStage(($event.target as HTMLSelectElement).value)"
                    >
                      <option v-for="s in allowedStages" :key="s.id" :value="s.id">{{ s.label }}</option>
                    </select>
                  </label>
                </div>
              </div>
            </div>

            <!-- Step 3: Video Format, Language & Compatibility -->
            <div class="plate">
              <div class="plate-header">
                <div class="flex items-center gap-2">
                  <span class="chip">STEP 3</span>
                  <span class="micro-label">VIDEO FORMAT, AUDIO &amp; COMPATIBILITY</span>
                </div>
              </div>
              <div class="plate-body space-y-3.5">
                <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
                  <label class="block space-y-1">
                    <span class="micro-label">Video Encoding</span>
                    <select v-model="draft.simple_config.codec" class="field text-base sm:text-xs" @change="markDirty">
                      <option value="any">Any (H.264 / H.265)</option>
                      <option value="h264">Prefer H.264 (Best compatibility)</option>
                      <option value="h265">Prefer H.265 / HEVC (Smaller files)</option>
                      <option value="h264_only">H.264 Only (Block HEVC &amp; AV1)</option>
                    </select>
                  </label>
                  <label class="block space-y-1">
                    <span class="micro-label">Audio Language</span>
                    <select v-model="draft.simple_config.language" class="field text-base sm:text-xs" @change="markDirty">
                      <option value="english_prefer">Prefer English</option>
                      <option value="english_only">English Only</option>
                      <option value="original">Original Language</option>
                      <option value="any">Any Language</option>
                    </select>
                  </label>
                </div>

                <div class="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
                  <label class="flex items-start gap-2.5 rounded-ui border border-border bg-bg p-2.5 cursor-pointer">
                    <input v-model="draft.simple_config.prefer_hdr" type="checkbox" class="mt-0.5 accent-[var(--accent)]" @change="markDirty" />
                    <div class="min-w-0">
                      <div class="text-xs font-semibold text-fg">Prefer HDR</div>
                      <div class="text-[11px] text-muted">Boost Dolby Vision + HDR10 hybrid &amp; HDR10+ releases.</div>
                    </div>
                  </label>

                  <label class="flex items-start gap-2.5 rounded-ui border border-border bg-bg p-2.5 cursor-pointer">
                    <input v-model="draft.simple_config.avoid_incompatible" type="checkbox" class="mt-0.5 accent-[var(--accent)]" @change="markDirty" />
                    <div class="min-w-0">
                      <div class="text-xs font-semibold text-fg">Avoid Incompatible Video</div>
                      <div class="text-[11px] text-muted">Block AV1 &amp; Dolby Vision without HDR10 fallback (prevents green/purple tint).</div>
                    </div>
                  </label>

                  <label class="flex items-start gap-2.5 rounded-ui border border-border bg-bg p-2.5 cursor-pointer">
                    <input v-model="draft.simple_config.prefer_surround" type="checkbox" class="mt-0.5 accent-[var(--accent)]" @change="markDirty" />
                    <div class="min-w-0">
                      <div class="text-xs font-semibold text-fg">Prefer Surround / Atmos</div>
                      <div class="text-[11px] text-muted">Boost TrueHD Atmos, DTS-HD MA, and DD+ Atmos audio tracks.</div>
                    </div>
                  </label>

                  <label class="flex items-start gap-2.5 rounded-ui border border-border bg-bg p-2.5 cursor-pointer">
                    <input v-model="draft.simple_config.block_junk" type="checkbox" class="mt-0.5 accent-[var(--accent)]" @change="markDirty" />
                    <div class="min-w-0">
                      <div class="text-xs font-semibold text-fg">Block Junk Releases</div>
                      <div class="text-[11px] text-muted">Reject 3D SBS/HOU, hardcoded subs, BR-DISK folders, and samples.</div>
                    </div>
                  </label>

                  <label
                    v-if="draft.media_type === 'anime'"
                    class="flex items-start gap-2.5 rounded-ui border border-border bg-bg p-2.5 cursor-pointer sm:col-span-2"
                  >
                    <input v-model="draft.simple_config.prefer_seadex" type="checkbox" class="mt-0.5 accent-[var(--accent)]" @change="markDirty" />
                    <div class="min-w-0">
                      <div class="text-xs font-semibold text-fg">Boost SeaDex Best Releases</div>
                      <div class="text-[11px] text-muted">Award +3000 for SeaDex Best and +1500 for Alt releases when AniList ID is linked.</div>
                    </div>
                  </label>
                </div>
              </div>
            </div>

            <!-- Step 4: Release Groups & Auto-Updating Community Blocklist -->
            <div class="plate">
              <div class="plate-header">
                <div class="flex items-center gap-2">
                  <span class="chip">STEP 4</span>
                  <span class="micro-label">RELEASE GROUPS &amp; COMMUNITY BLOCKLIST</span>
                </div>
              </div>
              <div class="plate-body space-y-3.5">
                <div class="rounded-ui border border-border bg-obi/40 p-3 space-y-2.5">
                  <label class="flex items-start gap-2.5 cursor-pointer">
                    <input
                      v-model="draft.simple_config.block_known_bad_groups"
                      type="checkbox"
                      class="mt-0.5 accent-[var(--accent)]"
                      @change="markDirty"
                    />
                    <div class="min-w-0 flex-1">
                      <div class="flex flex-wrap items-center gap-2">
                        <span class="text-xs font-semibold text-fg">Auto-block known low-quality groups</span>
                        <span class="chip text-[10px]">
                          <ShieldAlert class="h-3 w-3" />
                          {{ badGroupsFeed.groups.length }} active
                        </span>
                      </div>
                      <p class="text-[11px] text-muted mt-0.5">
                        Automatically blocks re-encoders &amp; known bad groups (YTS, MeGusta, EVO…) using a synced community list.
                      </p>
                    </div>
                  </label>

                  <div class="flex flex-col sm:flex-row gap-2">
                    <select
                      v-model="badGroupsSource"
                      class="field flex-1 text-base sm:text-xs"
                      :disabled="refreshingBadGroups"
                      @change="onBadGroupsSourceChange"
                    >
                      <option value="trash">TRaSH Guides (LQ + Bad Dual Groups)</option>
                      <option value="dictionarry">Dictionarry / Profilarr Banned Groups</option>
                      <option value="both">Both (TRaSH + Dictionarry Combined)</option>
                      <option value="custom">Custom Raw URL</option>
                    </select>
                    <button
                      type="button"
                      class="btn btn-sm shrink-0"
                      :disabled="refreshingBadGroups"
                      @click="refreshBadGroupsNow"
                    >
                      <RefreshCw class="h-3.5 w-3.5" :class="{ 'animate-spin': refreshingBadGroups }" />
                      <span>Refresh Now</span>
                    </button>
                  </div>

                  <div v-if="badGroupsSource === 'custom'" class="flex flex-col sm:flex-row gap-2">
                    <input
                      v-model="badGroupsCustomUrl"
                      type="url"
                      placeholder="https://raw.githubusercontent.com/.../groups.txt"
                      class="field flex-1 font-mono text-base sm:text-xs"
                    />
                    <button
                      type="button"
                      class="btn btn-sm btn-primary shrink-0"
                      :disabled="refreshingBadGroups || !badGroupsCustomUrl.trim()"
                      @click="saveAndRefreshBadGroups"
                    >
                      Save &amp; Sync
                    </button>
                  </div>

                  <div class="flex flex-wrap items-center justify-between gap-2 text-[11px] text-muted">
                    <span>
                      {{
                        badGroupsFeed.last_synced_at
                          ? `Last synced ${formatRelative(badGroupsFeed.last_synced_at)}`
                          : 'Using built-in seed until first sync'
                      }}
                    </span>
                    <span v-if="badGroupsFeed.last_error" class="text-err">
                      {{ badGroupsFeed.last_error }}
                    </span>
                  </div>
                </div>

                <!-- Avoid & Prefer Release Group Chips -->
                <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
                  <div class="space-y-2 rounded-ui border border-border bg-bg p-3">
                    <span class="micro-label block">Extra Avoid Groups</span>
                    <div class="flex gap-1.5">
                      <input
                        v-model="avoidGroupInput"
                        type="text"
                        placeholder="e.g. YTS, MeGusta"
                        class="field flex-1 font-mono text-base sm:text-xs"
                        @keyup.enter.prevent="addGroupChip('avoid_groups')"
                      />
                      <button type="button" class="btn btn-sm" @click="addGroupChip('avoid_groups')">Add</button>
                    </div>
                    <div v-if="draft.simple_config.avoid_groups.length" class="flex flex-wrap gap-1.5">
                      <span v-for="g in draft.simple_config.avoid_groups" :key="g" class="chip text-err">
                        {{ g }}
                        <button type="button" class="ml-1 cursor-pointer" @click="removeGroupChip('avoid_groups', g)">
                          <X class="h-3 w-3" />
                        </button>
                      </span>
                    </div>
                  </div>

                  <div class="space-y-2 rounded-ui border border-border bg-bg p-3">
                    <span class="micro-label block">Favorite / Prefer Groups</span>
                    <div class="flex gap-1.5">
                      <input
                        v-model="preferGroupInput"
                        type="text"
                        placeholder="e.g. FLUX, NTb, FraMeSToR"
                        class="field flex-1 font-mono text-base sm:text-xs"
                        @keyup.enter.prevent="addGroupChip('prefer_groups')"
                      />
                      <button type="button" class="btn btn-sm" @click="addGroupChip('prefer_groups')">Add</button>
                    </div>
                    <div v-if="draft.simple_config.prefer_groups.length" class="flex flex-wrap gap-1.5">
                      <span v-for="g in draft.simple_config.prefer_groups" :key="g" class="chip text-ok">
                        {{ g }}
                        <button type="button" class="ml-1 cursor-pointer" @click="removeGroupChip('prefer_groups', g)">
                          <X class="h-3 w-3" />
                        </button>
                      </span>
                    </div>
                  </div>
                </div>
              </div>
            </div>
          </template>

          <!-- ==================== ADVANCED (TRaSH / PROFILARR) MODE ==================== -->
          <template v-else>
            <!-- Step 1: Allowed Qualities, Limits & Quality Groups -->
            <div class="plate">
              <div class="plate-header flex-wrap gap-2">
                <div class="flex items-center gap-2">
                  <span class="chip">STEP 1</span>
                  <span class="micro-label">ALLOWED QUALITIES &amp; UPGRADE TARGET</span>
                </div>
                <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
                  <input
                    v-model="draft.upgrade_allowed"
                    type="checkbox"
                    class="accent-[var(--accent)]"
                    @change="markDirty"
                  />
                  <span>Allow automatic upgrades</span>
                </label>
              </div>
              <div class="plate-body space-y-1.5">
                <div
                  v-for="(tier, idx) in draft.qualities"
                  :key="tier.name"
                  class="rounded-ui border px-3 py-2 transition-colors space-y-2"
                  :class="
                    tier.allowed
                      ? 'border-border-strong bg-bg'
                      : 'border-dashed border-border bg-card opacity-60'
                  "
                >
                  <div class="flex flex-wrap items-center justify-between gap-2">
                    <div class="flex flex-wrap items-center gap-2 min-w-0">
                      <input
                        type="checkbox"
                        :checked="tier.allowed"
                        class="accent-[var(--accent)] cursor-pointer"
                        @change="toggleTierAllowed(idx)"
                      />
                      <span class="text-xs font-semibold text-fg">{{ qualityDisplayLabel(tier.name) }}</span>
                      <span v-if="showRawScores" class="font-mono text-[11px] text-muted">{{ tier.name }}</span>
                      <span v-if="tier.allowed && tier.name === draft.cutoff_quality" class="chip text-accent text-[9px]">
                        TARGET
                      </span>
                      <span v-if="tier.group" class="chip text-info text-[9px]">
                        GROUP: {{ tier.group }}
                      </span>
                      <span v-if="tierSizeHint(tier).isOverride" class="chip text-warn text-[9px]">
                        CUSTOM LIMITS
                      </span>
                    </div>
                    <div class="flex flex-wrap items-center gap-1.5 shrink-0">
                      <span v-if="tierSizeHint(tier).label" class="font-mono text-[11px] text-muted">
                        {{ tierSizeHint(tier).label }}
                      </span>
                      <button
                        v-if="tier.allowed"
                        type="button"
                        class="btn btn-sm text-[11px]"
                        @click="editingLimitsTier = editingLimitsTier === tier.name ? null : tier.name"
                      >
                        {{ editingLimitsTier === tier.name ? 'Hide' : 'Limits & Group' }}
                      </button>
                      <button
                        v-if="tier.allowed && tier.name !== draft.cutoff_quality"
                        type="button"
                        class="btn btn-sm text-[11px]"
                        @click="setCutoff(tier.name)"
                      >
                        Set Target
                      </button>
                    </div>
                  </div>

                  <!-- Expandable Per-Tier Limits & Quality Group Drawer -->
                  <div
                    v-if="editingLimitsTier === tier.name"
                    class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-2 border-t border-border pt-2"
                  >
                    <label class="block space-y-1">
                      <span class="micro-label">Quality Group</span>
                      <input
                        type="text"
                        :value="tier.group ?? ''"
                        placeholder="e.g. WEB 1080p"
                        class="field text-base sm:text-xs"
                        @input="updateTierGroup(idx, ($event.target as HTMLInputElement).value)"
                      />
                    </label>
                    <label class="block space-y-1">
                      <span class="micro-label">Min MB/min</span>
                      <input
                        type="number"
                        min="0"
                        step="1"
                        :value="tier.min_mb_per_min ?? ''"
                        placeholder="Global default"
                        class="field font-mono text-base sm:text-xs"
                        @input="updateTierLimit(idx, 'min_mb_per_min', ($event.target as HTMLInputElement).value)"
                      />
                    </label>
                    <label class="block space-y-1">
                      <span class="micro-label">Max MB/min</span>
                      <input
                        type="number"
                        min="0"
                        step="1"
                        :value="tier.max_mb_per_min ?? ''"
                        placeholder="Global default"
                        class="field font-mono text-base sm:text-xs"
                        @input="updateTierLimit(idx, 'max_mb_per_min', ($event.target as HTMLInputElement).value)"
                      />
                    </label>
                    <div class="flex items-end">
                      <button
                        type="button"
                        class="btn btn-sm w-full"
                        :disabled="!tierSizeHint(tier).isOverride"
                        @click="resetTierLimits(idx)"
                      >
                        Reset to Global
                      </button>
                    </div>
                  </div>
                </div>
              </div>
            </div>

            <!-- Step 2: Preferences & Custom Format Rules -->
            <div class="plate">
              <div class="plate-header flex-wrap gap-2">
                <div class="flex items-center gap-2">
                  <span class="chip">STEP 2</span>
                  <span class="micro-label">PREFERENCES &amp; CUSTOM FORMAT RULES</span>
                </div>
                <button
                  v-if="showRawScores"
                  type="button"
                  class="btn btn-sm"
                  @click="showNewFormat = !showNewFormat"
                >
                  <Plus class="h-3.5 w-3.5" />
                  <span>New Regex Format</span>
                </button>
              </div>

              <div class="plate-body space-y-3.5">
                <!-- Raw Score Thresholds (visible in Raw Scores mode) -->
                <div
                  v-if="showRawScores"
                  class="grid grid-cols-1 sm:grid-cols-3 gap-3 rounded-ui border border-border bg-obi/40 p-3"
                >
                  <label class="block space-y-1">
                    <span class="micro-label">Min Score to Grab</span>
                    <input
                      v-model.number="draft.min_format_score"
                      type="number"
                      class="field font-mono text-base sm:text-xs"
                      @input="markDirty"
                    />
                  </label>
                  <label class="block space-y-1">
                    <span class="micro-label">Upgrade Until Score</span>
                    <input
                      v-model.number="draft.cutoff_format_score"
                      type="number"
                      class="field font-mono text-base sm:text-xs"
                      @input="markDirty"
                    />
                  </label>
                  <label class="block space-y-1">
                    <span class="micro-label">Min Upgrade Gain</span>
                    <input
                      v-model.number="draft.min_upgrade_increment"
                      type="number"
                      min="1"
                      class="field font-mono text-base sm:text-xs"
                      @input="markDirty"
                    />
                  </label>
                </div>

                <!-- Optional Inline Regex Format Creator -->
                <div
                  v-if="showRawScores && showNewFormat"
                  class="rounded-ui border border-accent/40 bg-obi/40 p-3 space-y-2.5"
                >
                  <div class="micro-label">QUICK CREATE CUSTOM FORMAT</div>
                  <div class="grid gap-2 sm:grid-cols-2">
                    <input v-model="newFormat.name" type="text" placeholder="Format name" class="field text-base sm:text-xs" />
                    <select v-model="newFormat.condition_type" class="field text-base sm:text-xs">
                      <option value="release_title">Release Title (Regex)</option>
                      <option value="release_group">Release Group</option>
                      <option value="hdr">HDR Format</option>
                      <option value="audio_codec">Audio Codec</option>
                      <option value="video_codec">Video Codec</option>
                      <option value="edition">Edition</option>
                    </select>
                  </div>
                  <input
                    v-model="newFormat.pattern"
                    type="text"
                    placeholder="Regex or token (e.g. DV|DoVi)"
                    class="field font-mono text-base sm:text-xs"
                  />
                  <div class="flex flex-wrap items-center justify-between gap-2">
                    <div class="flex flex-wrap items-center gap-3 text-xs text-muted">
                      <label class="inline-flex items-center gap-1.5 cursor-pointer">
                        <input v-model="newFormat.negate" type="checkbox" class="accent-[var(--accent)]" />
                        <span>Negate</span>
                      </label>
                      <label class="inline-flex items-center gap-1.5 cursor-pointer">
                        <input v-model="newFormat.include_when_renaming" type="checkbox" class="accent-[var(--accent)]" />
                        <span>Include when renaming</span>
                      </label>
                    </div>
                    <button type="button" class="btn btn-sm btn-primary" :disabled="saving" @click="createInlineFormat">
                      Add Format
                    </button>
                  </div>
                </div>

                <!-- Search, Expand/Collapse All & Filter Pills -->
                <div class="space-y-2">
                  <div class="flex flex-col sm:flex-row gap-2">
                    <div class="relative flex-1">
                      <Search class="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 h-3.5 w-3.5 text-muted" />
                      <input
                        v-model="formatSearch"
                        type="text"
                        placeholder="Search custom formats…"
                        class="field pl-8 text-base sm:text-xs"
                      />
                    </div>
                    <button
                      v-if="groupedFormats.length > 0 && !formatSearch.trim()"
                      type="button"
                      class="btn btn-sm shrink-0"
                      @click="toggleAllGroups"
                    >
                      {{ allGroupsExpanded ? 'Collapse All' : 'Expand All' }}
                    </button>
                  </div>

                  <div class="flex flex-wrap items-center gap-1.5">
                    <button
                      v-for="pill in ([
                        { key: 'active', label: `Active (${activeFormatCount})` },
                        { key: 'preferred', label: `Preferred (${preferredFormatCount})` },
                        { key: 'blocked', label: `Blocked (${blockedFormatCount})` },
                        { key: 'all', label: `All (${formats.length})` },
                      ] as const)"
                      :key="pill.key"
                      type="button"
                      class="px-2.5 py-1 rounded-ui border text-xs font-medium cursor-pointer transition-colors"
                      :class="formatFilter === pill.key ? 'border-accent bg-accent text-accent-fg' : 'border-border bg-bg text-muted hover:text-fg'"
                      @click="formatFilter = pill.key"
                    >
                      {{ pill.label }}
                    </button>
                  </div>
                </div>

                <div
                  v-if="groupedFormats.length === 0"
                  class="rounded-ui border border-dashed border-border p-5 text-center text-xs text-muted"
                >
                  No custom formats match this filter. Switch to <strong>All</strong> or import from TRaSH / Profilarr.
                </div>

                <!-- Collapsible Category Accordions -->
                <div v-else class="space-y-2">
                  <div
                    v-for="group in groupedFormats"
                    :key="group.key"
                    class="rounded-ui border border-border overflow-hidden"
                  >
                    <button
                      type="button"
                      class="flex w-full items-center justify-between gap-2 bg-obi px-3 py-2 text-left text-xs font-semibold text-fg cursor-pointer"
                      @click="toggleCategory(group.key)"
                    >
                      <div class="flex items-center gap-2 min-w-0">
                        <ChevronDown v-if="isCategoryOpen(group.key)" class="h-4 w-4 shrink-0 text-muted" />
                        <ChevronRight v-else class="h-4 w-4 shrink-0 text-muted" />
                        <span class="uppercase tracking-wider truncate">{{ group.label }}</span>
                        <span class="chip font-mono text-[10px]">{{ group.items.length }}</span>
                      </div>
                      <div class="flex items-center gap-1.5 text-[11px] shrink-0">
                        <span v-if="group.preferredCount > 0" class="text-ok font-medium">
                          {{ group.preferredCount }} preferred
                        </span>
                        <span v-if="group.preferredCount > 0 && group.blockedCount > 0" class="text-muted">·</span>
                        <span v-if="group.blockedCount > 0" class="text-err font-medium">
                          {{ group.blockedCount }} blocked
                        </span>
                      </div>
                    </button>

                    <div v-if="isCategoryOpen(group.key)" class="divide-y divide-border bg-bg">
                      <div
                        v-for="cf in group.items"
                        :key="String(cf.id)"
                        class="flex flex-col sm:flex-row sm:items-center sm:justify-between gap-2 px-3 py-2 text-xs"
                      >
                        <div class="min-w-0 flex-1">
                          <div class="flex flex-wrap items-center gap-1.5">
                            <span class="font-medium text-fg">{{ cf.name }}</span>
                            <span v-if="cf.include_when_renaming" class="chip text-[9px]">RENAME TAG</span>
                          </div>
                          <div v-if="cf.description && !showRawScores" class="text-[11px] text-muted truncate">
                            {{ cf.description }}
                          </div>
                          <div v-if="showRawScores" class="flex flex-wrap items-center gap-3 text-[11px] font-mono text-muted mt-0.5">
                            <span>{{ cf.source }} · {{ cf.conditions.length }} cond</span>
                            <label class="inline-flex items-center gap-1 font-sans cursor-pointer">
                              <input
                                type="checkbox"
                                class="accent-[var(--accent)]"
                                :checked="cf.include_when_renaming"
                                :disabled="togglingFormatId === String(cf.id)"
                                @change="toggleFormatIncludeWhenRenaming(cf)"
                              />
                              <span>Include when renaming</span>
                            </label>
                          </div>
                        </div>

                        <div class="flex flex-wrap items-center gap-1 shrink-0">
                          <template v-if="showRawScores">
                            <input
                              type="number"
                              :value="getFormatScore(String(cf.id))"
                              class="field w-24 font-mono text-right text-base sm:text-xs"
                              aria-label="Custom format score"
                              @change="setFormatScore(String(cf.id), Number(($event.target as HTMLInputElement).value))"
                            />
                          </template>
                          <template v-else>
                            <button
                              v-for="st in STANCES"
                              :key="st.key"
                              type="button"
                              class="px-2 py-1 rounded-ui border text-[11px] transition-colors cursor-pointer"
                              :class="
                                scoreToStance(getFormatScore(String(cf.id))) === st.key
                                  ? st.key === 'never'
                                    ? 'border-err bg-err-soft text-err font-semibold'
                                    : st.key === 'avoid'
                                      ? 'border-warn bg-warn-soft text-warn font-semibold'
                                      : st.key === 'top'
                                        ? 'border-ok bg-ok-soft text-ok font-semibold'
                                        : st.key === 'prefer'
                                          ? 'border-accent bg-accent/15 text-accent font-semibold'
                                          : 'border-border-strong bg-card text-fg font-semibold'
                                  : 'border-border text-muted hover:text-fg'
                              "
                              @click="setFormatScore(String(cf.id), st.score)"
                            >
                              {{ st.label }}
                            </button>
                          </template>
                        </div>
                      </div>
                    </div>
                  </div>
                </div>
              </div>
            </div>
          </template>
        </div>

        <!-- Right Column: Sticky Live Release Simulator -->
        <div class="min-w-0 lg:col-span-5 lg:sticky lg:top-4">
          <div class="plate">
            <div class="plate-header">
              <div class="flex items-center gap-2">
                <FlaskConical class="h-3.5 w-3.5 text-accent" />
                <span class="micro-label">LIVE RELEASE SIMULATOR</span>
                <Loader2 v-if="simulating" class="h-3 w-3 animate-spin text-muted" />
              </div>
              <span v-if="simulation && showRawScores" class="font-mono text-[10px] text-muted">
                Cutoff CF: {{ simulation.effective_cutoff_format_score }}
              </span>
            </div>

            <div class="plate-body space-y-3">
              <!-- Custom Release Tester -->
              <div class="flex flex-col sm:flex-row gap-1.5">
                <input
                  v-model="customReleaseTitle"
                  type="text"
                  placeholder="Test any release name…"
                  class="field flex-1 min-w-0 font-mono text-base sm:text-xs"
                  @keyup.enter="runSimulation"
                />
                <div class="flex items-center gap-1.5 shrink-0">
                  <input
                    v-model="customSizeGb"
                    type="number"
                    step="0.5"
                    min="0.1"
                    class="field w-20 font-mono text-base sm:text-xs"
                    title="Size (GB)"
                    aria-label="Size in GB"
                  />
                  <button type="button" class="btn btn-sm shrink-0" :disabled="simulating" @click="runSimulation">
                    Test
                  </button>
                </div>
              </div>

              <!-- Best Pick Callout -->
              <div
                v-if="simulation?.best_pick"
                class="rounded-ui border border-ok/50 bg-ok-soft p-3 space-y-1"
              >
                <div class="flex items-center gap-1.5 text-xs font-semibold text-ok">
                  <Check class="h-3.5 w-3.5 shrink-0" />
                  <span>Would grab first: {{ simulation.best_pick.quality_label }} ({{ simulation.best_pick.size_gb }} GB)</span>
                </div>
                <div class="font-mono text-[11px] text-muted truncate">
                  {{ simulation.best_pick.raw_title }}
                </div>
              </div>
              <div
                v-else-if="simulation"
                class="rounded-ui border border-err/50 bg-err-soft p-3 text-xs text-err"
              >
                No sample releases would be grabbed with these settings.
              </div>

              <!-- Ranked Release List -->
              <div v-if="simulation?.releases.length" class="space-y-2 max-h-[600px] overflow-y-auto pr-0.5">
                <div
                  v-for="rel in simulation.releases"
                  :key="rel.raw_title"
                  class="rounded-ui border p-2.5 space-y-1.5 text-xs"
                  :class="
                    rel.is_best_pick
                      ? 'border-ok/50 bg-ok-soft/60'
                      : rel.accepted
                        ? 'border-border bg-bg'
                        : 'border-dashed border-border bg-card opacity-70'
                  "
                >
                  <div class="flex items-start justify-between gap-2">
                    <div class="min-w-0">
                      <div class="flex flex-wrap items-center gap-1.5">
                        <span v-if="rel.rank" class="font-mono text-[10px] text-ok font-semibold">#{{ rel.rank }}</span>
                        <span class="font-semibold text-fg">{{ rel.quality_label }}</span>
                        <span class="font-mono text-[11px] text-muted">· {{ rel.size_gb }} GB</span>
                        <span v-if="showRawScores || rel.custom_format_score !== 0" class="font-mono text-[11px] text-muted tabular-nums">
                          · {{ rel.custom_format_score >= 0 ? '+' : '' }}{{ rel.custom_format_score }}
                        </span>
                      </div>
                      <div class="text-[11px] text-muted">{{ rel.label }}</div>
                    </div>
                    <span class="chip shrink-0" :class="rel.accepted ? 'text-ok' : 'text-err'">
                      <Check v-if="rel.accepted" class="h-3 w-3" />
                      <X v-else class="h-3 w-3" />
                      {{ rel.accepted ? 'OK' : 'NO' }}
                    </span>
                  </div>

                  <div class="font-mono text-[10px] text-muted truncate">{{ rel.raw_title }}</div>

                  <div v-if="rel.matched_formats.length" class="flex flex-wrap gap-1">
                    <span v-for="mf in rel.matched_formats" :key="mf.id" class="chip text-[10px]">
                      {{ mf.name }}
                      <template v-if="showRawScores">
                        ({{ mf.score >= 0 ? '+' : '' }}{{ mf.score }})
                      </template>
                    </span>
                  </div>
                  <div v-if="rel.rejection_reasons.length" class="text-[11px] text-err">
                    {{ rel.rejection_reasons.join(' · ') }}
                  </div>
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>
    </template>

    <!-- Create New Profile Modal -->
    <ArchitecturalModal
      :open="createModalOpen"
      :title="`New ${mode === 'simple' ? 'Simple Lifecycle' : 'Advanced'} Profile`"
      size="md"
      :busy="creating"
      @close="createModalOpen = false"
    >
      <form class="space-y-3" @submit.prevent="createNewProfile">
        <div v-if="mode === 'simple'" class="space-y-1.5">
          <span class="micro-label block">Quick-Fill Starter Templates</span>
          <div class="flex flex-wrap gap-1.5">
            <button
              v-for="tpl in QUICK_FILL_TEMPLATES"
              :key="tpl.name"
              type="button"
              class="px-2.5 py-1 rounded-ui border border-border bg-bg hover:border-accent text-xs text-fg cursor-pointer"
              @click="
                createForm.name = tpl.name;
                createForm.media_type = tpl.media;
                createForm.preset = tpl.preset;
              "
            >
              {{ tpl.name }}
            </button>
          </div>
        </div>
        <label class="block space-y-1">
          <span class="micro-label">Profile Name</span>
          <input v-model="createForm.name" type="text" placeholder="e.g. 4K Living Room" class="field text-base sm:text-sm" required />
        </label>
        <label class="block space-y-1">
          <span class="micro-label">Media Type</span>
          <select v-model="createForm.media_type" class="field text-base sm:text-sm">
            <option value="movie">Movies</option>
            <option value="series">TV Series</option>
            <option value="anime">Anime</option>
            <option value="any">Any (Movies &amp; TV)</option>
          </select>
        </label>
        <label class="block space-y-1">
          <span class="micro-label">Starting Preset</span>
          <select v-model="createForm.preset" class="field text-base sm:text-sm">
            <option
              v-for="p in (createForm.media_type === 'series' || createForm.media_type === 'anime' ? TV_PRESETS : MOVIE_PRESETS)"
              :key="p.id"
              :value="p.id"
            >
              {{ p.label }} — {{ p.desc }}
            </option>
          </select>
        </label>
      </form>
      <template #footer>
        <button type="button" class="btn" @click="createModalOpen = false">Cancel</button>
        <button type="button" class="btn btn-primary" :disabled="creating" @click="createNewProfile">
          <Loader2 v-if="creating" class="h-3.5 w-3.5 animate-spin" />
          <span>Create</span>
        </button>
      </template>
    </ArchitecturalModal>

    <ConfirmModal
      :open="confirmDeleteOpen"
      title="Delete Quality Profile"
      :message="`Delete profile '${draft?.name ?? ''}'? Targets using this profile will be unassigned.`"
      confirm-label="Delete"
      danger
      :busy="deleting"
      @close="confirmDeleteOpen = false"
      @confirm="handleDeleteProfile"
    />
  </div>
</template>
