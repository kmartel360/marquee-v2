<script setup lang="ts">
import { Check, HardDrive, Loader2, RotateCcw, Save, SlidersHorizontal, X } from 'lucide-vue-next';
import { computed, ref, watch } from 'vue';
import {
  applyQualitySizePreset,
  updateQualityDefinition,
  type QualityDefinitionResponse,
} from '@/api/quality';
import { ApiClientError } from '@/lib/api';
import { formatSizeFromMbMin, qualityDisplayLabel } from '@/lib/quality';

const props = defineProps<{
  definitions: QualityDefinitionResponse[];
}>();

const emit = defineEmits<{
  updated: [definitions: QualityDefinitionResponse[]];
  notify: [message: string];
  error: [message: string];
}>();

interface TierSample {
  label: string;
  mbMin: number;
}

interface TierMeta {
  id: string;
  group: '4K (2160p)' | 'Full HD (1080p)' | 'HD (720p)' | 'Legacy / SD';
  scaleMaxMbMin: number;
  samples: TierSample[];
}

const TIER_META: TierMeta[] = [
  {
    id: 'Remux-2160p',
    group: '4K (2160p)',
    scaleMaxMbMin: 600,
    samples: [
      { label: 'Suspicious / Re-encoded "Remux"', mbMin: 110 },
      { label: 'Typical 4K Remux (FraMeSToR)', mbMin: 390 },
      { label: 'Massive 3-hour IMAX Remux', mbMin: 560 },
    ],
  },
  {
    id: 'Bluray-2160p',
    group: '4K (2160p)',
    scaleMaxMbMin: 400,
    samples: [
      { label: 'Over-compressed 4K mini-encode', mbMin: 35 },
      { label: 'Clean 4K Blu-ray (DON / CtrlHD)', mbMin: 165 },
      { label: 'High-bitrate 4K Blu-ray encode', mbMin: 290 },
    ],
  },
  {
    id: 'WEBDL-2160p',
    group: '4K (2160p)',
    scaleMaxMbMin: 300,
    samples: [
      { label: 'Low-bitrate 4K stream rip', mbMin: 22 },
      { label: 'Apple TV+ / Movies Anywhere 4K', mbMin: 120 },
      { label: 'Sony Bravia Core 4K WEB-DL', mbMin: 240 },
    ],
  },
  {
    id: 'WEBRip-2160p',
    group: '4K (2160p)',
    scaleMaxMbMin: 300,
    samples: [
      { label: 'Tiny low-bitrate 4K WEBRip', mbMin: 20 },
      { label: 'Standard 4K WEBRip', mbMin: 110 },
      { label: 'Oversized 4K WEBRip', mbMin: 230 },
    ],
  },
  {
    id: 'Remux-1080p',
    group: 'Full HD (1080p)',
    scaleMaxMbMin: 350,
    samples: [
      { label: 'Too small for real 1080p Remux', mbMin: 60 },
      { label: 'Standard 1080p Remux', mbMin: 195 },
      { label: 'Dual-audio heavy 1080p Remux', mbMin: 290 },
    ],
  },
  {
    id: 'Bluray-1080p',
    group: 'Full HD (1080p)',
    scaleMaxMbMin: 300,
    samples: [
      { label: 'Micro-encode (YTS / PSA)', mbMin: 16 },
      { label: 'x265 10-bit encode (QxR)', mbMin: 42 },
      { label: 'Transparent x264 Blu-ray (SPARKS)', mbMin: 98 },
      { label: 'Huge uncompressed Blu-ray', mbMin: 270 },
    ],
  },
  {
    id: 'WEBDL-1080p',
    group: 'Full HD (1080p)',
    scaleMaxMbMin: 200,
    samples: [
      { label: 'Fake / broken sample file', mbMin: 5 },
      { label: 'Standard Netflix / Hulu 1080p', mbMin: 38 },
      { label: 'High-bitrate Amazon / ATVP 1080p', mbMin: 78 },
      { label: 'Bloated multi-track 1080p WEB', mbMin: 155 },
    ],
  },
  {
    id: 'WEBRip-1080p',
    group: 'Full HD (1080p)',
    scaleMaxMbMin: 200,
    samples: [
      { label: 'Tiny low-quality WEBRip', mbMin: 9 },
      { label: 'Standard 1080p WEBRip', mbMin: 45 },
      { label: 'Oversized re-encoded WEBRip', mbMin: 145 },
    ],
  },
  {
    id: 'Bluray-720p',
    group: 'HD (720p)',
    scaleMaxMbMin: 180,
    samples: [
      { label: 'Micro 720p rip', mbMin: 8 },
      { label: 'Clean 720p Blu-ray', mbMin: 42 },
      { label: 'Oversized 720p file', mbMin: 150 },
    ],
  },
  {
    id: 'WEBDL-720p',
    group: 'HD (720p)',
    scaleMaxMbMin: 180,
    samples: [
      { label: 'Suspiciously tiny 720p', mbMin: 4 },
      { label: 'Standard 720p WEB-DL', mbMin: 26 },
      { label: 'Oversized 720p WEB-DL', mbMin: 145 },
    ],
  },
  {
    id: 'WEBRip-720p',
    group: 'HD (720p)',
    scaleMaxMbMin: 180,
    samples: [
      { label: 'Suspiciously tiny 720p', mbMin: 4 },
      { label: 'Standard 720p WEBRip', mbMin: 24 },
      { label: 'Oversized 720p WEBRip', mbMin: 145 },
    ],
  },
  {
    id: 'HDTV-1080p',
    group: 'Legacy / SD',
    scaleMaxMbMin: 180,
    samples: [
      { label: 'Tiny 1080p broadcast', mbMin: 6 },
      { label: 'Standard 1080p HDTV', mbMin: 45 },
    ],
  },
  {
    id: 'HDTV-720p',
    group: 'Legacy / SD',
    scaleMaxMbMin: 120,
    samples: [
      { label: 'Tiny 720p broadcast', mbMin: 4 },
      { label: 'Standard 720p HDTV', mbMin: 25 },
    ],
  },
  {
    id: 'SD',
    group: 'Legacy / SD',
    scaleMaxMbMin: 80,
    samples: [
      { label: 'Broken tiny file', mbMin: 0.8 },
      { label: 'Standard DVD / 480p', mbMin: 12 },
    ],
  },
];

