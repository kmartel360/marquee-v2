<script setup lang="ts">
import { computed, ref } from 'vue';
import { Check, RotateCcw } from 'lucide-vue-next';
import { useI18n } from 'vue-i18n';
import {
  ArchitecturalModal,
  CommandBar,
  ObiPosterPlate,
  PageTabs,
  SignalChainCard,
  SlideOverInspector,
  type LifecycleTone,
  type ObiVersionChip,
} from '@/components/primitives';
import { SUPPORTED_LOCALES, resolveAutoLocale } from '@/i18n';
import {
  type ColorMode,
  CORNER_RADII,
  THEME_PRESETS,
  type ThemePresetDefinition,
} from '@/lib/themes';
import { useAppearanceStore } from '@/stores/appearance';
import { useAuthStore } from '@/stores/auth';

const { t } = useI18n();
const appearance = useAppearanceStore();
const auth = useAuthStore();

const canPersist = computed(() => auth.isAuthenticated && !auth.demoPreview);
const autoLocaleCode = computed(() => resolveAutoLocale().toUpperCase());

const colorModeOptions: Array<{ id: ColorMode; labelKey: string }> = [
  { id: 'dark', labelKey: 'appearance.colorMode.modes.dark' },
  { id: 'light', labelKey: 'appearance.colorMode.modes.light' },
  { id: 'system', labelKey: 'appearance.colorMode.modes.system' },
];

function swatchForPreset(presetDef: ThemePresetDefinition) {
  return appearance.resolvedMode === 'dark' ? presetDef.dark : presetDef.light;
}

// Live Interactive Phase 0 Primitives Preview State
interface PreviewItem {
  id: string;
  title: string;
  year: number;
  mediaType: string;
  status: LifecycleTone;
  progress?: string;
  versions: ObiVersionChip[];
  targets: Array<{
    label: string;
    profileName: string;
    status: LifecycleTone;
    statusLabel: string;
    sizeLabel: string;
    specs: string;
    releaseGroup: string;
    cfScore: number;
    cfCutoff: number;
  }>;
}

const PREVIEW_ITEMS: PreviewItem[] = [
  {
    id: 'dune2',
    title: 'Dune: Part Two',
    year: 2024,
    mediaType: 'MOVIE',
    status: 'ok',
    versions: [
      { label: '2160p DV', status: 'ok' },
      { label: '1080p', status: 'ok' },
    ],
    targets: [
      {
        label: '4K Remux',
        profileName: 'UHD Bluray + Remux (TRaSH)',
        status: 'ok',
        statusLabel: 'Cutoff Met',
        sizeLabel: '78.4 GB',
        specs: '2160p · HEVC 10b · DV HDR10 · TrueHD Atmos 7.1',
        releaseGroup: 'FraMeSToR',
        cfScore: 2450,
        cfCutoff: 1800,
      },
      {
        label: '1080p Stream',
        profileName: 'HD-1080p WEB',
        status: 'ok',
        statusLabel: 'Cutoff Met',
        sizeLabel: '12.1 GB',
        specs: '1080p · x264 · DD+ 5.1',
        releaseGroup: 'DON',
        cfScore: 1120,
        cfCutoff: 1000,
      },
    ],
  },
  {
    id: 'br2049',
    title: 'Blade Runner 2049',
    year: 2017,
    mediaType: 'MOVIE',
    status: 'warn',
    versions: [{ label: '2160p HDR', status: 'warn' }],
    targets: [
      {
        label: '4K Remux',
        profileName: 'UHD Bluray + Remux (TRaSH)',
        status: 'warn',
        statusLabel: 'Upgrade',
        sizeLabel: '24.6 GB',
        specs: '2160p · HEVC 10b · DTS-HD MA 7.1',
        releaseGroup: 'SPARKS',
        cfScore: 920,
        cfCutoff: 1800,
      },
    ],
  },
  {
    id: 'andor',
    title: 'Andor',
    year: 2022,
    mediaType: 'TV',
    status: 'err',
    progress: '18/24',
    versions: [{ label: '2160p DV', status: 'err' }],
    targets: [
      {
        label: '2160p WEB-DL',
        profileName: 'UHD WEB-DL',
        status: 'err',
        statusLabel: 'Missing (6)',
        sizeLabel: '52.0 GB',
        specs: '2160p · HEVC · DV · DD+ Atmos',
        releaseGroup: 'NTb',
        cfScore: 1410,
        cfCutoff: 1200,
      },
    ],
  },
];

