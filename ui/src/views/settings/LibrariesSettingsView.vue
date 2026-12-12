<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue';
import { useRouter } from 'vue-router';
import {
  ExternalLink,
  Folder,
  Loader2,
  Pencil,
  Plus,
  Power,
  RefreshCw,
  Tag,
  Trash2,
  X,
} from 'lucide-vue-next';
import ConfirmModal from '@/components/common/ConfirmModal.vue';
import ArchitecturalModal from '@/components/primitives/ArchitecturalModal.vue';
import PageTabs from '@/components/primitives/PageTabs.vue';
import LibraryFormModal from '@/components/settings/LibraryFormModal.vue';
import {
  createVirtualLibrary,
  deleteLibrary,
  deleteVirtualLibrary,
  listLibraries,
  listVirtualLibraries,
  scanAllLibraries,
  scanLibrary,
  updateVirtualLibrary,
  type LibraryResponse,
  type VirtualLibraryResponse,
  type VirtualMediaType,
} from '@/api/libraries';
import { listGenres, type GenreResponse } from '@/api/media';
import { listQualityProfiles, type QualityProfileResponse } from '@/api/quality';
import { cancelJob } from '@/api/system';
import { createTag, deleteTag, listTags, type TagResponse } from '@/api/tags';
import { useSseEvent } from '@/composables/useSseEvent';
import { ApiClientError } from '@/lib/api';
import { qualityProfileOptionLabel } from '@/lib/quality';
import { isScanJobKind, useJobsStore, type TrackedJob } from '@/stores/jobs';
import { useShellStore } from '@/stores/shell';

const router = useRouter();
const shell = useShellStore();
const jobsStore = useJobsStore();
const cancellingJobId = ref<string | null>(null);
const scanningAll = ref(false);
const activeTab = ref<'libraries' | 'virtual' | 'tags'>('libraries');
const loading = ref(true);
const error = ref('');
const feedback = ref('');

const libraries = ref<LibraryResponse[]>([]);
const virtualLibraries = ref<VirtualLibraryResponse[]>([]);
const profiles = ref<QualityProfileResponse[]>([]);
const tags = ref<TagResponse[]>([]);
const genres = ref<GenreResponse[]>([]);

// Shared Library modal
const libModalOpen = ref(false);
const libEditing = ref<LibraryResponse | null>(null);

// Virtual library modal
const RESOLUTION_CHIPS = ['2160p', '1080p', '720p', '480p'] as const;
const HDR_CHIPS = ['DV', 'DV HDR10', 'HDR10+', 'HDR10', 'HLG', 'SDR'] as const;

const vlibModalOpen = ref(false);
const vlibEditingId = ref<string | null>(null);
const savingVlib = ref(false);
const togglingVlibId = ref<string | null>(null);

const vlibForm = reactive({
  name: '',
  media_type: 'any' as VirtualMediaType,
  enabled: true,
  library_ids: [] as number[],
  quality_profile_ids: [] as number[],
  tag_ids: [] as number[],
  genre_ids: [] as number[],
  resolutions: [] as string[],
  custom_resolutions: '',
  hdr_formats: [] as string[],
  custom_hdr_formats: '',
  status: '',
  monitored: 'any' as 'any' | 'true' | 'false',
  has_file: 'any' as 'any' | 'true' | 'false',
  cutoff_met: 'any' as 'any' | 'true' | 'false',
  year_min: '',
  year_max: '',
  search: '',
});

// Tags
const newTagName = ref('');
const savingTag = ref(false);

// Delete confirmation
const deleteTarget = ref<{ kind: 'library' | 'vlib' | 'tag'; id: string; label: string } | null>(null);
const deleting = ref(false);

const tabs = computed(() => [
  { id: 'libraries', label: 'Libraries & Roots', count: libraries.value.length },
  { id: 'virtual', label: 'Virtual Libraries', count: virtualLibraries.value.length },
  { id: 'tags', label: 'Tags', count: tags.value.length },
]);

async function loadAll(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    const [libs, vlibs, profs, tgs, gnrs] = await Promise.all([
      listLibraries(),
      listVirtualLibraries(),
      listQualityProfiles(),
      listTags(),
      listGenres().catch(() => [] as GenreResponse[]),
    ]);
    libraries.value = libs;
    virtualLibraries.value = vlibs;
    profiles.value = profs;
    tags.value = tgs;
    genres.value = gnrs;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load libraries.';
  } finally {
    loading.value = false;
  }
}