const RUNTIME_OPTIONS = [
  { id: 'movie' as const, label: 'Movie (2h)', mins: 120 },
  { id: 'drama' as const, label: 'Drama (45m)', mins: 45 },
  { id: 'sitcom' as const, label: 'Sitcom (22m)', mins: 22 },
];

const PRESET_OPTIONS = [
  {
    key: 'trash',
    name: 'TRaSH Guides',
    badge: 'Recommended',
    tagline: 'Community-tested floors & ceilings that block micro-encodes without clipping high-bitrate discs.',
  },
  {
    key: 'balanced',
    name: 'Balanced',
    badge: 'Everyday',
    tagline: 'Moderate caps for mixed 1080p/4K libraries with predictable disk usage.',
  },
  {
    key: 'compact',
    name: 'Compact',
    badge: 'Space Saver',
    tagline: 'Tighter ceilings tuned for x265 / smaller NAS pools.',
  },
  {
    key: 'relaxed',
    name: 'Relaxed',
    badge: 'Permissive',
    tagline: 'Safety floors only — unlimited maximums so Remux & IMAX releases never get rejected.',
  },
  {
    key: 'custom',
    name: 'Custom',
    badge: 'Power User',
    tagline: 'Fine-tune exact MB/min ranges per quality tier with sliders or table inputs.',
  },
] as const;

function cloneDefs(list: QualityDefinitionResponse[]): QualityDefinitionResponse[] {
  return list.map((d) => ({ ...d }));
}

const draft = ref<QualityDefinitionResponse[]>(cloneDefs(props.definitions));
const activePreset = ref<string>('trash');
const dirtyIds = ref<Set<string>>(new Set());
const saving = ref(false);
const runtimeId = ref<'movie' | 'drama' | 'sitcom'>('movie');
const selectedTierId = ref<string>('Bluray-1080p');
const showMbMin = ref(false);
const showCustomTable = ref(false);

const dirty = computed(() => dirtyIds.value.size > 0);