const previewTab = ref<'all' | 'upgrades' | 'missing'>('all');
const previewSelectionMode = ref(false);
const previewCheckedIds = ref<string[]>(['dune2']);
const inspectorOpen = ref(false);
const selectedPreviewId = ref<string>('dune2');
const modalOpen = ref(false);

const previewTabs = computed(() => [
  { id: 'all', label: t('appearance.preview.tabs.all'), count: PREVIEW_ITEMS.length },
  { id: 'upgrades', label: t('appearance.preview.tabs.upgrades'), count: 1, tone: 'warn' as const },
  { id: 'missing', label: t('appearance.preview.tabs.missing'), count: 1, tone: 'err' as const },
]);

const filteredPreviewItems = computed(() => {
  if (previewTab.value === 'upgrades') {
    return PREVIEW_ITEMS.filter((item) => item.status === 'warn');
  }
  if (previewTab.value === 'missing') {
    return PREVIEW_ITEMS.filter((item) => item.status === 'err');
  }
  return PREVIEW_ITEMS;
});

const activePreviewItem = computed(
  () => PREVIEW_ITEMS.find((i) => i.id === selectedPreviewId.value) ?? PREVIEW_ITEMS[0],
);

function selectPreviewItem(id: string): void {
  selectedPreviewId.value = id;
  inspectorOpen.value = true;
}

function togglePreviewChecked(id: string): void {
  if (previewCheckedIds.value.includes(id)) {
    previewCheckedIds.value = previewCheckedIds.value.filter((x) => x !== id);
  } else {
    previewCheckedIds.value = [...previewCheckedIds.value, id];
  }
}
</script>

