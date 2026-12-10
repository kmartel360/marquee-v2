<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue';
import {
  ArrowRightLeft,
  CheckCircle2,
  Pencil,
  Plus,
  RefreshCw,
  Trash2,
} from 'lucide-vue-next';
import ConfirmModal from '@/components/common/ConfirmModal.vue';
import ArchitecturalModal from '@/components/primitives/ArchitecturalModal.vue';
import PageTabs from '@/components/primitives/PageTabs.vue';
import CommunitySyncTab from '@/components/quality/CommunitySyncTab.vue';
import QualityProfileEditor from '@/components/quality/QualityProfileEditor.vue';
import {
  applyQualitySizePreset,
  createCustomFormat,
  deleteCustomFormat,
  deleteQualityProfile,
  listCustomFormats,
  listQualityDefinitions,
  listQualityProfiles,
  listSyncSources,
  updateCustomFormat,
  updateQualityProfile,
  type CustomFormatResponse,
  type ProfileSyncSourceResponse,
  type QualityDefinitionResponse,
  type QualityProfileResponse,
} from '@/api/quality';
import { ApiClientError } from '@/lib/api';

type QualityTabId = 'simple' | 'advanced' | 'saved' | 'formats' | 'definitions' | 'sync';

const activeTab = ref<QualityTabId>('simple');
const focusProfileId = ref<string | null>(null);
const loading = ref(true);
const error = ref('');
const feedback = ref('');

const profiles = ref<QualityProfileResponse[]>([]);
const formats = ref<CustomFormatResponse[]>([]);
const definitions = ref<QualityDefinitionResponse[]>([]);
const syncSources = ref<ProfileSyncSourceResponse[]>([]);

// Saved profiles tab filter
const savedSearch = ref('');
const savedModeFilter = ref<'all' | 'simple' | 'advanced'>('all');
const togglingModeId = ref<string | null>(null);

// Custom Format modal
const cfModalOpen = ref(false);
const cfEditId = ref<string | null>(null);
const savingCf = ref(false);
const cfForm = reactive({
  name: '',
  description: '',
  include_when_renaming: false,
  condition_type: 'release_title',
  pattern: '',
});

// Delete confirm
const deleteTarget = ref<{ kind: 'profile' | 'format'; id: string; label: string } | null>(null);
const deleting = ref(false);

const simpleCount = computed(() => profiles.value.filter((p) => p.mode === 'simple').length);
const advancedCount = computed(() => profiles.value.filter((p) => p.mode !== 'simple').length);

const tabs = computed(() => [
  { id: 'simple', label: 'Simple Mode', count: simpleCount.value },
  { id: 'advanced', label: 'Advanced (TRaSH / Profilarr)', count: advancedCount.value },
  { id: 'saved', label: 'Saved Profiles', count: profiles.value.length },
  { id: 'formats', label: 'Custom Formats', count: formats.value.length },
  { id: 'definitions', label: 'Size Limits', count: definitions.value.length },
  { id: 'sync', label: 'Community Sync', count: syncSources.value.length },
]);

const filteredSavedProfiles = computed(() => {
  const q = savedSearch.value.trim().toLowerCase();
  return profiles.value.filter((p) => {
    const isSimple = p.mode === 'simple';
    if (savedModeFilter.value === 'simple' && !isSimple) return false;
    if (savedModeFilter.value === 'advanced' && isSimple) return false;
    if (!q) return true;
    return (
      p.name.toLowerCase().includes(q) ||
      p.media_type.toLowerCase().includes(q) ||
      p.source.toLowerCase().includes(q)
    );
  });
});

function showNotice(msg: string): void {
  error.value = '';
  feedback.value = msg;
}

function showError(msg: string): void {
  feedback.value = '';
  error.value = msg;
}

function openProfileInTab(p: QualityProfileResponse): void {
  focusProfileId.value = String(p.id);
  activeTab.value = p.mode === 'simple' ? 'simple' : 'advanced';
}