watch(
  () => props.definitions,
  (val) => {
    draft.value = cloneDefs(val);
    dirtyIds.value = new Set();
  },
  { deep: true },
);

const activeRuntime = computed(
  () => RUNTIME_OPTIONS.find((r) => r.id === runtimeId.value) ?? RUNTIME_OPTIONS[0],
);

const activePresetName = computed(
  () => PRESET_OPTIONS.find((p) => p.key === activePreset.value)?.name ?? 'Custom',
);

const mainGroups = computed(() => {
  const groups: { key: TierMeta['group']; items: TierMeta[] }[] = [
    { key: '4K (2160p)', items: [] },
    { key: 'Full HD (1080p)', items: [] },
    { key: 'HD (720p)', items: [] },
  ];
  for (const m of TIER_META) {
    const g = groups.find((x) => x.key === m.group);
    if (g) g.items.push(m);
  }
  return groups;
});

const legacyTiers = computed(() => TIER_META.filter((m) => m.group === 'Legacy / SD'));

function getTierDef(tierName: string): QualityDefinitionResponse {
  const found = draft.value.find((d) => d.quality_name.toLowerCase() === tierName.toLowerCase());
  if (found) return found;
  return {
    id: '0',
    quality_name: tierName,
    title: qualityDisplayLabel(tierName),
    min_mb_per_min: 10,
    max_mb_per_min: 150,
    preferred_mb_per_min: null,
  };
}

const selectedMeta = computed(
  () => TIER_META.find((m) => m.id === selectedTierId.value) ?? TIER_META[5],
);
const selectedDef = computed(() => getTierDef(selectedTierId.value));

function formatMbMin(val: number): string {
  return Number.isInteger(val) ? String(val) : val.toFixed(1);
}

function formatRange(def: QualityDefinitionResponse): string {
  const mins = activeRuntime.value.mins;
  const minStr = formatSizeFromMbMin(def.min_mb_per_min, mins);
  const maxStr = formatSizeFromMbMin(def.max_mb_per_min ?? null, mins);
  if (showMbMin.value) {
    const rawMax =
      def.max_mb_per_min === null || def.max_mb_per_min === undefined
        ? '∞'
        : formatMbMin(def.max_mb_per_min);
    return `${minStr} – ${maxStr} (${formatMbMin(def.min_mb_per_min)}–${rawMax} MB/m)`;
  }
  return `${minStr} – ${maxStr}`;
}

function barStyle(meta: TierMeta): Record<string, string> {
  const lim = getTierDef(meta.id);
  const leftPct = Math.min(94, (lim.min_mb_per_min / meta.scaleMaxMbMin) * 100);
  const rightPct =
    lim.max_mb_per_min === null || lim.max_mb_per_min === undefined
      ? 100
      : Math.min(100, (lim.max_mb_per_min / meta.scaleMaxMbMin) * 100);
  const widthPct = Math.max(4, rightPct - leftPct);
  return {
    left: `${leftPct}%`,
    width: `${widthPct}%`,
  };
}

function markTierDirty(def: QualityDefinitionResponse): void {
  const next = new Set(dirtyIds.value);
  next.add(String(def.id));
  dirtyIds.value = next;
  activePreset.value = 'custom';
}

function updateSelectedMin(val: number): void {
  const def = draft.value.find((d) => d.quality_name === selectedTierId.value);
  if (!def) return;
  def.min_mb_per_min = Math.max(0, val);
  if (
    def.max_mb_per_min !== null &&
    def.max_mb_per_min !== undefined &&
    def.max_mb_per_min < def.min_mb_per_min + 5
  ) {
    def.max_mb_per_min = def.min_mb_per_min + 5;
  }
  markTierDirty(def);
}

function updateSelectedMax(val: number): void {
  const def = draft.value.find((d) => d.quality_name === selectedTierId.value);
  if (!def) return;
  def.max_mb_per_min = Math.max(val, def.min_mb_per_min + 5);
  markTierDirty(def);
}