<template>
  <div class="mx-auto max-w-5xl space-y-6">
    <!-- Top Architectural Strip -->
    <div class="flex flex-col gap-3 border-b border-border pb-4 sm:flex-row sm:items-center sm:justify-between">
      <p class="text-sm text-muted max-w-2xl">
        {{ t('appearance.subtitle') }}
      </p>

      <div class="flex flex-wrap items-center gap-2 shrink-0">
        <span class="border border-border bg-obi px-2 py-1 font-mono text-[11px] text-muted rounded-ui">
          {{
            appearance.saving
              ? t('appearance.syncStatus.saving')
              : appearance.lastSyncState === 'synced'
                ? t('appearance.syncStatus.syncedAccount')
                : t('appearance.syncStatus.savedLocal')
          }}
        </span>

        <button
          type="button"
          class="inline-flex h-10 sm:h-8 items-center gap-1.5 border border-border bg-card px-3 text-xs font-medium text-fg hover:bg-obi hover:border-border-strong rounded-ui cursor-pointer"
          @click="appearance.resetDefaults(canPersist)"
        >
          <RotateCcw class="h-3.5 w-3.5 text-muted" />
          <span>{{ t('common.resetDefaults') }}</span>
        </button>
      </div>
    </div>

    <!-- Language & Color Mode Row -->
    <div class="grid grid-cols-1 gap-5 lg:grid-cols-2">
      <!-- Language -->
      <section class="border border-border bg-card rounded-ui overflow-hidden">
        <header class="flex items-center justify-between border-b border-border bg-obi px-4 py-2.5">
          <span class="micro-label">{{ t('appearance.language.title') }}</span>
          <span class="font-mono text-[11px] text-muted">
            {{ t('appearance.language.activeLabel', { locale: appearance.activeLocale.toUpperCase() }) }}
          </span>
        </header>

        <div class="p-4 space-y-3">
          <p class="text-xs text-muted">
            {{ t('appearance.language.description') }}
          </p>

          <div>
            <label
              for="appearance-locale-select"
              class="block text-xs font-medium text-fg mb-1.5"
            >
              {{ t('appearance.language.label') }}
            </label>
            <select
              id="appearance-locale-select"
              :value="appearance.locale"
              class="h-10 sm:h-9 w-full border border-border bg-bg px-3 text-base sm:text-sm text-fg rounded-ui focus:border-border-strong focus:outline-none"
              @change="appearance.setLocale(($event.target as HTMLSelectElement).value, canPersist)"
            >
              <option value="auto">
                {{ t('appearance.language.autoOption', { locale: autoLocaleCode }) }}
              </option>
              <option
                v-for="loc in SUPPORTED_LOCALES"
                :key="loc.code"
                :value="loc.code"
              >
                {{ loc.label }} ({{ loc.code.toUpperCase() }})
              </option>
            </select>
          </div>
        </div>
      </section>

      <!-- Color Mode -->
      <section class="border border-border bg-card rounded-ui overflow-hidden">
        <header class="flex items-center justify-between border-b border-border bg-obi px-4 py-2.5">
          <span class="micro-label">{{ t('appearance.colorMode.title') }}</span>
          <span class="font-mono text-[11px] uppercase text-muted">
            {{
              t('appearance.colorMode.resolvedNote', {
                mode: t(`appearance.colorMode.modes.${appearance.resolvedMode}`),
              })
            }}
          </span>
        </header>

        <div class="p-4 space-y-3">
          <p class="text-xs text-muted">
            {{ t('appearance.colorMode.description') }}
          </p>

          <div
            role="radiogroup"
            :aria-label="t('appearance.colorMode.title')"
            class="grid grid-cols-3 border border-border bg-bg p-0.5 rounded-ui"
          >
            <button
              v-for="modeOpt in colorModeOptions"
              :key="modeOpt.id"
              type="button"
              role="radio"
              :aria-checked="appearance.colorMode === modeOpt.id"
              class="min-h-[40px] sm:min-h-[34px] px-3 text-xs font-medium rounded-chip transition-colors cursor-pointer"
              :class="
                appearance.colorMode === modeOpt.id
                  ? 'bg-accent text-accent-fg font-semibold'
                  : 'text-muted hover:text-fg hover:bg-obi'
              "
              @click="appearance.setColorMode(modeOpt.id, canPersist)"
            >
              {{ t(modeOpt.labelKey) }}
            </button>
          </div>
        </div>
      </section>
    </div>

    <!-- Theme Presets (5 Modernist Obi Palettes) -->
    <section class="border border-border bg-card rounded-ui overflow-hidden">
      <header class="flex flex-wrap items-center justify-between gap-2 border-b border-border bg-obi px-4 py-2.5">
        <span class="micro-label">{{ t('appearance.presets.title') }}</span>
        <span class="font-mono text-[11px] uppercase text-muted">
          {{ appearance.preset }} · {{ appearance.resolvedMode }}
        </span>
      </header>

      <div class="p-4 space-y-4">
        <p class="text-xs text-muted">
          {{ t('appearance.presets.description') }}
        </p>

        <div class="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3">
          <button
            v-for="presetDef in THEME_PRESETS"
            :key="presetDef.id"
            type="button"
            :data-preset-card="presetDef.id"
            :aria-pressed="appearance.preset === presetDef.id"
            class="group flex flex-col border text-left rounded-ui overflow-hidden transition-colors cursor-pointer"
            :class="
              appearance.preset === presetDef.id
                ? 'border-accent ring-1 ring-accent bg-obi'
                : 'border-border bg-bg hover:border-border-strong'
            "
            @click="appearance.setPreset(presetDef.id, canPersist)"
          >
            <!-- Miniature Architectural Shell Schematic Preview -->
            <div
              class="flex h-20 w-full border-b"
              :style="{
                backgroundColor: swatchForPreset(presetDef).bg,
                borderColor: swatchForPreset(presetDef).border,
              }"
            >
              <!-- Mini Committed Rail -->
              <div
                class="w-10 shrink-0 border-r p-2 flex flex-col justify-between"
                :style="{
                  backgroundColor: swatchForPreset(presetDef).rail,
                  borderColor: swatchForPreset(presetDef).border,
                }"
              >
                <span
                  class="h-2.5 w-2.5 rounded-[2px]"
                  :style="{ backgroundColor: swatchForPreset(presetDef).accent }"
                />
                <div class="space-y-1">
                  <span
                    class="block h-1 w-full opacity-55"
                    :style="{ backgroundColor: swatchForPreset(presetDef).accent }"
                  />
                  <span class="block h-1 w-4/5 bg-white/25" />
                </div>
              </div>

              <!-- Mini Workspace + Obi-Strip Poster Schematic -->
              <div class="flex flex-1 items-center gap-2 p-2.5">
                <div
                  class="flex h-full w-10 flex-col overflow-hidden border"
                  :style="{
                    backgroundColor: swatchForPreset(presetDef).card,
                    borderColor: swatchForPreset(presetDef).border,
                  }"
                >
                  <div class="flex-1" />
                  <div
                    class="h-[2px] w-full"
                    :style="{ backgroundColor: swatchForPreset(presetDef).accent }"
                  />
                  <div
                    class="h-3.5 w-full border-t"
                    :style="{
                      backgroundColor: swatchForPreset(presetDef).obi,
                      borderColor: swatchForPreset(presetDef).border,
                    }"
                  />
                </div>
                <div class="flex-1 space-y-1.5">
                  <div
                    class="h-2 w-3/4 border"
                    :style="{
                      backgroundColor: swatchForPreset(presetDef).card,
                      borderColor: swatchForPreset(presetDef).border,
                    }"
                  />
                  <div
                    class="h-2 w-1/2"
                    :style="{ backgroundColor: swatchForPreset(presetDef).obi }"
                  />
                </div>
              </div>
            </div>

            <!-- Preset Label & Swatch Chips -->
            <div class="flex flex-1 flex-col justify-between gap-2 p-3">
              <div class="flex items-start justify-between gap-2">
                <div class="min-w-0">
                  <div class="flex flex-wrap items-center gap-1.5">
                    <span class="text-xs font-semibold text-fg">
                      {{ t(presetDef.nameKey) }}
                    </span>
                    <span
                      v-if="presetDef.isDefault"
                      class="border border-border bg-card px-1.5 py-0.5 font-mono text-[10px] text-muted rounded-chip"
                    >
                      {{ t('common.defaultBadge') }}
                    </span>
                  </div>
                  <p class="mt-1 text-[11px] leading-snug text-muted">
                    {{ t(presetDef.descKey) }}
                  </p>
                </div>

                <span
                  v-if="appearance.preset === presetDef.id"
                  class="flex h-5 w-5 shrink-0 items-center justify-center bg-accent text-accent-fg rounded-chip"
                  aria-hidden="true"
                >
                  <Check class="h-3.5 w-3.5" />
                </span>
              </div>

              <div class="flex items-center gap-1.5 pt-1">
                <span
                  class="h-3.5 w-3.5 border rounded-[1px]"
                  :style="{
                    backgroundColor: swatchForPreset(presetDef).rail,
                    borderColor: swatchForPreset(presetDef).border,
                  }"
                />
                <span
                  class="h-3.5 w-3.5 border rounded-[1px]"
                  :style="{
                    backgroundColor: swatchForPreset(presetDef).bg,
                    borderColor: swatchForPreset(presetDef).border,
                  }"
                />
                <span
                  class="h-3.5 w-3.5 border rounded-[1px]"
                  :style="{
                    backgroundColor: swatchForPreset(presetDef).obi,
                    borderColor: swatchForPreset(presetDef).border,
                  }"
                />
                <span
                  class="h-3.5 w-3.5 border rounded-[1px]"
                  :style="{
                    backgroundColor: swatchForPreset(presetDef).accent,
                    borderColor: swatchForPreset(presetDef).border,
                  }"
                />
              </div>
            </div>
          </button>
        </div>
      </div>
    </section>

    <!-- Corner Geometry -->
    <section class="border border-border bg-card rounded-ui overflow-hidden">
      <header class="flex items-center justify-between border-b border-border bg-obi px-4 py-2.5">
        <span class="micro-label">{{ t('appearance.radius.title') }}</span>
        <span class="font-mono text-[11px] uppercase text-muted">{{ appearance.radius }}</span>
      </header>

      <div class="p-4 space-y-3">
        <p class="text-xs text-muted">
          {{ t('appearance.radius.description') }}
        </p>

        <div
          role="radiogroup"
          :aria-label="t('appearance.radius.title')"
          class="grid grid-cols-3 gap-2"
        >
          <button
            v-for="rad in CORNER_RADII"
            :key="rad.id"
            type="button"
            role="radio"
            :data-radius-option="rad.id"
            :aria-checked="appearance.radius === rad.id"
            class="flex min-h-[44px] items-center justify-between border px-3 py-2 text-xs transition-colors rounded-ui cursor-pointer"
            :class="
              appearance.radius === rad.id
                ? 'border-accent bg-obi text-fg font-semibold'
                : 'border-border bg-bg text-muted hover:border-border-strong hover:text-fg'
            "
            @click="appearance.setRadius(rad.id, canPersist)"
          >
            <span>{{ t(rad.labelKey) }}</span>
            <span class="font-mono text-[11px] tabular-nums">{{ t(rad.valueKey) }}</span>
          </button>
        </div>
      </div>
    </section>

    <!-- Live Architectural Primitives Sandbox -->
    <section class="border border-border bg-card rounded-ui overflow-hidden">
      <header class="flex flex-wrap items-center justify-between gap-2 border-b border-border bg-obi px-4 py-2.5">
        <span class="micro-label">{{ t('appearance.preview.title') }}</span>
        <div class="flex flex-wrap items-center gap-2">
          <button
            v-if="auth.demoPreview"
            type="button"
            class="h-8 border border-border bg-card px-2.5 text-xs font-medium text-fg hover:bg-obi rounded-ui cursor-pointer"
            @click="auth.toggleDemoReadOnly()"
          >
            {{ t('appearance.preview.toggleReadOnly') }}
          </button>
          <button
            type="button"
            class="h-8 border border-border bg-card px-2.5 text-xs font-medium text-fg hover:bg-obi rounded-ui cursor-pointer"
            @click="previewSelectionMode = !previewSelectionMode"
          >
            {{ t('appearance.preview.selectMode') }}
          </button>
          <button
            type="button"
            class="h-8 bg-accent px-3 text-xs font-semibold text-accent-fg rounded-ui cursor-pointer"
            @click="modalOpen = true"
          >
            {{ t('appearance.preview.openModal') }}
          </button>
        </div>
      </header>

      <div class="p-4 space-y-4">
        <p class="text-xs text-muted">
          {{ t('appearance.preview.description') }}
        </p>

        <CommandBar
          :metrics="[
            { label: `${filteredPreviewItems.length} TITLES`, tone: 'ok' },
            { label: '229.3 GB' },
          ]"
          :show-secondary-toggle="true"
          :secondary-filter-count="previewSelectionMode ? previewCheckedIds.length : 0"
        >
          <template #filters>
            <PageTabs v-model="previewTab" :tabs="previewTabs" aria-label="Preview filter tabs" />
          </template>
          <template #secondary>
            <div class="text-xs text-muted font-mono">
              {{ t('appearance.preview.inspectorSubtitle') }}
            </div>
          </template>
        </CommandBar>

        <div class="grid grid-cols-1 gap-5 xl:grid-cols-12 items-start">
          <div class="xl:col-span-7 grid grid-cols-2 sm:grid-cols-3 gap-3.5">
            <ObiPosterPlate
              v-for="item in filteredPreviewItems"
              :key="item.id"
              :title="item.title"
              :year="item.year"
              :media-type="item.mediaType"
              :status="item.status"
              :progress="item.progress"
              :versions="item.versions"
              :selectable="previewSelectionMode"
              :checked="previewCheckedIds.includes(item.id)"
              :selected="inspectorOpen && selectedPreviewId === item.id"
              @select="selectPreviewItem(item.id)"
              @toggle-check="togglePreviewChecked(item.id)"
            />
          </div>

          <div class="xl:col-span-5 space-y-2.5">
            <div class="micro-label">
              {{ t('appearance.preview.inspectorTitle') }} — {{ activePreviewItem.title }}
            </div>
            <SignalChainCard
              v-for="target in activePreviewItem.targets"
              :key="target.label"
              :label="target.label"
              :profile-name="target.profileName"
              :status="target.status"
              :status-label="target.statusLabel"
              :size-label="target.sizeLabel"
              :specs="target.specs"
              :release-group="target.releaseGroup"
              :cf-score="target.cfScore"
              :cf-cutoff="target.cfCutoff"
            />
          </div>
        </div>
      </div>
    </section>

    <SlideOverInspector
      :open="inspectorOpen"
      :title="activePreviewItem.title"
      :subtitle="`${activePreviewItem.mediaType} · ${activePreviewItem.year}`"
      mode="overlay"
      @close="inspectorOpen = false"
    >
      <div class="space-y-3">
        <SignalChainCard
          v-for="target in activePreviewItem.targets"
          :key="`drawer-${target.label}`"
          :label="target.label"
          :profile-name="target.profileName"
          :status="target.status"
          :status-label="target.statusLabel"
          :size-label="target.sizeLabel"
          :specs="target.specs"
          :release-group="target.releaseGroup"
          :cf-score="target.cfScore"
          :cf-cutoff="target.cfCutoff"
        />
      </div>
    </SlideOverInspector>

    <ArchitecturalModal
      :open="modalOpen"
      :title="t('appearance.preview.modalTitle')"
      :subtitle="t('appearance.preview.modalSubtitle')"
      @close="modalOpen = false"
    >
      <p class="text-sm text-fg leading-relaxed">
        {{ t('appearance.preview.modalBody') }}
      </p>
      <template #footer>
        <button
          type="button"
          class="h-10 sm:h-8 border border-border bg-card px-3 text-xs font-medium text-fg hover:bg-obi rounded-ui cursor-pointer"
          @click="modalOpen = false"
        >
          {{ t('common.cancel') }}
        </button>
        <button
          type="button"
          class="h-10 sm:h-8 bg-accent px-3.5 text-xs font-semibold text-accent-fg rounded-ui cursor-pointer"
          @click="modalOpen = false"
        >
          {{ t('common.save') }}
        </button>
      </template>
    </ArchitecturalModal>
  </div>
</template>