function openCreateLibrary(): void {
  libEditing.value = null;
  libModalOpen.value = true;
}

function openEditLibrary(lib: LibraryResponse): void {
  libEditing.value = lib;
  libModalOpen.value = true;
}

async function onLibrarySaved(): Promise<void> {
  await Promise.all([loadAll(), shell.refreshLibraries()]);
  if (libEditing.value) {
    const refreshed = libraries.value.find((l) => String(l.id) === String(libEditing.value?.id));
    if (refreshed) libEditing.value = refreshed;
  }
}

function profileName(profileId: number | string | null | undefined): string {
  if (profileId == null) return 'None';
  return profiles.value.find((p) => String(p.id) === String(profileId))?.name ?? `Profile #${profileId}`;
}

function scanProfileLabel(lib: LibraryResponse): string {
  if (lib.scan_quality_profile_mode === 'none') return 'Scan: Keep Existing';
  if (lib.scan_quality_profile_mode === 'best_match') return 'Scan: Best Match (Simple)';
  if (lib.scan_quality_profile_mode === 'explicit' && lib.scan_quality_profile_id != null) {
    return `Scan: ${profileName(lib.scan_quality_profile_id)}`;
  }
  return 'Scan: Library Default';
}

async function handleScan(lib: LibraryResponse): Promise<void> {
  error.value = '';
  try {
    const res = await scanLibrary(String(lib.id));
    jobsStore.track(String(res.job_id), 'library_scan', String(lib.id));
    feedback.value = `Queued scan for "${lib.name}" (job #${res.job_id}).`;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to queue scan.';
  }
}

async function handleScanAll(): Promise<void> {
  scanningAll.value = true;
  error.value = '';
  try {
    const res = await scanAllLibraries();
    jobsStore.track(String(res.job_id), 'library_scan_all', null);
    feedback.value = `Queued scan for all enabled libraries (job #${res.job_id}).`;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to queue scan.';
  } finally {
    scanningAll.value = false;
  }
}

async function handleCancelScan(jobId: string): Promise<void> {
  cancellingJobId.value = jobId;
  try {
    await cancelJob(jobId);
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to cancel scan.';
  } finally {
    cancellingJobId.value = null;
  }
}

function scanJobLabel(job: TrackedJob): string {
  if (job.message) return job.message;
  if (job.libraryId) {
    const lib = libraries.value.find((l) => String(l.id) === String(job.libraryId));
    if (lib) return `Scanning "${lib.name}"…`;
  }
  return job.kind === 'library_scan_all' ? 'Scanning all libraries…' : 'Scanning library…';
}

function scanJobPercent(job: TrackedJob): number {
  if (!job.total || job.total <= 0) return 0;
  return Math.min(100, Math.max(0, Math.round((job.current / job.total) * 100)));
}

useSseEvent('job.completed', (ev) => {
  if (isScanJobKind(ev.kind)) {
    feedback.value = `Library scan finished (job #${ev.job_id}).`;
    void loadAll();
  }
});

useSseEvent('job.failed', (ev) => {
  if (isScanJobKind(ev.kind)) {
    error.value = ev.error || `Library scan failed (job #${ev.job_id}).`;
  }
});

function toggleNum(list: number[], id: number): void {
  const idx = list.indexOf(id);
  if (idx >= 0) list.splice(idx, 1);
  else list.push(id);
}

function toggleStr(list: string[], val: string): void {
  const idx = list.indexOf(val);
  if (idx >= 0) list.splice(idx, 1);
  else list.push(val);
}

function triToBool(v: 'any' | 'true' | 'false'): boolean | null {
  return v === 'true' ? true : v === 'false' ? false : null;
}

function boolToTri(v: boolean | null | undefined): 'any' | 'true' | 'false' {
  return v === true ? 'true' : v === false ? 'false' : 'any';
}

function openCreateVlib(): void {
  vlibEditingId.value = null;
  vlibForm.name = '';
  vlibForm.media_type = 'any';
  vlibForm.enabled = true;
  vlibForm.library_ids = [];
  vlibForm.quality_profile_ids = [];
  vlibForm.tag_ids = [];
  vlibForm.genre_ids = [];
  vlibForm.resolutions = [];
  vlibForm.custom_resolutions = '';
  vlibForm.hdr_formats = [];
  vlibForm.custom_hdr_formats = '';
  vlibForm.status = '';
  vlibForm.monitored = 'any';
  vlibForm.has_file = 'any';
  vlibForm.cutoff_met = 'any';
  vlibForm.year_min = '';
  vlibForm.year_max = '';
  vlibForm.search = '';
  vlibModalOpen.value = true;
}