function targetSummary(p: QualityProfileResponse): string {
  const allowed = (p.qualities ?? []).filter((q) => q.allowed);
  if (!allowed.length) return p.cutoff_quality;
  const lowest = allowed[allowed.length - 1].name;
  return lowest === p.cutoff_quality ? p.cutoff_quality : `${lowest} → ${p.cutoff_quality}`;
}

async function loadAll(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    const [p, f, d, s] = await Promise.all([
      listQualityProfiles(),
      listCustomFormats(),
      listQualityDefinitions(),
      listSyncSources(),
    ]);
    profiles.value = p;
    formats.value = f;
    definitions.value = d;
    syncSources.value = s;
    if (
      activeTab.value === 'simple' &&
      !p.some((prof) => prof.mode === 'simple') &&
      p.some((prof) => prof.mode !== 'simple')
    ) {
      activeTab.value = 'advanced';
    }
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load quality settings.';
  } finally {
    loading.value = false;
  }
}

async function toggleProfileMode(p: QualityProfileResponse): Promise<void> {
  togglingModeId.value = String(p.id);
  error.value = '';
  feedback.value = '';
  const nextMode = p.mode === 'simple' ? 'advanced' : 'simple';
  try {
    await updateQualityProfile(String(p.id), {
      name: p.name,
      media_type: p.media_type,
      mode: nextMode,
      upgrade_allowed: p.upgrade_allowed,
      cutoff_quality: p.cutoff_quality,
      min_format_score: p.min_format_score,
      cutoff_format_score: p.cutoff_format_score,
      min_upgrade_increment: p.min_upgrade_increment,
      qualities: p.qualities,
      format_scores: p.format_scores,
      simple_config:
        nextMode === 'simple'
          ? {
              enabled: true,
              codec: p.simple_config?.codec ?? 'any',
              language: p.simple_config?.language ?? 'english_prefer',
              prefer_hdr: p.simple_config?.prefer_hdr ?? true,
              avoid_incompatible: p.simple_config?.avoid_incompatible ?? true,
              prefer_surround: p.simple_config?.prefer_surround ?? false,
              block_junk: p.simple_config?.block_junk ?? true,
              block_known_bad_groups: p.simple_config?.block_known_bad_groups ?? true,
              avoid_groups: p.simple_config?.avoid_groups ?? [],
              prefer_groups: p.simple_config?.prefer_groups ?? [],
              anime_preset: p.simple_config?.anime_preset ?? null,
              prefer_seadex: p.simple_config?.prefer_seadex ?? false,
            }
          : null,
    });
    showNotice(`Switched "${p.name}" to ${nextMode === 'simple' ? 'Simple Mode' : 'Advanced (TRaSH / Profilarr)'}.`);
    await loadAll();
  } catch (err) {
    showError(err instanceof ApiClientError ? err.message : 'Failed to switch profile mode.');
  } finally {
    togglingModeId.value = null;
  }
}

function openCreateCf(): void {
  cfEditId.value = null;
  cfForm.name = '';
  cfForm.description = '';
  cfForm.include_when_renaming = false;
  cfForm.condition_type = 'release_title';
  cfForm.pattern = '';
  cfModalOpen.value = true;
}

function openEditCf(cf: CustomFormatResponse): void {
  cfEditId.value = String(cf.id);
  cfForm.name = cf.name;
  cfForm.description = cf.description ?? '';
  cfForm.include_when_renaming = cf.include_when_renaming;
  cfForm.condition_type = cf.conditions[0]?.condition_type ?? 'release_title';
  cfForm.pattern = cf.conditions[0]?.pattern ?? '';
  cfModalOpen.value = true;
}

