<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue';
import {
  CheckCircle2,
  FlaskConical,
  Loader2,
  Pencil,
  Play,
  Plus,
  Trash2,
} from 'lucide-vue-next';
import ConfirmModal from '@/components/common/ConfirmModal.vue';
import ArchitecturalModal from '@/components/primitives/ArchitecturalModal.vue';
import PageTabs from '@/components/primitives/PageTabs.vue';
import {
  applyQualitySizePreset,
  createCustomFormat,
  createQualityProfile,
  createSyncSource,
  deleteCustomFormat,
  deleteQualityProfile,
  deleteSyncSource,
  evaluateRelease,
  listCustomFormats,
  listQualityDefinitions,
  listQualityProfiles,
  listSyncSources,
  runSyncSource,
  updateCustomFormat,
  updateQualityProfile,
  type CustomFormatResponse,
  type ProfileMode,
  type ProfileSyncSourceResponse,
  type QualityDefinitionResponse,
  type QualityProfileResponse,
  type ReleaseEvaluation,
} from '@/api/quality';
import type { VirtualMediaType } from '@/api/libraries';
import { ApiClientError } from '@/lib/api';
import { formatRelative } from '@/lib/format';

const activeTab = ref<'profiles' | 'formats' | 'definitions' | 'sync' | 'tester'>('profiles');
const loading = ref(true);
const error = ref('');
const feedback = ref('');

const profiles = ref<QualityProfileResponse[]>([]);
const formats = ref<CustomFormatResponse[]>([]);
const definitions = ref<QualityDefinitionResponse[]>([]);
const syncSources = ref<ProfileSyncSourceResponse[]>([]);

// Profile modal
const profileModalOpen = ref(false);
const profileEditId = ref<string | null>(null);
const savingProfile = ref(false);
const profileForm = reactive({
  name: '',
  media_type: 'any' as VirtualMediaType,
  mode: 'advanced' as ProfileMode,
  cutoff_quality: 'Bluray-1080p',
  upgrade_allowed: true,
  min_format_score: 0,
  cutoff_format_score: 10000,
});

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

// Sync source modal
const syncModalOpen = ref(false);
const savingSync = ref(false);
const syncForm = reactive({
  name: '',
  kind: 'trash_guides',
  media_type: 'movie',
  repo_url: 'https://github.com/TRaSH-Guides/Guides',
  branch: 'master',
  enabled: true,
});

// Release tester
const testTitle = ref('');
const testProfileId = ref('');
const testing = ref(false);
const testResult = ref<ReleaseEvaluation | null>(null);

// Delete confirm
const deleteTarget = ref<{ kind: 'profile' | 'format' | 'sync'; id: string; label: string } | null>(null);
const deleting = ref(false);

const tabs = computed(() => [
  { id: 'profiles', label: 'Quality Profiles', count: profiles.value.length },
  { id: 'formats', label: 'Custom Formats', count: formats.value.length },
  { id: 'definitions', label: 'Size Limits', count: definitions.value.length },
  { id: 'sync', label: 'TRaSH / Sync', count: syncSources.value.length },
  { id: 'tester', label: 'Release Tester' },
]);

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
    if (!testProfileId.value && p[0]) testProfileId.value = String(p[0].id);
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load quality settings.';
  } finally {
    loading.value = false;
  }
}

function openCreateProfile(): void {
  profileEditId.value = null;
  profileForm.name = '';
  profileForm.media_type = 'any';
  profileForm.mode = 'advanced';
  profileForm.cutoff_quality = 'Bluray-1080p';
  profileForm.upgrade_allowed = true;
  profileForm.min_format_score = 0;
  profileForm.cutoff_format_score = 10000;
  profileModalOpen.value = true;
}

function openEditProfile(p: QualityProfileResponse): void {
  profileEditId.value = String(p.id);
  profileForm.name = p.name;
  profileForm.media_type = p.media_type;
  profileForm.mode = p.mode;
  profileForm.cutoff_quality = p.cutoff_quality;
  profileForm.upgrade_allowed = p.upgrade_allowed;
  profileForm.min_format_score = p.min_format_score;
  profileForm.cutoff_format_score = p.cutoff_format_score;
  profileModalOpen.value = true;
}