function updateTierExactMin(tierName: string, raw: string): void {
  const parsed = Number(raw);
  if (!Number.isFinite(parsed) || parsed < 0) return;
  const def = draft.value.find((d) => d.quality_name === tierName);
  if (!def) return;
  def.min_mb_per_min = Math.round(parsed * 10) / 10;
  if (
    def.max_mb_per_min !== null &&
    def.max_mb_per_min !== undefined &&
    def.max_mb_per_min < def.min_mb_per_min
  ) {
    def.max_mb_per_min = def.min_mb_per_min;
  }
  markTierDirty(def);
}

function updateTierExactMax(tierName: string, raw: string): void {
  const trimmed = raw.trim();
  const def = draft.value.find((d) => d.quality_name === tierName);
  if (!def) return;
  if (!trimmed) {
    def.max_mb_per_min = null;
    markTierDirty(def);
    return;
  }
  const parsed = Number(trimmed);
  if (!Number.isFinite(parsed) || parsed < 0) return;
  def.max_mb_per_min = Math.max(Math.round(parsed * 10) / 10, def.min_mb_per_min);
  markTierDirty(def);
}

function toggleUnlimited(checked: boolean): void {
  const def = draft.value.find((d) => d.quality_name === selectedTierId.value);
  if (!def) return;
  def.max_mb_per_min = checked
    ? null
    : Math.max(Math.round(selectedMeta.value.scaleMaxMbMin * 0.75), def.min_mb_per_min + 5);
  markTierDirty(def);
}

function discardCustomChanges(): void {
  draft.value = cloneDefs(props.definitions);
  dirtyIds.value = new Set();
}

function selectStrategy(presetKey: string): void {
  if (presetKey === 'custom') {
    activePreset.value = 'custom';
    showMbMin.value = true;
    showCustomTable.value = true;
    return;
  }
  void applyPreset(presetKey);
}

function sampleVerdict(mbMin: number): { ok: boolean; reason: string } {
  const lim = selectedDef.value;
  if (mbMin < lim.min_mb_per_min) {
    return { ok: false, reason: 'Too small (below min)' };
  }
  if (lim.max_mb_per_min !== null && lim.max_mb_per_min !== undefined && mbMin > lim.max_mb_per_min) {
    return { ok: false, reason: 'Too large (above max)' };
  }
  return { ok: true, reason: 'Accepted' };
}

const storageEstimate = computed(() => {
  const lim = selectedDef.value;
  const rt = activeRuntime.value;
  const avgMbMin =
    lim.max_mb_per_min === null || lim.max_mb_per_min === undefined
      ? Math.max(lim.min_mb_per_min * 1.6, 20)
      : (lim.min_mb_per_min + lim.max_mb_per_min) / 2;
  const singleGb = (avgMbMin * rt.mins) / 1024;
  const fmt = (gb: number) => (gb >= 1000 ? `${(gb / 1024).toFixed(1)} TB` : `${Math.round(gb)} GB`);
  if (rt.id === 'movie') {
    return {
      singleGb: singleGb.toFixed(1),
      aLabel: '100 Movies',
      aVal: fmt(singleGb * 100),
      bLabel: '500 Movies',
      bVal: fmt(singleGb * 500),
    };
  }
  return {
    singleGb: singleGb.toFixed(1),
    aLabel: '1 Season (10 eps)',
    aVal: fmt(singleGb * 10),
    bLabel: '10 Seasons (100 eps)',
    bVal: fmt(singleGb * 100),
  };
});

async function applyPreset(presetKey: string): Promise<void> {
  saving.value = true;
  try {
    const res = await applyQualitySizePreset({ preset: presetKey });
    draft.value = cloneDefs(res);
    dirtyIds.value = new Set();
    activePreset.value = presetKey;
    emit('updated', res);
    const displayName = PRESET_OPTIONS.find((p) => p.key === presetKey)?.name ?? presetKey;
    emit('notify', `Applied "${displayName}" size preset.`);
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to apply size preset.');
  } finally {
    saving.value = false;
  }
}

