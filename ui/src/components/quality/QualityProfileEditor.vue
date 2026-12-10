<script setup lang="ts">
import {
  Check,
  ChevronDown,
  ChevronRight,
  FlaskConical,
  Loader2,
  Plus,
  RotateCcw,
  Save,
  Search,
  Sparkles,
  Star,
  Trash2,
  X,
} from 'lucide-vue-next';
import { computed, reactive, ref, watch } from 'vue';
import ConfirmModal from '@/components/common/ConfirmModal.vue';
import ArchitecturalModal from '@/components/primitives/ArchitecturalModal.vue';
import {
  createQualityProfile,
  deleteQualityProfile,
  simulateQualityProfile,
  updateQualityProfile,
  type CustomFormatResponse,
  type QualityProfileResponse,
  type QualityTierConfig,
  type SimpleProfileConfig,
  type SimulationResponse,
} from '@/api/quality';
import type { VirtualMediaType } from '@/api/libraries';
import { ApiClientError } from '@/lib/api';

const props = defineProps<{
  mode: 'simple' | 'advanced';
  profiles: QualityProfileResponse[];
  formats: CustomFormatResponse[];
  initialProfileId?: string | null;
}>();

const emit = defineEmits<{
  reload: [];
  openSync: [];
  notify: [message: string];
  error: [message: string];
}>();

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
  canonical: string;
  tiers: string[];
}

const MOVIE_STAGES: LifecycleStage[] = [
  { id: 'cam', label: 'CAM / Workprint', shortLabel: 'CAM', canonical: 'CAM', tiers: ['CAM'] },
  { id: 'telesync', label: 'Telesync / Screener', shortLabel: 'TS', canonical: 'Telesync', tiers: ['Telesync'] },
  { id: 'sd', label: 'SD / DVD', shortLabel: 'SD', canonical: 'SD', tiers: ['SD'] },
  { id: '720p', label: '720p HD', shortLabel: '720p', canonical: 'WEBDL-720p', tiers: ['Bluray-720p', 'WEBDL-720p', 'WEBRip-720p', 'HDTV-720p'] },
  { id: '1080p_web', label: '1080p WEB-DL', shortLabel: '1080p WEB', canonical: 'WEBDL-1080p', tiers: ['WEBDL-1080p', 'WEBRip-1080p'] },
  { id: '1080p_bluray', label: '1080p Blu-ray', shortLabel: '1080p Disc', canonical: 'Bluray-1080p', tiers: ['Bluray-1080p', 'Remux-1080p'] },
  { id: '4k_web', label: '4K WEB-DL', shortLabel: '4K WEB', canonical: 'WEBDL-2160p', tiers: ['WEBDL-2160p', 'WEBRip-2160p'] },
  { id: '4k_bluray', label: '4K Blu-ray', shortLabel: '4K Disc', canonical: 'Bluray-2160p', tiers: ['Bluray-2160p'] },
  { id: '4k_remux', label: '4K Remux', shortLabel: '4K Remux', canonical: 'Remux-2160p', tiers: ['Remux-2160p'] },
];