async function saveProfile(): Promise<void> {
  if (!profileForm.name.trim()) return;
  savingProfile.value = true;
  error.value = '';
  const body = {
    name: profileForm.name.trim(),
    media_type: profileForm.media_type,
    mode: profileForm.mode,
    cutoff_quality: profileForm.cutoff_quality.trim() || 'Bluray-1080p',
    upgrade_allowed: profileForm.upgrade_allowed,
    min_format_score: profileForm.min_format_score,
    cutoff_format_score: profileForm.cutoff_format_score,
  };
  try {
    if (profileEditId.value) await updateQualityProfile(profileEditId.value, body);
    else await createQualityProfile(body);
    profileModalOpen.value = false;
    await loadAll();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save quality profile.';
  } finally {
    savingProfile.value = false;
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
    await loadAll();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save custom format.';
  } finally {
    savingCf.value = false;
  }
}

async function applyPreset(preset: string): Promise<void> {
  error.value = '';
  feedback.value = '';
  try {
    definitions.value = await applyQualitySizePreset({ preset });
    feedback.value = `Applied "${preset}" size preset.`;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to apply preset.';
  }
}

async function saveSync(): Promise<void> {
  if (!syncForm.name.trim() || !syncForm.repo_url.trim()) return;
  savingSync.value = true;
  error.value = '';
  try {
    await createSyncSource({
      name: syncForm.name.trim(),
      kind: syncForm.kind,
      media_type: syncForm.media_type,
      repo_url: syncForm.repo_url.trim(),
      branch: syncForm.branch.trim() || 'master',
      enabled: syncForm.enabled,
    });
    syncModalOpen.value = false;
    await loadAll();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to create sync source.';
  } finally {
    savingSync.value = false;
  }
}

async function triggerSync(id: string): Promise<void> {
  try {
    const res = await runSyncSource(id);
    feedback.value = `Profile sync queued (job #${res.job_id}).`;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to start sync.';
  }
}

async function runTester(): Promise<void> {
  if (!testTitle.value.trim() || !testProfileId.value) return;
  testing.value = true;
  error.value = '';
  try {
    testResult.value = await evaluateRelease({
      quality_profile_id: testProfileId.value,
      release_title: testTitle.value.trim(),
    });
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Release evaluation failed.';
  } finally {
    testing.value = false;
  }
}

async function confirmDelete(): Promise<void> {
  if (!deleteTarget.value) return;
  deleting.value = true;
  try {
    const { kind, id } = deleteTarget.value;
    if (kind === 'profile') await deleteQualityProfile(id);
    else if (kind === 'format') await deleteCustomFormat(id);
    else await deleteSyncSource(id);
    deleteTarget.value = null;
    await loadAll();
  } finally {
    deleting.value = false;
  }
}

onMounted(() => void loadAll());
</script>