function openEditVlib(v: VirtualLibraryResponse): void {
  vlibEditingId.value = String(v.id);
  vlibForm.name = v.name;
  vlibForm.media_type = v.media_type;
  vlibForm.enabled = v.enabled;
  const r = v.rules ?? {};
  vlibForm.library_ids = (r.library_ids ?? []).map(Number);
  vlibForm.quality_profile_ids = (r.quality_profile_ids ?? []).map(Number);
  vlibForm.tag_ids = (r.tag_ids ?? []).map(Number);
  vlibForm.genre_ids = (r.genre_ids ?? []).map(Number);

  const knownRes = new Set<string>(RESOLUTION_CHIPS);
  const resAll = r.resolutions ?? [];
  vlibForm.resolutions = resAll.filter((x) => knownRes.has(x));
  vlibForm.custom_resolutions = resAll.filter((x) => !knownRes.has(x)).join(', ');

  const knownHdr = new Set<string>(HDR_CHIPS);
  const hdrAll = r.hdr_formats ?? [];
  vlibForm.hdr_formats = hdrAll.filter((x) => knownHdr.has(x));
  vlibForm.custom_hdr_formats = hdrAll.filter((x) => !knownHdr.has(x)).join(', ');

  vlibForm.status = r.status ?? '';
  vlibForm.monitored = boolToTri(r.monitored);
  vlibForm.has_file = boolToTri(r.has_file);
  vlibForm.cutoff_met = boolToTri(r.cutoff_met);
  vlibForm.year_min = r.year_min != null ? String(r.year_min) : '';
  vlibForm.year_max = r.year_max != null ? String(r.year_max) : '';
  vlibForm.search = r.search ?? '';
  vlibModalOpen.value = true;
}

function summarizeVlibRules(v: VirtualLibraryResponse): string[] {
  const out: string[] = [];
  const r = v.rules ?? {};
  if (r.library_ids?.length) {
    const names = r.library_ids
      .map((id) => libraries.value.find((l) => Number(l.id) === Number(id))?.name ?? `#${id}`);
    out.push(`Libraries: ${names.join(', ')}`);
  }
  if (r.resolutions?.length) out.push(`Res: ${r.resolutions.join(', ')}`);
  if (r.hdr_formats?.length) out.push(`HDR: ${r.hdr_formats.join(', ')}`);
  if (r.quality_profile_ids?.length) {
    const names = r.quality_profile_ids
      .map((id) => profiles.value.find((p) => Number(p.id) === Number(id))?.name ?? `#${id}`);
    out.push(`Profile: ${names.join(', ')}`);
  }
  if (r.tag_ids?.length) {
    const names = r.tag_ids
      .map((id) => tags.value.find((t) => Number(t.id) === Number(id))?.name ?? `#${id}`);
    out.push(`Tags: ${names.join(', ')}`);
  }
  if (r.genre_ids?.length) {
    const names = r.genre_ids
      .map((id) => genres.value.find((g) => Number(g.id) === Number(id))?.name ?? `#${id}`);
    out.push(`Genres: ${names.join(', ')}`);
  }
  if (r.status) out.push(`Status: ${r.status}`);
  if (r.monitored === true) out.push('Monitored');
  else if (r.monitored === false) out.push('Unmonitored');
  if (r.has_file === true) out.push('Has File');
  else if (r.has_file === false) out.push('Missing File');
  if (r.cutoff_met === true) out.push('Cutoff Met');
  else if (r.cutoff_met === false) out.push('Below Cutoff');
  if (r.year_min != null || r.year_max != null) {
    out.push(`Year: ${r.year_min ?? '…'}–${r.year_max ?? '…'}`);
  }
  if (r.search) out.push(`"${r.search}"`);
  return out;
}

async function toggleVlibEnabled(v: VirtualLibraryResponse): Promise<void> {
  togglingVlibId.value = String(v.id);
  error.value = '';
  try {
    await updateVirtualLibrary(String(v.id), {
      name: v.name,
      media_type: v.media_type,
      enabled: !v.enabled,
      rules: v.rules,
    });
    await Promise.all([loadAll(), shell.refreshLibraries()]);
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to toggle virtual library.';
  } finally {
    togglingVlibId.value = null;
  }
}