async function saveLimits(): Promise<void> {
  if (!dirtyIds.value.size) return;
  saving.value = true;
  try {
    const toUpdate = draft.value.filter((d) => dirtyIds.value.has(String(d.id)));
    const updatedMap = new Map<string, QualityDefinitionResponse>();
    for (const def of toUpdate) {
      const updated = await updateQualityDefinition(String(def.id), {
        title: def.title,
        min_mb_per_min: def.min_mb_per_min,
        max_mb_per_min: def.max_mb_per_min ?? null,
        preferred_mb_per_min: def.preferred_mb_per_min ?? null,
      });
      updatedMap.set(String(updated.id), updated);
    }
    const merged = draft.value.map((d) => updatedMap.get(String(d.id)) ?? d);
    draft.value = cloneDefs(merged);
    dirtyIds.value = new Set();
    emit('updated', merged);
    emit('notify', `Saved custom size limits for ${toUpdate.length} quality tier(s).`);
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to save custom size limits.');
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <div class="space-y-5">
    <!-- Top Strategy & Runtime Strip -->
    <div class="grid gap-4 lg:grid-cols-12">
      <div class="plate lg:col-span-8">
        <div class="plate-header flex-wrap gap-2">
          <div class="flex flex-wrap items-center gap-2 min-w-0">
            <span class="micro-label">GLOBAL SIZE STRATEGY</span>
            <span class="chip text-ok">
              <Check class="h-3 w-3" />
              {{ activePresetName }}
            </span>
            <span v-if="dirty" class="chip text-warn">UNSAVED</span>
          </div>
          <div class="flex flex-wrap items-center gap-2.5 shrink-0">
            <label class="inline-flex items-center gap-1.5 text-xs text-muted cursor-pointer select-none">
              <input v-model="showMbMin" type="checkbox" class="accent-[var(--accent)]" />
              <span>Show raw MB/min</span>
            </label>
            <button type="button" class="btn btn-sm" @click="showCustomTable = !showCustomTable">
              <SlidersHorizontal class="h-3.5 w-3.5" />
              <span>{{ showCustomTable ? 'Hide Exact Table' : 'Exact MB/min Table' }}</span>
            </button>
          </div>
        </div>

        <div class="plate-body space-y-4">
          <div class="grid gap-2 grid-cols-1 sm:grid-cols-2 lg:grid-cols-5">
            <button
              v-for="p in PRESET_OPTIONS"
              :key="p.key"
              type="button"
              :disabled="saving"
              :aria-pressed="activePreset === p.key"
              class="text-left rounded-ui border p-2.5 transition-colors flex flex-col justify-between min-w-0 cursor-pointer"
              :class="
                activePreset === p.key
                  ? 'border-accent bg-accent/10 ring-1 ring-accent/40'
                  : 'border-border bg-bg hover:border-border-strong'
              "
              @click="selectStrategy(p.key)"
            >
              <div class="space-y-1">
                <div class="flex items-start justify-between gap-1">
                  <span class="text-xs font-semibold text-fg leading-snug">{{ p.name }}</span>
                  <span v-if="activePreset === p.key" class="chip text-ok text-[10px] shrink-0">ACTIVE</span>
                  <span v-else class="chip text-[10px] shrink-0">{{ p.badge }}</span>
                </div>
                <p class="text-[11px] text-muted leading-snug">{{ p.tagline }}</p>
              </div>
            </button>
          </div>

          <!-- Power User Exact MB/min Table -->
          <div
            v-if="showCustomTable"
            class="rounded-ui border border-border bg-obi/40 p-3 space-y-3"
          >
            <div class="flex flex-wrap items-center justify-between gap-2">
              <div class="min-w-0">
                <div class="text-xs font-semibold text-fg">Exact MB/min Overrides</div>
                <p class="text-[11px] text-muted">
                  Leave Max blank for Unlimited. Changes preview live in GB for the selected runtime.
                </p>
              </div>
              <div v-if="dirty" class="flex items-center gap-1.5 shrink-0">
                <button type="button" class="btn btn-sm" :disabled="saving" @click="discardCustomChanges">
                  <RotateCcw class="h-3.5 w-3.5" />
                  <span>Discard</span>
                </button>
                <button type="button" class="btn btn-sm btn-primary" :disabled="saving" @click="saveLimits">
                  <Loader2 v-if="saving" class="h-3.5 w-3.5 animate-spin" />
                  <Save v-else class="h-3.5 w-3.5" />
                  <span>Save Limits</span>
                </button>
              </div>
            </div>

            <div class="grid gap-2 sm:grid-cols-2">
              <div
                v-for="tier in draft"
                :key="String(tier.id)"
                class="rounded-ui border border-border bg-bg p-2.5 space-y-2 min-w-0"
              >
                <div class="flex items-center justify-between gap-2">
                  <span class="text-xs font-semibold text-fg truncate">{{ qualityDisplayLabel(tier.quality_name) }}</span>
                  <span class="text-[11px] font-mono text-muted shrink-0">
                    {{ formatSizeFromMbMin(tier.min_mb_per_min, activeRuntime.mins) }} –
                    {{ formatSizeFromMbMin(tier.max_mb_per_min ?? null, activeRuntime.mins) }}
                  </span>
                </div>
                <div class="grid grid-cols-2 gap-2">
                  <label class="block space-y-1">
                    <span class="micro-label">Min MB/min</span>
                    <input
                      :value="tier.min_mb_per_min"
                      type="number"
                      min="0"
                      step="0.1"
                      class="field font-mono text-base sm:text-xs"
                      @input="updateTierExactMin(tier.quality_name, ($event.target as HTMLInputElement).value)"
                    />
                  </label>
                  <label class="block space-y-1">
                    <span class="micro-label">Max MB/min</span>
                    <input
                      :value="tier.max_mb_per_min ?? ''"
                      type="number"
                      min="0"
                      step="0.1"
                      placeholder="Unlimited"
                      class="field font-mono text-base sm:text-xs"
                      @input="updateTierExactMax(tier.quality_name, ($event.target as HTMLInputElement).value)"
                    />
                  </label>
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>

      <!-- Runtime Context Switcher -->
      <div class="plate lg:col-span-4 flex flex-col justify-between">
        <div class="plate-header">
          <span class="micro-label">PREVIEW SIZES AS</span>
        </div>
        <div class="plate-body space-y-3">
          <p class="text-xs text-muted">
            Limits are stored in MB/min and automatically scale to each movie or episode's actual runtime.
          </p>
          <div class="grid grid-cols-3 gap-1.5">
            <button
              v-for="rt in RUNTIME_OPTIONS"
              :key="rt.id"
              type="button"
              class="min-h-9 sm:min-h-8 px-2 py-1 rounded-ui border text-xs font-medium cursor-pointer transition-colors"
              :class="
                runtimeId === rt.id
                  ? 'border-accent bg-accent text-accent-fg font-semibold'
                  : 'border-border bg-bg text-muted hover:text-fg'
              "
              @click="runtimeId = rt.id"
            >
              {{ rt.label }}
            </button>
          </div>
          <div class="rounded-ui border border-border bg-obi/40 p-2.5 text-[11px] text-muted">
            Click any quality tier below to inspect &amp; tune its Min/Max sliders on the right.
          </div>
        </div>
      </div>
    </div>

    <!-- Main 2-Column Workspace -->
    <div class="grid gap-5 lg:grid-cols-12 items-start">
      <!-- Left: Grouped Visual Range Bars -->
      <div class="lg:col-span-7 space-y-4">
        <div v-for="group in mainGroups" :key="group.key" class="plate">
          <div class="plate-header">
            <span class="micro-label">{{ group.key }}</span>
          </div>
          <div class="plate-body space-y-2">
            <button
              v-for="meta in group.items"
              :key="meta.id"
              type="button"
              class="w-full text-left rounded-ui border p-3 transition-colors cursor-pointer"
              :class="
                selectedTierId === meta.id
                  ? 'border-accent bg-accent/10 ring-1 ring-accent/40'
                  : 'border-border bg-bg hover:border-border-strong'
              "
              @click="selectedTierId = meta.id"
            >
              <div class="flex flex-wrap items-center justify-between gap-2 mb-2">
                <div class="flex items-center gap-2">
                  <span class="text-xs font-semibold text-fg">{{ qualityDisplayLabel(meta.id) }}</span>
                  <span v-if="selectedTierId === meta.id" class="chip text-accent text-[10px]">INSPECTING</span>
                </div>
                <span class="text-xs font-mono tabular-nums text-fg">{{ formatRange(getTierDef(meta.id)) }}</span>
              </div>
              <div class="relative h-2 rounded-full bg-obi overflow-hidden">
                <div
                  class="absolute top-0 bottom-0 rounded-full bg-ok/65 border-x-2 border-ok"
                  :style="barStyle(meta)"
                />
              </div>
            </button>
          </div>
        </div>

        <!-- Collapsed Legacy / SD Tiers -->
        <details class="rounded-ui border border-border bg-card p-3.5">
          <summary class="text-xs font-semibold text-muted cursor-pointer select-none">
            Legacy &amp; SD Formats (HDTV / DVD)
          </summary>
          <div class="mt-3 space-y-2">
            <button
              v-for="meta in legacyTiers"
              :key="meta.id"
              type="button"
              class="w-full text-left rounded-ui border p-2.5 flex items-center justify-between text-xs cursor-pointer transition-colors"
              :class="
                selectedTierId === meta.id
                  ? 'border-accent bg-accent/10'
                  : 'border-border bg-bg hover:border-border-strong'
              "
              @click="selectedTierId = meta.id"
            >
              <span class="font-medium text-fg">{{ qualityDisplayLabel(meta.id) }}</span>
              <span class="font-mono text-muted">{{ formatRange(getTierDef(meta.id)) }}</span>
            </button>
          </div>
        </details>
      </div>

      <!-- Right: Sticky Live Inspector + Storage Estimator -->
      <div class="lg:col-span-5 space-y-4 lg:sticky lg:top-4">
        <div class="plate">
          <div class="plate-header flex-wrap gap-2">
            <span class="micro-label">
              LIVE INSPECTOR · <span class="text-accent">{{ qualityDisplayLabel(selectedTierId) }}</span>
            </span>
            <span class="chip font-mono text-[10px]">{{ activeRuntime.label }}</span>
          </div>

          <div class="plate-body space-y-4">
            <!-- Min / Max Sliders -->
            <div class="rounded-ui border border-border bg-obi/40 p-3 space-y-3">
              <div class="space-y-1.5">
                <div class="flex items-center justify-between gap-2 text-xs">
                  <span class="text-muted">Minimum Accepted</span>
                  <span class="font-mono font-semibold text-fg shrink-0">
                    {{ formatSizeFromMbMin(selectedDef.min_mb_per_min, activeRuntime.mins) }}
                    <span v-if="showMbMin" class="text-muted">({{ formatMbMin(selectedDef.min_mb_per_min) }} MB/m)</span>
                  </span>
                </div>
                <div class="flex items-center gap-2">
                  <input
                    type="range"
                    min="0"
                    :max="Math.round(selectedMeta.scaleMaxMbMin * 0.6)"
                    step="1"
                    :value="Math.min(Math.round(selectedMeta.scaleMaxMbMin * 0.6), Math.round(selectedDef.min_mb_per_min))"
                    class="flex-1 min-w-0 accent-[var(--accent)]"
                    @input="updateSelectedMin(Number(($event.target as HTMLInputElement).value))"
                  />
                  <input
                    :value="selectedDef.min_mb_per_min"
                    type="number"
                    min="0"
                    step="0.1"
                    aria-label="Min MB per minute"
                    class="field w-24 shrink-0 font-mono text-base sm:text-xs"
                    @input="updateTierExactMin(selectedTierId, ($event.target as HTMLInputElement).value)"
                  />
                </div>
              </div>

              <div class="space-y-1.5">
                <div class="flex flex-wrap items-center justify-between gap-2 text-xs">
                  <span class="text-muted">Maximum Allowed</span>
                  <div class="flex items-center gap-2.5">
                    <label class="inline-flex items-center gap-1.5 cursor-pointer text-muted">
                      <input
                        type="checkbox"
                        :checked="selectedDef.max_mb_per_min === null || selectedDef.max_mb_per_min === undefined"
                        class="accent-[var(--accent)]"
                        @change="toggleUnlimited(($event.target as HTMLInputElement).checked)"
                      />
                      <span>Unlimited</span>
                    </label>
                    <span class="font-mono font-semibold text-fg">
                      {{ formatSizeFromMbMin(selectedDef.max_mb_per_min ?? null, activeRuntime.mins) }}
                    </span>
                  </div>
                </div>
                <div class="flex items-center gap-2">
                  <input
                    type="range"
                    min="10"
                    :max="selectedMeta.scaleMaxMbMin"
                    step="5"
                    :disabled="selectedDef.max_mb_per_min === null || selectedDef.max_mb_per_min === undefined"
                    :value="
                      selectedDef.max_mb_per_min === null || selectedDef.max_mb_per_min === undefined
                        ? selectedMeta.scaleMaxMbMin
                        : Math.min(selectedMeta.scaleMaxMbMin, Math.round(selectedDef.max_mb_per_min))
                    "
                    class="flex-1 min-w-0 accent-[var(--accent)] disabled:opacity-40"
                    @input="updateSelectedMax(Number(($event.target as HTMLInputElement).value))"
                  />
                  <input
                    :value="selectedDef.max_mb_per_min ?? ''"
                    type="number"
                    min="0"
                    step="0.1"
                    :disabled="selectedDef.max_mb_per_min === null || selectedDef.max_mb_per_min === undefined"
                    placeholder="∞"
                    aria-label="Max MB per minute"
                    class="field w-24 shrink-0 font-mono text-base sm:text-xs disabled:opacity-50"
                    @input="updateTierExactMax(selectedTierId, ($event.target as HTMLInputElement).value)"
                  />
                </div>
              </div>

              <div v-if="dirty" class="pt-1 flex flex-wrap justify-end gap-1.5">
                <button type="button" class="btn btn-sm" :disabled="saving" @click="discardCustomChanges">
                  <RotateCcw class="h-3.5 w-3.5" />
                  <span>Discard</span>
                </button>
                <button type="button" class="btn btn-sm btn-primary" :disabled="saving" @click="saveLimits">
                  <Loader2 v-if="saving" class="h-3.5 w-3.5 animate-spin" />
                  <Save v-else class="h-3.5 w-3.5" />
                  <span>Save Custom Limits</span>
                </button>
              </div>
            </div>

            <!-- Real-World Sample Release Checks -->
            <div class="space-y-2">
              <span class="micro-label block">REAL-WORLD RELEASE CHECKS</span>
              <div class="divide-y divide-border rounded-ui border border-border bg-bg text-xs">
                <div
                  v-for="sample in selectedMeta.samples"
                  :key="sample.label"
                  class="flex items-center justify-between gap-2 px-3 py-2"
                >
                  <div class="min-w-0">
                    <div class="font-medium text-fg truncate">{{ sample.label }}</div>
                    <div class="font-mono text-[11px] text-muted">
                      {{ formatSizeFromMbMin(sample.mbMin, activeRuntime.mins) }}
                      <span v-if="showMbMin">({{ sample.mbMin }} MB/m)</span>
                    </div>
                  </div>
                  <span
                    class="chip shrink-0"
                    :class="sampleVerdict(sample.mbMin).ok ? 'text-ok' : 'text-err'"
                  >
                    <Check v-if="sampleVerdict(sample.mbMin).ok" class="h-3 w-3" />
                    <X v-else class="h-3 w-3" />
                    {{ sampleVerdict(sample.mbMin).reason }}
                  </span>
                </div>
              </div>
            </div>
          </div>
        </div>

        <!-- Storage Estimator -->
        <div class="plate">
          <div class="plate-header">
            <div class="flex items-center gap-1.5">
              <HardDrive class="h-3.5 w-3.5 text-accent" />
              <span class="micro-label">STORAGE ESTIMATOR</span>
            </div>
            <span class="font-mono text-[11px] text-muted">~{{ storageEstimate.singleGb }} GB / item</span>
          </div>
          <div class="plate-body grid grid-cols-2 gap-2.5 text-xs">
            <div class="rounded-ui border border-border bg-bg p-2.5">
              <div class="text-[11px] text-muted">{{ storageEstimate.aLabel }}</div>
              <div class="font-mono text-base font-semibold text-fg tabular-nums mt-0.5">
                {{ storageEstimate.aVal }}
              </div>
            </div>
            <div class="rounded-ui border border-border bg-bg p-2.5">
              <div class="text-[11px] text-muted">{{ storageEstimate.bLabel }}</div>
              <div class="font-mono text-base font-semibold text-fg tabular-nums mt-0.5">
                {{ storageEstimate.bVal }}
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>