async function saveCf(): Promise<void> {
  if (!cfForm.name.trim()) return;
  savingCf.value = true;
  error.value = '';
  const body = {
    name: cfForm.name.trim(),
    description: cfForm.description.trim() || null,
    include_when_renaming: cfForm.include_when_renaming,
    conditions: cfForm.pattern.trim()
      ? [{ name: cfForm.name.trim(), condition_type: cfForm.condition_type, pattern: cfForm.pattern.trim(), required: true }]
      : [],
  };
  try {
    if (cfEditId.value) await updateCustomFormat(cfEditId.value, body);
    else await createCustomFormat(body);
    cfModalOpen.value = false;
    showNotice(`Saved custom format "${body.name}".`);
    await loadAll();
  } catch (err) {
    showError(err instanceof ApiClientError ? err.message : 'Failed to save custom format.');
  } finally {
    savingCf.value = false;
  }
}

async function applyPreset(preset: string): Promise<void> {
  error.value = '';
  feedback.value = '';
  try {
    definitions.value = await applyQualitySizePreset({ preset });
    showNotice(`Applied "${preset}" size preset.`);
  } catch (err) {
    showError(err instanceof ApiClientError ? err.message : 'Failed to apply preset.');
  }
}

async function confirmDelete(): Promise<void> {
  if (!deleteTarget.value) return;
  deleting.value = true;
  error.value = '';
  try {
    const { kind, id, label } = deleteTarget.value;
    if (kind === 'profile') await deleteQualityProfile(id);
    else await deleteCustomFormat(id);
    deleteTarget.value = null;
    showNotice(`Deleted "${label}".`);
    await loadAll();
  } catch (err) {
    showError(err instanceof ApiClientError ? err.message : 'Delete failed.');
  } finally {
    deleting.value = false;
  }
}

onMounted(() => void loadAll());
</script>