<template>
  <div class="space-y-4 max-w-5xl min-w-0">
    <p class="text-sm text-muted">
      Configure quality profiles, custom formats, size limits, TRaSH Guides sync sources, and test release scoring.
    </p>

    <PageTabs v-model="activeTab" :tabs="tabs" aria-label="Quality sections" />

    <div
      v-if="feedback"
      class="flex items-center gap-2 border border-ok/40 bg-ok-soft text-ok px-3.5 py-2 rounded-ui text-xs font-mono"
      role="status"
    >
      <CheckCircle2 class="h-4 w-4 shrink-0" />
      <span>{{ feedback }}</span>
    </div>
    <p v-if="error" class="alert alert-err" role="alert">{{ error }}</p>

    <div v-if="loading" class="py-12 text-center text-xs font-mono text-muted">Loading quality settings…</div>

    <!-- Tab 1: Profiles -->
    <section v-else-if="activeTab === 'profiles'" class="space-y-3">
      <div class="flex justify-end">
        <button type="button" class="btn btn-primary" @click="openCreateProfile">
          <Plus class="h-3.5 w-3.5" />
          <span>Add Profile</span>
        </button>
      </div>

      <div class="divide-y divide-border border border-border rounded-ui bg-card">
        <div
          v-for="p in profiles"
          :key="String(p.id)"
          class="p-3.5 flex flex-col sm:flex-row sm:items-center justify-between gap-2"
        >
          <div class="min-w-0 space-y-0.5">
            <div class="flex items-center gap-2">
              <span class="text-sm font-semibold text-fg truncate">{{ p.name }}</span>
              <span class="px-1.5 py-0.5 font-mono text-[10px] uppercase border border-border bg-obi text-muted rounded-chip">
                {{ p.mode }}
              </span>
              <span class="px-1.5 py-0.5 font-mono text-[10px] uppercase border border-border bg-bg text-muted rounded-chip">
                {{ p.media_type }}
              </span>
            </div>
            <div class="font-mono text-xs text-muted tabular-nums">
              Cutoff: {{ p.cutoff_quality }} · CF {{ p.min_format_score }} → {{ p.cutoff_format_score }} ·
              {{ p.upgrade_allowed ? 'Upgrades On' : 'No Upgrades' }}
            </div>
          </div>
          <div class="flex items-center gap-1.5 shrink-0">
            <button type="button" class="btn btn-sm" @click="openEditProfile(p)">
              <Pencil class="h-3.5 w-3.5" />
              <span>Edit</span>
            </button>
            <button
              type="button"
              class="btn btn-sm text-err"
              @click="deleteTarget = { kind: 'profile', id: String(p.id), label: p.name }"
            >
              <Trash2 class="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      </div>
    </section>

    <!-- Tab 2: Custom Formats -->
    <section v-else-if="activeTab === 'formats'" class="space-y-3">
      <div class="flex justify-end">
        <button type="button" class="btn btn-primary" @click="openCreateCf">
          <Plus class="h-3.5 w-3.5" />
          <span>Add Custom Format</span>
        </button>
      </div>
      <div class="divide-y divide-border border border-border rounded-ui bg-card">
        <div v-if="formats.length === 0" class="py-10 text-center text-xs font-mono text-muted">
          No custom formats configured.
        </div>
        <div
          v-for="cf in formats"
          :key="String(cf.id)"
          class="p-3.5 flex items-center justify-between gap-2"
        >
          <div class="min-w-0">
            <div class="text-sm font-semibold text-fg truncate">{{ cf.name }}</div>
            <div class="font-mono text-xs text-muted">
              {{ cf.conditions.length }} condition(s)
              <span v-if="cf.description"> · {{ cf.description }}</span>
            </div>
          </div>
          <div class="flex items-center gap-1.5 shrink-0">
            <button type="button" class="btn btn-sm" @click="openEditCf(cf)">
              <Pencil class="h-3.5 w-3.5" />
            </button>
            <button
              type="button"
              class="btn btn-sm text-err"
              @click="deleteTarget = { kind: 'format', id: String(cf.id), label: cf.name }"
            >
              <Trash2 class="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      </div>
    </section>

    <!-- Tab 3: Size Definitions -->
    <section v-else-if="activeTab === 'definitions'" class="space-y-3">
      <div class="flex flex-wrap items-center gap-1.5">
        <span class="micro-label mr-1">APPLY PRESET</span>
        <button
          v-for="preset in ['trash', 'compact', 'balanced', 'remux', 'unlimited']"
          :key="preset"
          type="button"
          class="btn btn-sm font-mono uppercase"
          @click="applyPreset(preset)"
        >
          {{ preset }}
        </button>
      </div>

      <div class="border border-border rounded-ui bg-card divide-y divide-border">
        <div
          v-for="d in definitions"
          :key="String(d.id)"
          class="px-3.5 py-2 flex flex-wrap items-center justify-between gap-2 text-xs font-mono tabular-nums"
        >
          <span class="text-fg font-medium">{{ d.title || d.quality_name }}</span>
          <span class="text-muted">
            Min {{ d.min_mb_per_min }} · Pref {{ d.preferred_mb_per_min ?? '—' }} · Max {{ d.max_mb_per_min ?? '∞' }} MB/min
          </span>
        </div>
      </div>
    </section>

    <!-- Tab 4: Sync Sources -->
    <section v-else-if="activeTab === 'sync'" class="space-y-3">
      <div class="flex justify-end">
        <button type="button" class="btn btn-primary" @click="syncModalOpen = true">
          <Plus class="h-3.5 w-3.5" />
          <span>Add Sync Source</span>
        </button>
      </div>
      <div class="divide-y divide-border border border-border rounded-ui bg-card">
        <div v-if="syncSources.length === 0" class="py-10 text-center text-xs font-mono text-muted">
          No remote TRaSH / Profilarr sync sources configured.
        </div>
        <div
          v-for="src in syncSources"
          :key="String(src.id)"
          class="p-3.5 flex flex-col sm:flex-row sm:items-center justify-between gap-2"
        >
          <div class="min-w-0 space-y-0.5">
            <div class="text-sm font-semibold text-fg">{{ src.name }}</div>
            <div class="font-mono text-xs text-muted break-all">{{ src.repo_url }} ({{ src.branch }})</div>
            <div class="font-mono text-[11px] text-subtle">
              Last synced: {{ formatRelative(src.last_synced_at) }}
              <span v-if="src.last_error" class="text-err"> · {{ src.last_error }}</span>
            </div>
          </div>
          <div class="flex items-center gap-1.5 shrink-0">
            <button type="button" class="btn btn-sm" @click="triggerSync(String(src.id))">
              <Play class="h-3.5 w-3.5" />
              <span>Sync Now</span>
            </button>
            <button
              type="button"
              class="btn btn-sm text-err"
              @click="deleteTarget = { kind: 'sync', id: String(src.id), label: src.name }"
            >
              <Trash2 class="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      </div>
    </section>

    <!-- Tab 5: Release Tester -->
    <section v-else class="border border-border bg-card rounded-ui p-4 space-y-4">
      <form class="space-y-3" @submit.prevent="runTester">
        <div class="grid grid-cols-1 sm:grid-cols-3 gap-3">
          <label class="block space-y-1 sm:col-span-2">
            <span class="micro-label">Release Title</span>
            <input
              v-model="testTitle"
              type="text"
              class="field font-mono text-base sm:text-sm"
              placeholder="Dune.2021.2160p.UHD.BluRay.REMUX.DV.TrueHD.Atmos-FraMeSToR"
            />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Quality Profile</span>
            <select v-model="testProfileId" class="field text-base sm:text-sm">
              <option v-for="p in profiles" :key="String(p.id)" :value="String(p.id)">{{ p.name }}</option>
            </select>
          </label>
        </div>
        <button type="submit" class="btn btn-primary" :disabled="testing">
          <Loader2 v-if="testing" class="h-3.5 w-3.5 animate-spin" />
          <FlaskConical v-else class="h-3.5 w-3.5" />
          <span>Evaluate Release</span>
        </button>
      </form>

      <div v-if="testResult" class="border border-border bg-bg rounded-ui p-3.5 space-y-2 font-mono text-xs">
        <div class="flex flex-wrap items-center gap-2">
          <span
            class="px-2 py-0.5 rounded-chip font-semibold"
            :class="testResult.accepted ? 'bg-ok-soft text-ok' : 'bg-err-soft text-err'"
          >
            {{ testResult.accepted ? 'ACCEPTED' : 'REJECTED' }}
          </span>
          <span>Quality: <strong>{{ testResult.quality }}</strong></span>
          <span>CF Score: <strong>{{ testResult.custom_format_score }}</strong></span>
        </div>
        <div v-if="testResult.matched_formats.length" class="flex flex-wrap gap-1.5">
          <span
            v-for="mf in testResult.matched_formats"
            :key="mf.id"
            class="px-1.5 py-0.5 border border-border bg-chip rounded-chip"
          >
            {{ mf.name }} ({{ mf.score >= 0 ? `+${mf.score}` : mf.score }})
          </span>
        </div>
      </div>
    </section>

    <!-- Modals -->
    <ArchitecturalModal
      :open="profileModalOpen"
      :title="profileEditId ? 'Edit Quality Profile' : 'Add Quality Profile'"
      size="md"
      :busy="savingProfile"
      @close="profileModalOpen = false"
    >
      <form class="space-y-3" @submit.prevent="saveProfile">
        <label class="block space-y-1">
          <span class="micro-label">Name</span>
          <input v-model="profileForm.name" type="text" class="field text-base sm:text-sm" required />
        </label>
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Media Type</span>
            <select v-model="profileForm.media_type" class="field text-base sm:text-sm">
              <option value="any">Any</option>
              <option value="movie">Movies</option>
              <option value="series">TV Series</option>
              <option value="anime">Anime</option>
            </select>
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Scoring Mode</span>
            <select v-model="profileForm.mode" class="field text-base sm:text-sm">
              <option value="advanced">Advanced (TRaSH / CF)</option>
              <option value="simple">Simple Lifecycle</option>
            </select>
          </label>
        </div>
        <label class="block space-y-1">
          <span class="micro-label">Cutoff Quality</span>
          <input v-model="profileForm.cutoff_quality" type="text" class="field font-mono text-base sm:text-sm" />
        </label>
        <div class="grid grid-cols-2 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Min CF Score</span>
            <input v-model.number="profileForm.min_format_score" type="number" class="field font-mono text-base sm:text-sm" />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Cutoff CF Score</span>
            <input v-model.number="profileForm.cutoff_format_score" type="number" class="field font-mono text-base sm:text-sm" />
          </label>
        </div>
        <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
          <input v-model="profileForm.upgrade_allowed" type="checkbox" class="accent-[var(--accent)]" />
          <span>Allow Quality &amp; CF Upgrades</span>
        </label>
      </form>
      <template #footer>
        <button type="button" class="btn" @click="profileModalOpen = false">Cancel</button>
        <button type="button" class="btn btn-primary" :disabled="savingProfile" @click="saveProfile">Save</button>
      </template>
    </ArchitecturalModal>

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
              <option value="resolution">Resolution</option>
              <option value="hdr">HDR Format</option>
              <option value="audio_codec">Audio Codec</option>
              <option value="video_codec">Video Codec</option>
            </select>
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Pattern</span>
            <input v-model="cfForm.pattern" type="text" class="field font-mono text-base sm:text-sm" placeholder="e.g. DV|DoVi" />
          </label>
        </div>
      </form>
      <template #footer>
        <button type="button" class="btn" @click="cfModalOpen = false">Cancel</button>
        <button type="button" class="btn btn-primary" :disabled="savingCf" @click="saveCf">Save</button>
      </template>
    </ArchitecturalModal>

    <ArchitecturalModal
      :open="syncModalOpen"
      title="Add Profile Sync Source"
      size="md"
      :busy="savingSync"
      @close="syncModalOpen = false"
    >
      <form class="space-y-3" @submit.prevent="saveSync">
        <label class="block space-y-1">
          <span class="micro-label">Name</span>
          <input v-model="syncForm.name" type="text" class="field text-base sm:text-sm" required />
        </label>
        <label class="block space-y-1">
          <span class="micro-label">Repository URL</span>
          <input v-model="syncForm.repo_url" type="url" class="field font-mono text-base sm:text-sm" required />
        </label>
        <div class="grid grid-cols-2 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Kind</span>
            <select v-model="syncForm.kind" class="field text-base sm:text-sm">
              <option value="trash_guides">TRaSH Guides</option>
              <option value="profilarr">Profilarr</option>
            </select>
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Branch</span>
            <input v-model="syncForm.branch" type="text" class="field font-mono text-base sm:text-sm" />
          </label>
        </div>
      </form>
      <template #footer>
        <button type="button" class="btn" @click="syncModalOpen = false">Cancel</button>
        <button type="button" class="btn btn-primary" :disabled="savingSync" @click="saveSync">Save</button>
      </template>
    </ArchitecturalModal>

    <ConfirmModal
      :open="Boolean(deleteTarget)"
      title="Confirm Deletion"
      :message="deleteTarget ? `Delete '${deleteTarget.label}'?` : null"
      confirm-label="Delete"
      danger
      :busy="deleting"
      @close="deleteTarget = null"
      @confirm="confirmDelete"
    />
  </div>
</template>