async function saveVlib(): Promise<void> {
  if (!vlibForm.name.trim()) return;
  savingVlib.value = true;
  error.value = '';
  const split = (s: string) => s.split(',').map((x) => x.trim()).filter(Boolean);
  const parseYear = (s: string) => {
    const n = Number.parseInt(s.trim(), 10);
    return Number.isFinite(n) && n > 1800 ? n : null;
  };
  const body = {
    name: vlibForm.name.trim(),
    media_type: vlibForm.media_type,
    enabled: vlibForm.enabled,
    rules: {
      library_ids: [...vlibForm.library_ids],
      quality_profile_ids: [...vlibForm.quality_profile_ids],
      tag_ids: [...vlibForm.tag_ids],
      genre_ids: [...vlibForm.genre_ids],
      resolutions: Array.from(new Set([...vlibForm.resolutions, ...split(vlibForm.custom_resolutions)])),
      hdr_formats: Array.from(new Set([...vlibForm.hdr_formats, ...split(vlibForm.custom_hdr_formats)])),
      status: vlibForm.status.trim() || null,
      monitored: triToBool(vlibForm.monitored),
      has_file: triToBool(vlibForm.has_file),
      cutoff_met: triToBool(vlibForm.cutoff_met),
      year_min: parseYear(vlibForm.year_min),
      year_max: parseYear(vlibForm.year_max),
      search: vlibForm.search.trim() || null,
    },
  };
  try {
    if (vlibEditingId.value) await updateVirtualLibrary(vlibEditingId.value, body);
    else await createVirtualLibrary(body);
    vlibModalOpen.value = false;
    feedback.value = `Saved virtual library "${body.name}".`;
    await Promise.all([loadAll(), shell.refreshLibraries()]);
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save virtual library.';
  } finally {
    savingVlib.value = false;
  }
}

async function handleCreateTag(): Promise<void> {
  const name = newTagName.value.trim();
  if (!name) return;
  savingTag.value = true;
  error.value = '';
  try {
    await createTag({ name });
    newTagName.value = '';
    await loadAll();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to create tag.';
  } finally {
    savingTag.value = false;
  }
}

async function confirmDelete(): Promise<void> {
  if (!deleteTarget.value) return;
  deleting.value = true;
  error.value = '';
  try {
    const { kind, id } = deleteTarget.value;
    if (kind === 'library') await deleteLibrary(id);
    else if (kind === 'vlib') await deleteVirtualLibrary(id);
    else if (kind === 'tag') await deleteTag(id);
    deleteTarget.value = null;
    await Promise.all([loadAll(), shell.refreshLibraries()]);
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Delete failed.';
  } finally {
    deleting.value = false;
  }
}

onMounted(() => {
  jobsStore.wire();
  void jobsStore.hydrateRunning();
  void loadAll();
});
</script>