<template>
  <div class="space-y-4 max-w-5xl min-w-0">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <p class="text-sm text-muted">
        Choose Plain-English Simple Lifecycle profiles or full TRaSH Guides / Profilarr Custom Format scoring.
      </p>
      <button type="button" class="btn btn-sm" :disabled="loading" @click="loadAll">
        <RefreshCw class="h-3.5 w-3.5" :class="{ 'animate-spin': loading }" />
        <span>Refresh</span>
      </button>
    </div>

    <PageTabs v-model="activeTab" :tabs="tabs" aria-label="Quality sections" />

    <div
      v-if="feedback"
      class="flex items-center gap-2 border border-ok/40 bg-ok-soft text-ok px-3 py-2 rounded-ui text-xs font-mono"
      role="status"
    >
      <CheckCircle2 class="h-4 w-4 shrink-0" />
      <span>{{ feedback }}</span>
    </div>
    <p v-if="error" class="alert alert-err" role="alert">{{ error }}</p>

    <div v-if="loading && profiles.length === 0" class="py-10 text-center text-xs font-mono text-muted">
      Loading quality configuration…
    </div>

    <!-- Simple Lifecycle Mode -->
    <QualityProfileEditor
      v-else-if="activeTab === 'simple'"
      mode="simple"
      :profiles="profiles"
      :formats="formats"
      :initial-profile-id="focusProfileId"
      @reload="loadAll"
      @open-sync="activeTab = 'sync'"
      @notify="showNotice"
      @error="showError"
    />

    <!-- Advanced (TRaSH / Profilarr) Mode -->
    <QualityProfileEditor
      v-else-if="activeTab === 'advanced'"
      mode="advanced"
      :profiles="profiles"
      :formats="formats"
      :initial-profile-id="focusProfileId"
      @reload="loadAll"
      @open-sync="activeTab = 'sync'"
      @notify="showNotice"
      @error="showError"
    />

    <!-- Saved Profiles Unified List -->
    <section v-else-if="activeTab === 'saved'" class="space-y-3">
      <div class="flex flex-wrap items-center justify-between gap-2">
        <div class="flex items-center gap-1.5">
          <button
            v-for="pill in ([
              { key: 'all', label: `All (${profiles.length})` },
              { key: 'simple', label: `Simple (${simpleCount})` },
              { key: 'advanced', label: `Advanced (${advancedCount})` },
            ] as const)"
            :key="pill.key"
            type="button"
            class="px-2.5 py-1 rounded-ui border text-xs font-medium cursor-pointer"
            :class="savedModeFilter === pill.key ? 'border-accent bg-accent text-accent-fg' : 'border-border bg-card text-muted'"
            @click="savedModeFilter = pill.key"
          >
            {{ pill.label }}
          </button>
        </div>
        <input
          v-model="savedSearch"
          type="text"
          placeholder="Search saved profiles…"
          class="field w-full sm:w-64 text-base sm:text-xs"
        />
      </div>

      <div v-if="!filteredSavedProfiles.length" class="border border-dashed border-border rounded-ui py-10 text-center text-sm text-muted">
        No quality profiles match this filter.
      </div>
      <div v-else class="divide-y divide-border border border-border rounded-ui bg-card">
        <div
          v-for="p in filteredSavedProfiles"
          :key="String(p.id)"
          class="flex flex-wrap items-center justify-between gap-3 px-4 py-3 text-xs"
        >
          <div class="min-w-0 space-y-1">
            <div class="flex flex-wrap items-center gap-1.5">
              <span class="text-sm font-semibold text-fg">{{ p.name }}</span>
              <span class="chip" :class="p.mode === 'simple' ? 'text-ok' : 'text-info'">
                {{ p.mode === 'simple' ? 'SIMPLE' : 'TRASH / ADVANCED' }}
              </span>
              <span class="chip uppercase">{{ p.media_type }}</span>
              <span class="chip uppercase">{{ p.source }}</span>
            </div>
            <div class="font-mono text-[11px] text-muted">
              {{ targetSummary(p) }} · {{ p.upgrade_allowed ? 'Upgrades on' : 'No upgrades' }}
            </div>
          </div>

          <div class="flex flex-wrap items-center gap-1.5 shrink-0">
            <button type="button" class="btn btn-sm" @click="openProfileInTab(p)">
              <Pencil class="h-3.5 w-3.5" />
              <span>Edit</span>
            </button>
            <button
              type="button"
              class="btn btn-sm"
              :disabled="togglingModeId === String(p.id)"
              @click="toggleProfileMode(p)"
            >
              <ArrowRightLeft class="h-3.5 w-3.5" />
              <span>{{ p.mode === 'simple' ? 'To Advanced' : 'To Simple' }}</span>
            </button>
            <button
              type="button"
              class="btn btn-sm btn-danger"
              @click="deleteTarget = { kind: 'profile', id: String(p.id), label: p.name }"
            >
              <Trash2 class="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      </div>
    </section>

    <!-- Custom Formats -->
    <section v-else-if="activeTab === 'formats'" class="space-y-3">
      <div class="flex justify-end">
        <button type="button" class="btn btn-primary btn-sm" @click="openCreateCf">
          <Plus class="h-3.5 w-3.5" />
          <span>Add Custom Format</span>
        </button>
      </div>
      <div v-if="!formats.length" class="border border-dashed border-border rounded-ui py-10 text-center text-sm text-muted">
        No custom formats yet. Create one or import from TRaSH Guides / Profilarr.
      </div>
      <div v-else class="divide-y divide-border border border-border rounded-ui bg-card">
        <div v-for="cf in formats" :key="String(cf.id)" class="flex flex-wrap items-center justify-between gap-2 px-4 py-2.5 text-xs">
          <div class="min-w-0">
            <div class="flex items-center gap-2">
              <span class="font-semibold text-fg">{{ cf.name }}</span>
              <span class="chip">{{ cf.category }}</span>
              <span class="chip uppercase">{{ cf.source }}</span>
            </div>
            <div v-if="cf.description" class="text-[11px] text-muted truncate">{{ cf.description }}</div>
          </div>
          <div class="flex items-center gap-1.5 shrink-0">
            <button type="button" class="btn btn-sm" @click="openEditCf(cf)">
              <Pencil class="h-3.5 w-3.5" />
            </button>
            <button
              type="button"
              class="btn btn-sm btn-danger"
              @click="deleteTarget = { kind: 'format', id: String(cf.id), label: cf.name }"
            >
              <Trash2 class="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      </div>
    </section>

    <!-- Size Limits -->
    <section v-else-if="activeTab === 'definitions'" class="space-y-3">
      <div class="flex flex-wrap items-center gap-2">
        <span class="micro-label mr-1">Apply Global Preset:</span>
        <button
          v-for="preset in ['trash', 'balanced', 'compact', 'relaxed']"
          :key="preset"
          type="button"
          class="btn btn-sm capitalize"
          @click="applyPreset(preset)"
        >
          {{ preset }}
        </button>
      </div>
      <div class="overflow-x-auto border border-border rounded-ui bg-card">
        <table class="ledger">
          <thead>
            <tr>
              <th>Quality Tier</th>
              <th>Min MB/min</th>
              <th>Max MB/min</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="d in definitions" :key="String(d.id)">
              <td class="font-mono font-semibold text-fg">{{ d.quality_name }}</td>
              <td class="font-mono tabular-nums text-muted">{{ d.min_mb_per_min }}</td>
              <td class="font-mono tabular-nums text-muted">{{ d.max_mb_per_min ?? 'Unlimited' }}</td>
            </tr>
          </tbody>
        </table>
      </div>
    </section>

    <!-- Community Sync (TRaSH Guides & Profilarr Catalog + Recurring Sync) -->
    <CommunitySyncTab
      v-else
      :sync-sources="syncSources"
      @reload="loadAll"
      @notify="showNotice"
      @error="showError"
    />

    <!-- Custom Format Modal -->
    <ArchitecturalModal
      :open="cfModalOpen"
      :title="cfEditId ? 'Edit Custom Format' : 'Add Custom Format'"
      size="md"
      :busy="savingCf"
      @close="cfModalOpen = false"
    >
      <form class="space-y-3" @submit.prevent="saveCf">
        <label class="block space-y-1">
          <span class="micro-label">Name</span>
          <input v-model="cfForm.name" type="text" class="field text-base sm:text-sm" required />
        </label>
        <label class="block space-y-1">
          <span class="micro-label">Description</span>
          <input v-model="cfForm.description" type="text" class="field text-base sm:text-sm" />
        </label>
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Condition Type</span>
            <select v-model="cfForm.condition_type" class="field text-base sm:text-sm">
              <option value="release_title">Release Title (Regex)</option>
              <option value="release_group">Release Group</option>
              <option value="hdr">HDR Format</option>
              <option value="audio_codec">Audio Codec</option>
              <option value="video_codec">Video Codec</option>
              <option value="resolution">Resolution</option>
              <option value="source">Source</option>
              <option value="edition">Edition</option>
            </select>
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Pattern</span>
            <input v-model="cfForm.pattern" type="text" class="field font-mono text-base sm:text-sm" placeholder="e.g. DV|DoVi" />
          </label>
        </div>
        <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
          <input v-model="cfForm.include_when_renaming" type="checkbox" class="accent-[var(--accent)]" />
          <span>Include Custom Format when renaming files</span>
        </label>
      </form>
      <template #footer>
        <button type="button" class="btn" @click="cfModalOpen = false">Cancel</button>
        <button type="button" class="btn btn-primary" :disabled="savingCf" @click="saveCf">Save</button>
      </template>
    </ArchitecturalModal>

    <ConfirmModal
      :open="Boolean(deleteTarget)"
      title="Confirm Delete"
      :message="`Delete '${deleteTarget?.label ?? ''}'?`"
      confirm-label="Delete"
      danger
      :busy="deleting"
      @close="deleteTarget = null"
      @confirm="confirmDelete"
    />
  </div>
</template>