const TV_STAGES: LifecycleStage[] = [
  { id: 'sd_tv', label: 'SD / 720p HDTV', shortLabel: 'SD/HDTV', canonical: 'HDTV-720p', tiers: ['HDTV-720p', 'SD'] },
  { id: '720p_web', label: '720p WEB-DL', shortLabel: '720p WEB', canonical: 'WEBDL-720p', tiers: ['Bluray-720p', 'WEBDL-720p', 'WEBRip-720p'] },
  { id: '1080p_hdtv', label: '1080p HDTV', shortLabel: '1080p TV', canonical: 'HDTV-1080p', tiers: ['HDTV-1080p'] },
  { id: '1080p_web', label: '1080p WEB-DL', shortLabel: '1080p WEB', canonical: 'WEBDL-1080p', tiers: ['WEBDL-1080p', 'WEBRip-1080p'] },
  { id: '1080p_bluray', label: '1080p Blu-ray', shortLabel: '1080p Disc', canonical: 'Bluray-1080p', tiers: ['Remux-1080p', 'Bluray-1080p'] },
  { id: '4k_web', label: '4K WEB-DL', shortLabel: '4K WEB', canonical: 'WEBDL-2160p', tiers: ['WEBDL-2160p', 'WEBRip-2160p'] },
  { id: '4k_bluray', label: '4K Blu-ray', shortLabel: '4K Disc', canonical: 'Bluray-2160p', tiers: ['Remux-2160p', 'Bluray-2160p'] },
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

function defaultTiers(allowedNames: string[]): QualityTierConfig[] {
  const allowedSet = new Set(allowedNames.map((n) => n.toLowerCase()));
  return CANONICAL_ORDER.map((name) => ({
    name,
    allowed: allowedSet.has(name.toLowerCase()),
    min_mb_per_min: null,
    max_mb_per_min: null,
    group: null,
  }));
}

interface DraftState {
  id: string;
  name: string;
  media_type: VirtualMediaType;
  mode: 'simple' | 'advanced';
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
const activePresets = computed(() => (isTvProfile.value ? TV_PRESETS : MOVIE_PRESETS));

function toDraft(p: QualityProfileResponse): DraftState {
  const existingQualities = p.qualities?.length ? p.qualities.map((q) => ({ ...q })) : [];
  for (const name of CANONICAL_ORDER) {
    if (!existingQualities.some((q) => q.name.toLowerCase() === name.toLowerCase())) {
      existingQualities.push({
        name,
        allowed: false,
        min_mb_per_min: null,
        max_mb_per_min: null,
        group: null,
      });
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

watch(
  [modeProfiles, () => props.initialProfileId],
  ([list, initId]) => {
    if (!list.length) {
      selectedId.value = '';
      draft.value = null;
      simulation.value = null;
      return;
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
      simRuntimeMins.value = target.media_type === 'series' || target.media_type === 'anime' ? 45 : 120;
      void runSimulation();
    }
  },
  { immediate: true },
);

function selectProfile(p: QualityProfileResponse): void {
  selectedId.value = String(p.id);
  draft.value = toDraft(p);
  dirty.value = false;
  const activeCount = Object.values(p.format_scores ?? {}).filter((s) => s !== 0).length;
  formatFilter.value = activeCount > 0 ? 'active' : 'all';
  simRuntimeMins.value = p.media_type === 'series' || p.media_type === 'anime' ? 45 : 120;
  void runSimulation();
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

// ── Simple Mode stage logic ────────────────────────────────────────────────

function stageIndexForTier(stages: LifecycleStage[], tierName: string): number {
  const lower = tierName.toLowerCase();
  const idx = stages.findIndex((s) => s.tiers.some((t) => t.toLowerCase() === lower));
  return idx >= 0 ? idx : Math.min(3, stages.length - 1);
}

const currentStartStageId = computed(() => {
  if (!draft.value) return activeStages.value[0].id;
  const allowed = draft.value.qualities.filter((q) => q.allowed);
  if (!allowed.length) return activeStages.value[0].id;
  let lowestIdx = activeStages.value.length - 1;
  for (const q of allowed) {
    const idx = activeStages.value.findIndex((s) =>
      s.tiers.some((tier) => tier.toLowerCase() === q.name.toLowerCase()),
    );
    if (idx >= 0 && idx < lowestIdx) lowestIdx = idx;
  }
  return activeStages.value[lowestIdx]?.id ?? activeStages.value[0].id;
});

const currentTargetStageId = computed(() => {
  if (!draft.value) return activeStages.value[activeStages.value.length - 1].id;
  const idx = stageIndexForTier(activeStages.value, draft.value.cutoff_quality);
  return activeStages.value[idx]?.id ?? activeStages.value[0].id;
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

function stageState(stageId: string): 'blocked' | 'start' | 'upgrade' | 'target' | 'single' {
  const stages = activeStages.value;
  const idx = stages.findIndex((s) => s.id === stageId);
  const sIdx = stages.findIndex((s) => s.id === currentStartStageId.value);
  const tIdx = stages.findIndex((s) => s.id === currentTargetStageId.value);
  if (idx < sIdx || idx > tIdx) return 'blocked';
  if (sIdx === tIdx && idx === sIdx) return 'single';
  if (idx === sIdx) return 'start';
  if (idx === tIdx) return 'target';
  return 'upgrade';
}

function onStagePillClick(stageId: string): void {
  const stages = activeStages.value;
  const idx = stages.findIndex((s) => s.id === stageId);
  const sIdx = stages.findIndex((s) => s.id === currentStartStageId.value);
  const tIdx = stages.findIndex((s) => s.id === currentTargetStageId.value);
  if (idx < sIdx) applyLifecycleRange(stageId, currentTargetStageId.value);
  else if (idx > tIdx) applyLifecycleRange(currentStartStageId.value, stageId);
  else if (idx === sIdx && sIdx < tIdx) applyLifecycleRange(stages[sIdx + 1].id, currentTargetStageId.value);
  else if (idx === tIdx && tIdx > sIdx) applyLifecycleRange(currentStartStageId.value, stages[tIdx - 1].id);
  else applyLifecycleRange(stageId, stageId);
}

function applySimplePreset(preset: SimplePreset): void {
  if (!draft.value) return;
  draft.value.upgrade_allowed = preset.startStage !== preset.targetStage;
  applyLifecycleRange(preset.startStage, preset.targetStage);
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

// ── Advanced Mode tier & CF scoring ────────────────────────────────────────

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

const groupedFormats = computed(() => {
  const q = formatSearch.value.trim().toLowerCase();
  const groups = new Map<string, CustomFormatResponse[]>();
  for (const cf of props.formats) {
    const score = getFormatScore(String(cf.id));
    if (formatFilter.value === 'active' && score === 0) continue;
    if (formatFilter.value === 'preferred' && score <= 0) continue;
    if (formatFilter.value === 'blocked' && score >= 0) continue;
    if (q && !cf.name.toLowerCase().includes(q) && !cf.category.toLowerCase().includes(q)) continue;
    const cat = cf.category || 'Other';
    const arr = groups.get(cat) ?? [];
    arr.push(cf);
    groups.set(cat, arr);
  }
  return Array.from(groups.entries()).sort(([a], [b]) => a.localeCompare(b));
});

function isCategoryOpen(cat: string): boolean {
  if (cat in expandedCategories.value) return expandedCategories.value[cat];
  return groupedFormats.value.length <= 4;
}

function toggleCategory(cat: string): void {
  expandedCategories.value[cat] = !isCategoryOpen(cat);
}

// ── Live Simulator ─────────────────────────────────────────────────────────

let simTimer: ReturnType<typeof setTimeout> | null = null;
function scheduleSimulation(): void {
  if (simTimer) clearTimeout(simTimer);
  simTimer = setTimeout(() => void runSimulation(), 200);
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
      cutoff_format_score: draft.value.cutoff_format_score,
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
      qualities: defaultTiers(allowed),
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
</script>

<template>
  <div class="space-y-4">
    <!-- Profile Selector Strip -->
    <div class="flex flex-wrap items-center justify-between gap-2">
      <div class="flex flex-wrap items-center gap-1.5 min-w-0">
        <input
          v-if="modeProfiles.length > 4"
          v-model="profileSearch"
          type="text"
          placeholder="Filter profiles…"
          class="field w-44 text-base sm:text-xs"
        />
        <button
          v-for="p in filteredProfiles"
          :key="String(p.id)"
          type="button"
          class="min-h-9 sm:min-h-8 px-3 py-1 rounded-ui border text-xs font-medium transition-colors cursor-pointer"
          :class="
            String(p.id) === selectedId
              ? 'border-accent bg-accent text-accent-fg font-semibold'
              : 'border-border bg-card text-muted hover:text-fg hover:border-border-strong'
          "
          @click="selectProfile(p)"
        >
          {{ p.name }}
        </button>
      </div>

      <div class="flex items-center gap-2 shrink-0">
        <button v-if="mode === 'advanced'" type="button" class="btn btn-sm" @click="emit('openSync')">
          <Sparkles class="h-3.5 w-3.5" />
          <span>Import TRaSH / Profilarr</span>
        </button>
        <button type="button" class="btn btn-sm btn-primary" @click="createModalOpen = true">
          <Plus class="h-3.5 w-3.5" />
          <span>New {{ mode === 'simple' ? 'Simple' : 'Advanced' }} Profile</span>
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

    <!-- Active Profile Editor -->
    <div v-else class="space-y-4">
      <!-- Header & Save Bar -->
      <div class="plate">
        <div class="plate-header flex-wrap">
          <div class="flex items-center gap-2 min-w-0">
            <span class="micro-label">{{ mode === 'simple' ? 'SIMPLE LIFECYCLE' : 'TRASH / PROFILARR ENGINE' }}</span>
            <span v-if="dirty" class="chip text-warn">UNSAVED</span>
          </div>
          <div class="flex items-center gap-1.5">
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
              class="btn btn-sm btn-danger"
              :disabled="saving"
              @click="confirmDeleteOpen = true"
            >
              <Trash2 class="h-3.5 w-3.5" />
              <span>Delete</span>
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
          </div>
        </div>

        <div class="plate-body space-y-4">
          <div class="grid grid-cols-1 sm:grid-cols-3 gap-3">
            <label class="block space-y-1 sm:col-span-2">
              <span class="micro-label">Profile Name</span>
              <input v-model="draft.name" type="text" class="field text-base sm:text-sm" @input="markDirty" />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Media Type</span>
              <select v-model="draft.media_type" class="field text-base sm:text-sm" @change="markDirty">
                <option value="any">Any (Movies &amp; TV)</option>
                <option value="movie">Movies</option>
                <option value="series">TV Series</option>
                <option value="anime">Anime</option>
              </select>
            </label>
          </div>

          <!-- SIMPLE MODE EDITOR -->
          <template v-if="mode === 'simple'">
            <!-- Quick Presets -->
            <div class="space-y-2">
              <span class="micro-label block">Quick Presets</span>
              <div class="flex flex-wrap gap-2">
                <button
                  v-for="preset in activePresets"
                  :key="preset.id"
                  type="button"
                  class="px-3 py-1.5 rounded-ui border border-border bg-bg hover:border-accent text-left transition-colors cursor-pointer"
                  @click="applySimplePreset(preset)"
                >
                  <div class="text-xs font-semibold text-fg">{{ preset.label }}</div>
                  <div class="font-mono text-[10px] text-muted">{{ preset.desc }}</div>
                </button>
              </div>
            </div>

            <!-- Start -> Target Stage Pills -->
            <div class="space-y-2.5 rounded-ui border border-border bg-obi/50 p-3.5">
              <div class="flex flex-wrap items-center justify-between gap-2">
                <span class="micro-label">Quality Lifecycle (Start → Target Cutoff)</span>
                <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
                  <input
                    v-model="draft.upgrade_allowed"
                    type="checkbox"
                    class="accent-[var(--accent)]"
                    @change="markDirty"
                  />
                  <span>Allow Automatic Upgrades</span>
                </label>
              </div>

              <div class="flex flex-wrap gap-1.5">
                <button
                  v-for="stage in activeStages"
                  :key="stage.id"
                  type="button"
                  class="px-2.5 py-1.5 rounded-ui border font-mono text-[11px] transition-colors cursor-pointer"
                  :class="
                    stageState(stage.id) === 'target' || stageState(stage.id) === 'single'
                      ? 'border-accent bg-accent text-accent-fg font-semibold'
                      : stageState(stage.id) === 'start' || stageState(stage.id) === 'upgrade'
                        ? 'border-ok/60 bg-ok-soft text-fg'
                        : 'border-border bg-bg text-muted opacity-60 hover:opacity-100'
                  "
                  @click="onStagePillClick(stage.id)"
                >
                  {{ stage.shortLabel }}
                  <span v-if="stageState(stage.id) === 'start'" class="ml-1 text-[9px] opacity-80">START</span>
                  <span v-else-if="stageState(stage.id) === 'target'" class="ml-1 text-[9px]">TARGET</span>
                  <span v-else-if="stageState(stage.id) === 'single'" class="ml-1 text-[9px]">ONLY</span>
                </button>
              </div>

              <div class="grid grid-cols-1 sm:grid-cols-2 gap-3 pt-1">
                <label class="block space-y-1">
                  <span class="micro-label">Minimum Accepted (Start)</span>
                  <select
                    :value="currentStartStageId"
                    class="field text-base sm:text-xs"
                    @change="applyLifecycleRange(($event.target as HTMLSelectElement).value, currentTargetStageId)"
                  >
                    <option v-for="s in activeStages" :key="s.id" :value="s.id">{{ s.label }}</option>
                  </select>
                </label>
                <label class="block space-y-1">
                  <span class="micro-label">Upgrade Until (Target Cutoff)</span>
                  <select
                    :value="currentTargetStageId"
                    class="field text-base sm:text-xs"
                    @change="applyLifecycleRange(currentStartStageId, ($event.target as HTMLSelectElement).value)"
                  >
                    <option v-for="s in activeStages" :key="s.id" :value="s.id">{{ s.label }}</option>
                  </select>
                </label>
              </div>
            </div>

            <!-- Plain-English Simple Preferences -->
            <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
              <label class="block space-y-1">
                <span class="micro-label">Video Codec Preference</span>
                <select v-model="draft.simple_config.codec" class="field text-base sm:text-sm" @change="markDirty">
                  <option value="any">Any (H.264 / H.265)</option>
                  <option value="h264">Prefer H.264 (Best compatibility)</option>
                  <option value="h265">Prefer H.265 / HEVC (Smaller files)</option>
                  <option value="h264_only">H.264 Only (Block HEVC)</option>
                </select>
              </label>
              <label class="block space-y-1">
                <span class="micro-label">Audio Language</span>
                <select v-model="draft.simple_config.language" class="field text-base sm:text-sm" @change="markDirty">
                  <option value="english_prefer">Prefer English</option>
                  <option value="english_only">English Only</option>
                  <option value="original">Original Language</option>
                  <option value="any">Any Language</option>
                </select>
              </label>
            </div>

            <div class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 gap-2.5">
              <label class="flex items-center gap-2 rounded-ui border border-border bg-bg px-3 py-2 text-xs text-fg cursor-pointer">
                <input v-model="draft.simple_config.prefer_hdr" type="checkbox" class="accent-[var(--accent)]" @change="markDirty" />
                <span>Prefer HDR (DV+HDR10 / HDR10+)</span>
              </label>
              <label class="flex items-center gap-2 rounded-ui border border-border bg-bg px-3 py-2 text-xs text-fg cursor-pointer">
                <input v-model="draft.simple_config.avoid_incompatible" type="checkbox" class="accent-[var(--accent)]" @change="markDirty" />
                <span>Avoid AV1 &amp; DV without HDR10</span>
              </label>
              <label class="flex items-center gap-2 rounded-ui border border-border bg-bg px-3 py-2 text-xs text-fg cursor-pointer">
                <input v-model="draft.simple_config.prefer_surround" type="checkbox" class="accent-[var(--accent)]" @change="markDirty" />
                <span>Prefer Surround / Atmos</span>
              </label>
              <label class="flex items-center gap-2 rounded-ui border border-border bg-bg px-3 py-2 text-xs text-fg cursor-pointer">
                <input v-model="draft.simple_config.block_junk" type="checkbox" class="accent-[var(--accent)]" @change="markDirty" />
                <span>Block Junk (3D, Hardcoded, Low-Q)</span>
              </label>
              <label class="flex items-center gap-2 rounded-ui border border-border bg-bg px-3 py-2 text-xs text-fg cursor-pointer">
                <input v-model="draft.simple_config.block_known_bad_groups" type="checkbox" class="accent-[var(--accent)]" @change="markDirty" />
                <span>Block Known Bad Groups (YTS, EVO…)</span>
              </label>
              <label
                v-if="draft.media_type === 'anime'"
                class="flex items-center gap-2 rounded-ui border border-border bg-bg px-3 py-2 text-xs text-fg cursor-pointer"
              >
                <input v-model="draft.simple_config.prefer_seadex" type="checkbox" class="accent-[var(--accent)]" @change="markDirty" />
                <span>Boost SeaDex Best Releases</span>
              </label>
            </div>

            <!-- Release Group Chips -->
            <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
              <div class="space-y-2 rounded-ui border border-border bg-bg p-3">
                <span class="micro-label block">Avoid Release Groups</span>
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
                  <span
                    v-for="g in draft.simple_config.avoid_groups"
                    :key="g"
                    class="chip text-err"
                  >
                    {{ g }}
                    <button type="button" class="ml-1 cursor-pointer" @click="removeGroupChip('avoid_groups', g)">
                      <X class="h-3 w-3" />
                    </button>
                  </span>
                </div>
              </div>

              <div class="space-y-2 rounded-ui border border-border bg-bg p-3">
                <span class="micro-label block">Prefer Release Groups</span>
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
                  <span
                    v-for="g in draft.simple_config.prefer_groups"
                    :key="g"
                    class="chip text-ok"
                  >
                    {{ g }}
                    <button type="button" class="ml-1 cursor-pointer" @click="removeGroupChip('prefer_groups', g)">
                      <X class="h-3 w-3" />
                    </button>
                  </span>
                </div>
              </div>
            </div>
          </template>

          <!-- ADVANCED (TRaSH / PROFILARR) MODE EDITOR -->
          <template v-else>
            <div class="grid grid-cols-2 sm:grid-cols-4 gap-3">
              <label class="block space-y-1">
                <span class="micro-label">Min CF Score</span>
                <input
                  v-model.number="draft.min_format_score"
                  type="number"
                  class="field font-mono text-base sm:text-sm"
                  @input="markDirty"
                />
              </label>
              <label class="block space-y-1">
                <span class="micro-label">Cutoff CF Score</span>
                <input
                  v-model.number="draft.cutoff_format_score"
                  type="number"
                  class="field font-mono text-base sm:text-sm"
                  @input="markDirty"
                />
              </label>
              <label class="block space-y-1">
                <span class="micro-label">Min Increment</span>
                <input
                  v-model.number="draft.min_upgrade_increment"
                  type="number"
                  min="1"
                  class="field font-mono text-base sm:text-sm"
                  @input="markDirty"
                />
              </label>
              <div class="flex items-end pb-1.5">
                <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
                  <input
                    v-model="draft.upgrade_allowed"
                    type="checkbox"
                    class="accent-[var(--accent)]"
                    @change="markDirty"
                  />
                  <span>Upgrades Allowed</span>
                </label>
              </div>
            </div>

            <!-- Quality Tiers -->
            <div class="space-y-2">
              <div class="flex items-center justify-between">
                <span class="micro-label">Allowed Quality Tiers &amp; Cutoff</span>
                <span class="font-mono text-[11px] text-muted">Cutoff: {{ draft.cutoff_quality }}</span>
              </div>
              <div class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-1.5">
                <div
                  v-for="(tier, idx) in draft.qualities"
                  :key="tier.name"
                  class="flex items-center justify-between gap-2 rounded-ui border px-2.5 py-1.5 text-xs"
                  :class="tier.allowed ? 'border-border-strong bg-bg text-fg' : 'border-border bg-card text-muted opacity-65'"
                >
                  <label class="flex items-center gap-2 min-w-0 cursor-pointer flex-1">
                    <input
                      type="checkbox"
                      :checked="tier.allowed"
                      class="accent-[var(--accent)]"
                      @change="toggleTierAllowed(idx)"
                    />
                    <span class="font-mono truncate">{{ tier.name }}</span>
                  </label>
                  <button
                    type="button"
                    class="p-1 rounded-ui cursor-pointer"
                    :class="draft.cutoff_quality === tier.name ? 'text-accent' : 'text-muted hover:text-fg'"
                    title="Set as cutoff quality"
                    @click="setCutoff(tier.name)"
                  >
                    <Star class="h-3.5 w-3.5" :fill="draft.cutoff_quality === tier.name ? 'currentColor' : 'none'" />
                  </button>
                </div>
              </div>
            </div>

            <!-- Custom Format Scoring Matrix -->
            <div class="space-y-2.5">
              <div class="flex flex-wrap items-center justify-between gap-2">
                <span class="micro-label">Custom Format Scores ({{ Object.keys(draft.format_scores).length }} active)</span>
                <div class="flex flex-wrap items-center gap-1.5">
                  <button
                    v-for="f in (['active', 'preferred', 'blocked', 'all'] as const)"
                    :key="f"
                    type="button"
                    class="px-2 py-1 rounded-ui border font-mono text-[10px] uppercase cursor-pointer"
                    :class="formatFilter === f ? 'border-accent bg-accent text-accent-fg' : 'border-border bg-bg text-muted'"
                    @click="formatFilter = f"
                  >
                    {{ f }}
                  </button>
                  <div class="relative">
                    <Search class="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 h-3.5 w-3.5 text-muted" />
                    <input
                      v-model="formatSearch"
                      type="text"
                      placeholder="Search CFs…"
                      class="field pl-7 w-40 text-base sm:text-xs"
                    />
                  </div>
                </div>
              </div>

              <div v-if="groupedFormats.length === 0" class="rounded-ui border border-dashed border-border p-4 text-center text-xs text-muted">
                No custom formats match this filter. Switch to "All" or import formats from TRaSH / Profilarr.
              </div>

              <div v-else class="space-y-2">
                <div
                  v-for="[cat, list] in groupedFormats"
                  :key="cat"
                  class="rounded-ui border border-border overflow-hidden"
                >
                  <button
                    type="button"
                    class="flex w-full items-center justify-between bg-obi px-3 py-2 text-left text-xs font-semibold text-fg cursor-pointer"
                    @click="toggleCategory(cat)"
                  >
                    <span>{{ cat }} ({{ list.length }})</span>
                    <ChevronDown v-if="isCategoryOpen(cat)" class="h-4 w-4 text-muted" />
                    <ChevronRight v-else class="h-4 w-4 text-muted" />
                  </button>

                  <div v-if="isCategoryOpen(cat)" class="divide-y divide-border bg-bg">
                    <div
                      v-for="cf in list"
                      :key="String(cf.id)"
                      class="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-xs"
                    >
                      <div class="min-w-0 flex-1">
                        <div class="font-medium text-fg truncate">{{ cf.name }}</div>
                        <div v-if="cf.description" class="text-[11px] text-muted truncate">{{ cf.description }}</div>
                      </div>
                      <div class="flex items-center gap-1.5 shrink-0">
                        <button
                          type="button"
                          class="px-2 py-1 rounded-ui border font-mono text-[10px] cursor-pointer"
                          :class="getFormatScore(String(cf.id)) <= -1000 ? 'border-err bg-err-soft text-err' : 'border-border text-muted hover:text-fg'"
                          @click="setFormatScore(String(cf.id), -10000)"
                        >
                          Block
                        </button>
                        <button
                          type="button"
                          class="px-2 py-1 rounded-ui border font-mono text-[10px] cursor-pointer"
                          :class="getFormatScore(String(cf.id)) === 0 ? 'border-border-strong bg-card text-fg' : 'border-border text-muted hover:text-fg'"
                          @click="setFormatScore(String(cf.id), 0)"
                        >
                          0
                        </button>
                        <button
                          type="button"
                          class="px-2 py-1 rounded-ui border font-mono text-[10px] cursor-pointer"
                          :class="getFormatScore(String(cf.id)) > 0 ? 'border-ok bg-ok-soft text-ok' : 'border-border text-muted hover:text-fg'"
                          @click="setFormatScore(String(cf.id), 1000)"
                        >
                          +1000
                        </button>
                        <input
                          type="number"
                          :value="getFormatScore(String(cf.id))"
                          class="field w-20 font-mono text-right text-base sm:text-xs"
                          aria-label="Custom format score"
                          @change="setFormatScore(String(cf.id), Number(($event.target as HTMLInputElement).value))"
                        />
                      </div>
                    </div>
                  </div>
                </div>
              </div>
            </div>
          </template>
        </div>
      </div>

      <!-- Live Draft Release Simulator -->
      <div class="plate">
        <div class="plate-header">
          <div class="flex items-center gap-2">
            <FlaskConical class="h-3.5 w-3.5 text-accent" />
            <span class="micro-label">LIVE PROFILE SIMULATOR</span>
            <Loader2 v-if="simulating" class="h-3 w-3 animate-spin text-muted" />
          </div>
          <span v-if="simulation" class="font-mono text-[11px] text-muted">
            Effective Cutoff CF: {{ simulation.effective_cutoff_format_score }}
          </span>
        </div>

        <div class="plate-body space-y-3">
          <div class="flex flex-wrap gap-2">
            <input
              v-model="customReleaseTitle"
              type="text"
              placeholder="Test any release name (e.g. Movie.2025.2160p.WEB-DL.DV.HDR10.Atmos-FLUX)"
              class="field flex-1 min-w-0 font-mono text-base sm:text-xs"
              @keyup.enter="runSimulation"
            />
            <input
              v-model="customSizeGb"
              type="number"
              step="0.5"
              min="0.1"
              class="field w-24 font-mono text-base sm:text-xs"
              title="Size (GB)"
              aria-label="Size in GB"
            />
            <button type="button" class="btn btn-sm" :disabled="simulating" @click="runSimulation">
              Test
            </button>
          </div>

          <div
            v-if="simulation?.custom_result"
            class="rounded-ui border p-3 text-xs space-y-1"
            :class="simulation.custom_result.accepted ? 'border-ok/50 bg-ok-soft' : 'border-err/50 bg-err-soft'"
          >
            <div class="flex flex-wrap items-center justify-between gap-2 font-mono">
              <span class="font-semibold text-fg break-all">{{ simulation.custom_result.raw_title }}</span>
              <span :class="simulation.custom_result.accepted ? 'text-ok font-semibold' : 'text-err font-semibold'">
                {{ simulation.custom_result.accepted ? 'ACCEPTED' : 'REJECTED' }} · {{ simulation.custom_result.quality }} · Score {{ simulation.custom_result.custom_format_score }}
              </span>
            </div>
            <div v-if="simulation.custom_result.matched_formats.length" class="flex flex-wrap gap-1.5">
              <span v-for="mf in simulation.custom_result.matched_formats" :key="mf.id" class="chip">
                {{ mf.name }} ({{ mf.score >= 0 ? '+' : '' }}{{ mf.score }})
              </span>
            </div>
            <div v-if="simulation.custom_result.rejection_reasons.length" class="text-err">
              {{ simulation.custom_result.rejection_reasons.join(' · ') }}
            </div>
          </div>

          <div v-if="simulation?.samples.length" class="divide-y divide-border rounded-ui border border-border bg-bg text-xs">
            <div
              v-for="s in simulation.samples"
              :key="s.raw_title"
              class="flex flex-wrap items-center justify-between gap-2 px-3 py-2"
            >
              <div class="min-w-0 flex-1">
                <div class="font-mono text-fg truncate">{{ s.raw_title }}</div>
                <div v-if="s.rejection_reasons.length" class="text-[11px] text-err">
                  {{ s.rejection_reasons.join(' · ') }}
                </div>
                <div v-else-if="s.matched_formats.length" class="flex flex-wrap gap-1 mt-0.5">
                  <span v-for="mf in s.matched_formats" :key="mf.id" class="chip text-[10px]">
                    {{ mf.name }} {{ mf.score >= 0 ? '+' : '' }}{{ mf.score }}
                  </span>
                </div>
              </div>
              <div class="flex items-center gap-2 font-mono text-[11px] shrink-0">
                <span class="text-muted">{{ s.quality }}</span>
                <span class="tabular-nums">{{ s.custom_format_score >= 0 ? '+' : '' }}{{ s.custom_format_score }}</span>
                <span class="chip" :class="s.accepted ? 'text-ok' : 'text-err'">
                  <Check v-if="s.accepted" class="h-3 w-3" />
                  <X v-else class="h-3 w-3" />
                  {{ s.accepted ? 'OK' : 'NO' }}
                </span>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>

    <!-- Create New Profile Modal -->
    <ArchitecturalModal
      :open="createModalOpen"
      :title="`New ${mode === 'simple' ? 'Simple Lifecycle' : 'Advanced'} Profile`"
      size="md"
      :busy="creating"
      @close="createModalOpen = false"
    >
      <form class="space-y-3" @submit.prevent="createNewProfile">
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
            <option value="any">Any</option>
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