<template>
  <div class="space-y-4 max-w-5xl min-w-0">
    <p class="text-sm text-muted">
      Manage media libraries, root storage folders, smart virtual libraries, and organizational tags.
    </p>

    <PageTabs v-model="activeTab" :tabs="tabs" aria-label="Libraries sections" />

    <p v-if="feedback" class="alert alert-ok font-mono text-xs" role="status">{{ feedback }}</p>
    <p v-if="error" class="alert alert-err" role="alert">{{ error }}</p>

    <!-- Live Active Scan Progress Banner -->
    <div
      v-if="jobsStore.activeScans.length > 0"
      class="space-y-2.5 border border-accent/40 bg-card rounded-ui px-4 py-3"
      role="status"
      aria-live="polite"
    >
      <div
        v-for="job in jobsStore.activeScans"
        :key="job.jobId"
        class="space-y-1.5"
      >
        <div class="flex flex-wrap items-center justify-between gap-2 text-xs">
          <div class="flex items-center gap-2 min-w-0 flex-1 font-medium text-fg">
            <Loader2 class="h-3.5 w-3.5 animate-spin text-accent shrink-0" />
            <span class="truncate">{{ scanJobLabel(job) }}</span>
          </div>
          <div class="flex items-center gap-2 shrink-0">
            <span class="font-mono tabular-nums text-muted">
              <template v-if="job.total > 0">
                {{ job.current }} / {{ job.total }} ({{ scanJobPercent(job) }}%)
              </template>
              <template v-else>
                Starting…
              </template>
            </span>
            <button
              type="button"
              class="btn btn-sm"
              :disabled="cancellingJobId === job.jobId"
              title="Cancel scan"
              @click="handleCancelScan(job.jobId)"
            >
              <X class="h-3 w-3" />
              <span>Cancel</span>
            </button>
          </div>
        </div>
        <div class="h-1.5 w-full bg-obi rounded-full overflow-hidden">
          <div
            class="h-full bg-accent transition-all duration-300"
            :class="{ 'animate-pulse w-1/3': job.total <= 0 }"
            :style="job.total > 0 ? { width: `${scanJobPercent(job)}%` } : undefined"
          />
        </div>
      </div>
    </div>

    <!-- Physical Libraries -->
    <section v-if="activeTab === 'libraries'" class="space-y-4">
      <div class="flex flex-wrap justify-end gap-2">
        <button
          v-if="libraries.length > 0"
          type="button"
          class="btn"
          :disabled="scanningAll"
          @click="handleScanAll"
        >
          <RefreshCw class="h-3.5 w-3.5" :class="{ 'animate-spin': scanningAll }" />
          <span>Scan All</span>
        </button>
        <button type="button" class="btn btn-primary" @click="openCreateLibrary">
          <Plus class="h-3.5 w-3.5" />
          <span>Add Library</span>
        </button>
      </div>

      <div v-if="loading" class="py-10 text-center text-xs font-mono text-muted">Loading libraries…</div>
      <div
        v-else-if="libraries.length === 0"
        class="border border-dashed border-border rounded-ui py-10 text-center text-sm text-muted"
      >
        No libraries configured yet. Create a Movie, TV, or Anime library to get started.
      </div>

      <div v-else class="space-y-3">
        <article
          v-for="lib in libraries"
          :key="String(lib.id)"
          class="border border-border bg-card rounded-ui overflow-hidden"
        >
          <header class="flex flex-wrap items-center justify-between gap-2 bg-obi px-4 py-2.5 border-b border-border">
            <div class="flex items-center gap-2 min-w-0">
              <span class="text-sm font-semibold text-fg truncate">{{ lib.name }}</span>
              <span class="px-1.5 py-0.5 font-mono text-[10px] uppercase border border-border bg-card text-muted rounded-chip">
                {{ lib.media_type }}
              </span>
              <span v-if="!lib.enabled" class="px-1.5 py-0.5 font-mono text-[10px] uppercase bg-warn-soft text-warn rounded-chip">
                Disabled
              </span>
            </div>

            <div class="flex items-center gap-1.5 shrink-0">
              <button
                type="button"
                class="btn btn-sm"
                :disabled="Boolean(jobsStore.activeScanForLibrary(String(lib.id)))"
                @click="handleScan(lib)"
              >
                <RefreshCw
                  class="h-3.5 w-3.5"
                  :class="{ 'animate-spin': Boolean(jobsStore.activeScanForLibrary(String(lib.id))) }"
                />
                <span>{{ jobsStore.activeScanForLibrary(String(lib.id)) ? 'Scanning…' : 'Scan' }}</span>
              </button>
              <button type="button" class="btn btn-sm" @click="openEditLibrary(lib)">
                <Pencil class="h-3.5 w-3.5" />
                <span>Edit</span>
              </button>
              <button
                type="button"
                class="btn btn-sm text-err"
                @click="deleteTarget = { kind: 'library', id: String(lib.id), label: lib.name }"
              >
                <Trash2 class="h-3.5 w-3.5" />
              </button>
            </div>
          </header>

          <div class="p-4 space-y-3">
            <!-- Read-only library summary details -->
            <div class="flex flex-wrap gap-1.5 text-[11px] font-mono">
              <span class="px-2 py-0.5 border border-border bg-bg text-fg rounded-chip">
                Profile: {{ profileName(lib.default_quality_profile_id) }}
              </span>
              <span class="px-2 py-0.5 border border-border bg-bg text-muted rounded-chip">
                {{ scanProfileLabel(lib) }}
              </span>
              <span class="px-2 py-0.5 border border-border bg-bg text-muted rounded-chip">
                {{ lib.monitor_on_scan ? 'Monitor on scan' : 'Unmonitored on scan' }}
              </span>
              <span v-if="lib.media_type === 'movie'" class="px-2 py-0.5 border border-border bg-bg text-muted rounded-chip">
                Availability: {{ lib.default_minimum_availability.replace('_', ' ') }}
              </span>
              <span v-else class="px-2 py-0.5 border border-border bg-bg text-muted rounded-chip">
                Preset: {{ lib.default_monitor_preset.replace('_', ' ') }}
              </span>
            </div>

            <!-- Read-only root folders list (manage inside Edit modal) -->
            <div class="space-y-1.5">
              <div class="micro-label">ROOT FOLDERS ({{ lib.root_folders.length }})</div>
              <div v-if="lib.root_folders.length === 0" class="text-xs font-mono text-muted">
                No root folders configured. Click <strong>Edit</strong> to add storage folders.
              </div>
              <ul v-else class="divide-y divide-border border border-border rounded-ui bg-bg">
                <li
                  v-for="rf in lib.root_folders"
                  :key="String(rf.id)"
                  class="px-3 py-2 flex items-center justify-between gap-2 text-xs font-mono min-w-0"
                >
                  <span class="flex items-center gap-2 min-w-0">
                    <Folder class="h-3.5 w-3.5 text-muted shrink-0" />
                    <span class="text-fg break-all">{{ rf.path }}</span>
                  </span>
                  <span
                    v-if="rf.is_default"
                    class="px-1.5 py-0.5 text-[10px] uppercase border border-accent/40 bg-card text-accent rounded-chip shrink-0"
                  >
                    Default
                  </span>
                </li>
              </ul>
            </div>
          </div>
        </article>
      </div>
    </section>

    <!-- Virtual Libraries -->
    <section v-else-if="activeTab === 'virtual'" class="space-y-4">
      <div class="flex flex-wrap items-center justify-between gap-2">
        <p class="text-xs text-muted">
          Smart filtered views that appear in your sidebar (e.g. "4K HDR Movies", "Unmet Cutoffs", "Anime 1080p").
        </p>
        <button type="button" class="btn btn-primary" @click="openCreateVlib">
          <Plus class="h-3.5 w-3.5" />
          <span>Add Virtual Library</span>
        </button>
      </div>

      <div
        v-if="virtualLibraries.length === 0"
        class="border border-dashed border-border rounded-ui py-10 text-center text-sm text-muted"
      >
        No virtual libraries defined yet.
      </div>
      <div v-else class="divide-y divide-border border border-border rounded-ui bg-card">
        <div
          v-for="v in virtualLibraries"
          :key="String(v.id)"
          class="p-3.5 flex flex-col sm:flex-row sm:items-center justify-between gap-3"
        >
          <div class="min-w-0 space-y-1.5">
            <div class="flex flex-wrap items-center gap-2">
              <span class="text-sm font-semibold text-fg truncate">{{ v.name }}</span>
              <span class="chip uppercase">{{ v.media_type }}</span>
              <span v-if="!v.enabled" class="chip text-warn">DISABLED</span>
            </div>
            <div class="flex flex-wrap gap-1.5">
              <span v-for="rule in summarizeVlibRules(v)" :key="rule" class="chip text-muted">
                {{ rule }}
              </span>
              <span v-if="summarizeVlibRules(v).length === 0" class="text-xs text-muted">
                All items (no filters)
              </span>
            </div>
          </div>
          <div class="flex flex-wrap items-center gap-1.5 shrink-0">
            <button
              type="button"
              class="btn btn-sm"
              title="Open virtual library"
              @click="router.push(`/virtual-library/${v.id}`)"
            >
              <ExternalLink class="h-3.5 w-3.5" />
              <span>Open</span>
            </button>
            <button
              type="button"
              class="btn btn-sm"
              :disabled="togglingVlibId === String(v.id)"
              :aria-label="v.enabled ? 'Disable virtual library' : 'Enable virtual library'"
              :title="v.enabled ? 'Disable' : 'Enable'"
              @click="toggleVlibEnabled(v)"
            >
              <Power class="h-3.5 w-3.5" :class="v.enabled ? 'text-ok' : 'text-muted'" />
            </button>
            <button type="button" class="btn btn-sm" @click="openEditVlib(v)">
              <Pencil class="h-3.5 w-3.5" />
              <span>Edit</span>
            </button>
            <button
              type="button"
              class="btn btn-sm text-err"
              @click="deleteTarget = { kind: 'vlib', id: String(v.id), label: v.name }"
            >
              <Trash2 class="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      </div>
    </section>

    <!-- Tags -->
    <section v-else class="space-y-4">
      <form class="flex gap-2 max-w-md" @submit.prevent="handleCreateTag">
        <input
          v-model="newTagName"
          type="text"
          class="field text-base sm:text-sm flex-1"
          placeholder="New tag name (e.g. 4k, kid tv shows, anime-bd)"
        />
        <button type="submit" class="btn btn-primary" :disabled="savingTag">
          <Plus class="h-3.5 w-3.5" />
          <span>Add Tag</span>
        </button>
      </form>

      <div class="flex flex-wrap gap-2">
        <div
          v-for="tag in tags"
          :key="String(tag.id)"
          class="inline-flex items-center gap-2 px-3 py-1.5 border border-border bg-card rounded-ui font-mono text-xs"
        >
          <Tag class="h-3 w-3 text-accent" />
          <span class="text-fg">{{ tag.name }}</span>
          <span class="text-muted tabular-nums">({{ tag.total_usages }})</span>
          <button
            type="button"
            class="text-subtle hover:text-err cursor-pointer"
            aria-label="Delete tag"
            @click="deleteTarget = { kind: 'tag', id: String(tag.id), label: tag.name }"
          >
            <Trash2 class="h-3 w-3" />
          </button>
        </div>
      </div>
    </section>

    <LibraryFormModal
      :open="libModalOpen"
      :editing="libEditing"
      :profiles="profiles"
      @close="libModalOpen = false"
      @saved="onLibrarySaved"
    />

    <!-- Full-Featured Virtual Library Rule Builder Modal -->
    <ArchitecturalModal
      :open="vlibModalOpen"
      :title="vlibEditingId ? 'Edit Virtual Library' : 'Add Virtual Library'"
      size="lg"
      :busy="savingVlib"
      @close="vlibModalOpen = false"
    >
      <form class="space-y-4" @submit.prevent="saveVlib">
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Name</span>
            <input v-model="vlibForm.name" type="text" placeholder="e.g. 4K Dolby Vision" class="field text-base sm:text-sm" required />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Media Type</span>
            <select v-model="vlibForm.media_type" class="field text-base sm:text-sm">
              <option value="any">Any (Movies, TV &amp; Anime)</option>
              <option value="movie">Movies</option>
              <option value="series">TV Series</option>
              <option value="anime">Anime</option>
            </select>
          </label>
        </div>

        <!-- Source Libraries -->
        <div v-if="libraries.length" class="space-y-1.5">
          <span class="micro-label block">Source Libraries (empty = all)</span>
          <div class="flex flex-wrap gap-1.5">
            <button
              v-for="lib in libraries"
              :key="String(lib.id)"
              type="button"
              class="px-2.5 py-1 rounded-ui border text-xs cursor-pointer"
              :class="vlibForm.library_ids.includes(Number(lib.id)) ? 'border-accent bg-accent text-accent-fg font-semibold' : 'border-border bg-bg text-muted hover:text-fg'"
              @click="toggleNum(vlibForm.library_ids, Number(lib.id))"
            >
              {{ lib.name }}
            </button>
          </div>
        </div>

        <!-- Resolutions & HDR Chips -->
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <div class="space-y-1.5">
            <span class="micro-label block">Resolutions</span>
            <div class="flex flex-wrap gap-1.5">
              <button
                v-for="res in RESOLUTION_CHIPS"
                :key="res"
                type="button"
                class="px-2 py-1 rounded-ui border font-mono text-[11px] cursor-pointer"
                :class="vlibForm.resolutions.includes(res) ? 'border-accent bg-accent text-accent-fg font-semibold' : 'border-border bg-bg text-muted'"
                @click="toggleStr(vlibForm.resolutions, res)"
              >
                {{ res }}
              </button>
            </div>
            <input v-model="vlibForm.custom_resolutions" type="text" placeholder="Extra (comma-separated)" class="field font-mono text-base sm:text-xs" />
          </div>

          <div class="space-y-1.5">
            <span class="micro-label block">HDR Formats</span>
            <div class="flex flex-wrap gap-1.5">
              <button
                v-for="hdr in HDR_CHIPS"
                :key="hdr"
                type="button"
                class="px-2 py-1 rounded-ui border font-mono text-[11px] cursor-pointer"
                :class="vlibForm.hdr_formats.includes(hdr) ? 'border-accent bg-accent text-accent-fg font-semibold' : 'border-border bg-bg text-muted'"
                @click="toggleStr(vlibForm.hdr_formats, hdr)"
              >
                {{ hdr }}
              </button>
            </div>
            <input v-model="vlibForm.custom_hdr_formats" type="text" placeholder="Extra (comma-separated)" class="field font-mono text-base sm:text-xs" />
          </div>
        </div>

        <!-- Quality Profiles -->
        <div v-if="profiles.length" class="space-y-1.5">
          <span class="micro-label block">Quality Profiles</span>
          <div class="flex flex-wrap gap-1.5">
            <button
              v-for="p in profiles"
              :key="String(p.id)"
              type="button"
              class="px-2.5 py-1 rounded-ui border text-xs cursor-pointer"
              :class="vlibForm.quality_profile_ids.includes(Number(p.id)) ? 'border-accent bg-accent text-accent-fg font-semibold' : 'border-border bg-bg text-muted hover:text-fg'"
              @click="toggleNum(vlibForm.quality_profile_ids, Number(p.id))"
            >
              {{ qualityProfileOptionLabel(p) }}
            </button>
          </div>
        </div>

        <!-- Tags & Genres -->
        <div v-if="tags.length" class="space-y-1.5">
          <span class="micro-label block">Tags</span>
          <div class="flex flex-wrap gap-1.5">
            <button
              v-for="t in tags"
              :key="String(t.id)"
              type="button"
              class="px-2.5 py-1 rounded-ui border font-mono text-[11px] cursor-pointer"
              :class="vlibForm.tag_ids.includes(Number(t.id)) ? 'border-accent bg-accent text-accent-fg font-semibold' : 'border-border bg-bg text-muted hover:text-fg'"
              @click="toggleNum(vlibForm.tag_ids, Number(t.id))"
            >
              #{{ t.name }}
            </button>
          </div>
        </div>

        <div v-if="genres.length" class="space-y-1.5">
          <span class="micro-label block">Genres</span>
          <div class="flex flex-wrap gap-1.5 max-h-28 overflow-y-auto">
            <button
              v-for="g in genres"
              :key="String(g.id)"
              type="button"
              class="px-2 py-0.5 rounded-ui border text-xs cursor-pointer"
              :class="vlibForm.genre_ids.includes(Number(g.id)) ? 'border-accent bg-accent text-accent-fg font-semibold' : 'border-border bg-bg text-muted hover:text-fg'"
              @click="toggleNum(vlibForm.genre_ids, Number(g.id))"
            >
              {{ g.name }}
            </button>
          </div>
        </div>

        <!-- Lifecycle & Status Filters -->
        <div class="grid grid-cols-2 sm:grid-cols-4 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Status</span>
            <select v-model="vlibForm.status" class="field text-base sm:text-xs">
              <option value="">Any</option>
              <option value="released">Released</option>
              <option value="continuing">Continuing</option>
              <option value="ended">Ended</option>
              <option value="upcoming">Upcoming</option>
              <option value="in_production">In Production</option>
            </select>
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Monitored</span>
            <select v-model="vlibForm.monitored" class="field text-base sm:text-xs">
              <option value="any">Any</option>
              <option value="true">Monitored Only</option>
              <option value="false">Unmonitored Only</option>
            </select>
          </label>
          <label class="block space-y-1">
            <span class="micro-label">File Presence</span>
            <select v-model="vlibForm.has_file" class="field text-base sm:text-xs">
              <option value="any">Any</option>
              <option value="true">Has File</option>
              <option value="false">Missing File</option>
            </select>
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Quality Cutoff</span>
            <select v-model="vlibForm.cutoff_met" class="field text-base sm:text-xs">
              <option value="any">Any</option>
              <option value="true">Cutoff Met</option>
              <option value="false">Below Cutoff</option>
            </select>
          </label>
        </div>

        <!-- Year Range & Search -->
        <div class="grid grid-cols-1 sm:grid-cols-3 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Year Min</span>
            <input v-model="vlibForm.year_min" type="number" min="1900" max="2100" placeholder="e.g. 2020" class="field font-mono text-base sm:text-xs" />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Year Max</span>
            <input v-model="vlibForm.year_max" type="number" min="1900" max="2100" placeholder="e.g. 2026" class="field font-mono text-base sm:text-xs" />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Title Contains</span>
            <input v-model="vlibForm.search" type="text" placeholder="Optional keyword" class="field text-base sm:text-xs" />
          </label>
        </div>

        <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
          <input v-model="vlibForm.enabled" type="checkbox" class="accent-[var(--accent)]" />
          <span>Enabled (show in sidebar)</span>
        </label>
      </form>
      <template #footer>
        <button type="button" class="btn" :disabled="savingVlib" @click="vlibModalOpen = false">Cancel</button>
        <button type="button" class="btn btn-primary" :disabled="savingVlib" @click="saveVlib">Save</button>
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
