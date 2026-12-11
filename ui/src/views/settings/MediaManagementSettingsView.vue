<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from 'vue';
import {
  CheckCircle2,
  Eye,
  FolderOpen,
  FolderSync,
  Loader2,
  Plus,
  Save,
  ShieldAlert,
  Trash2,
} from 'lucide-vue-next';
import FolderBrowser from '@/components/common/FolderBrowser.vue';
import ArchitecturalModal from '@/components/primitives/ArchitecturalModal.vue';
import PageTabs from '@/components/primitives/PageTabs.vue';
import {
  browseLibrary,
  listLibraries,
  type BrowseTargetCardResponse,
  type LibraryResponse,
} from '@/api/libraries';
import {
  addImportExclusion,
  applyOrganize,
  cleanupRecycleBin,
  getHygienePolicy,
  getMediaManagementConfig,
  listImportExclusions,
  previewNaming,
  previewOrganize,
  putHygienePolicy,
  putMediaManagementConfig,
  removeImportExclusion,
  type HygienePolicy,
  type ImportExclusionResponse,
  type MediaManagementConfig,
  type NamingPreviewSet,
  type OrganizePreviewItemResponse,
} from '@/api/mediaManagement';
import {
  getAutomationSettings,
  putAutomationSettings,
  type AutomationSettingsDto,
} from '@/api/settings';
import { ApiClientError } from '@/lib/api';
import { useAuthStore } from '@/stores/auth';

const NAMING_TOKENS = [
  '{Movie Title}',
  '{Release Year}',
  '{Series Title}',
  '{season:00}',
  '{episode:00}',
  '{Episode Title}',
  '{Quality Title}',
  '{MediaInfo VideoCodec}',
  '{MediaInfo AudioCodec}',
  '{Release Group}',
];

const auth = useAuthStore();
const activeTab = ref<'naming' | 'importing' | 'hygiene' | 'organize' | 'exclusions'>('naming');
const loading = ref(true);
const saving = ref(false);
const error = ref('');
const feedback = ref('');

const config = ref<MediaManagementConfig | null>(null);
const automationBase = ref<AutomationSettingsDto | null>(null);
const warnOnCopyFallback = ref(true);
const hygiene = ref<HygienePolicy | null>(null);
const blockedExtText = ref('');
const extraExtText = ref('');
const preview = ref<NamingPreviewSet | null>(null);
const exclusions = ref<ImportExclusionResponse[]>([]);

// Recycle Bin folder browser
const showRecycleBrowser = ref(false);

// Bulk Organize state
const libraries = ref<LibraryResponse[]>([]);
const selectedLibraryId = ref('all');
const organizeTargets = ref<BrowseTargetCardResponse[]>([]);
const loadingTargets = ref(false);
const previewingTargetId = ref<string | null>(null);
const applyingTargetId = ref<string | null>(null);
const previewingAll = ref(false);
const previewProgress = reactive({ done: 0, total: 0 });
const applyingBulk = ref(false);
const showOnlyChanged = ref(false);
const selectedOrganizeIds = ref<string[]>([]);
const organizePreviews = ref<Record<string, OrganizePreviewItemResponse[]>>({});

function targetKey(item: BrowseTargetCardResponse): string {
  return String(item.version_target_id);
}

function changedPreviewItems(targetId: string): OrganizePreviewItemResponse[] {
  return (organizePreviews.value[targetId] ?? []).filter((p) => p.changed);
}

const organizeStats = computed(() => {
  let scanned = 0;
  let needingRename = 0;
  let totalFiles = 0;
  let alreadyClean = 0;
  for (const item of organizeTargets.value) {
    const key = targetKey(item);
    const list = organizePreviews.value[key];
    if (!list) continue;
    scanned += 1;
    const changed = list.filter((p) => p.changed).length;
    if (changed > 0) {
      needingRename += 1;
      totalFiles += changed;
    } else {
      alreadyClean += 1;
    }
  }
  return { scanned, needingRename, totalFiles, alreadyClean };
});

const changedTargetIds = computed(() =>
  organizeTargets.value
    .map((item) => targetKey(item))
    .filter((id) => changedPreviewItems(id).length > 0),
);

const visibleOrganizeTargets = computed(() => {
  if (!showOnlyChanged.value || organizeStats.value.scanned === 0) {
    return organizeTargets.value;
  }
  return organizeTargets.value.filter((item) => changedPreviewItems(targetKey(item)).length > 0);
});

const allChangedSelected = computed(
  () =>
    changedTargetIds.value.length > 0 &&
    changedTargetIds.value.every((id) => selectedOrganizeIds.value.includes(id)),
);

function toggleOrganizeSelect(targetId: string): void {
  if (selectedOrganizeIds.value.includes(targetId)) {
    selectedOrganizeIds.value = selectedOrganizeIds.value.filter((id) => id !== targetId);
  } else {
    selectedOrganizeIds.value = [...selectedOrganizeIds.value, targetId];
  }
}

function toggleSelectAllChanged(): void {
  if (allChangedSelected.value) {
    selectedOrganizeIds.value = [];
  } else {
    selectedOrganizeIds.value = [...changedTargetIds.value];
  }
}

// Add Exclusion modal
const addExclusionOpen = ref(false);
const addingExclusion = ref(false);
const exclusionForm = reactive({
  media_type: 'movie' as 'movie' | 'series' | 'anime',
  tmdb_id: '',
  title: '',
  year: '',
});

const tabs = computed(() => [
  { id: 'naming', label: 'Naming & Folders' },
  { id: 'importing', label: 'Importing & Safety' },
  { id: 'hygiene', label: 'File Hygiene' },
  { id: 'organize', label: 'Bulk Organize' },
  { id: 'exclusions', label: 'Import Exclusions', count: exclusions.value.length },
]);

async function loadAll(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    const [cfg, hyg, exc, libs, auto] = await Promise.all([
      getMediaManagementConfig(),
      getHygienePolicy(),
      listImportExclusions({ page: 1, page_size: 100 }),
      listLibraries(),
      getAutomationSettings().catch(() => null),
    ]);
    config.value = cfg;
    extraExtText.value = cfg.extra_file_extensions.join(', ');
    if (auto) {
      automationBase.value = auto;
      warnOnCopyFallback.value = auto.warn_on_copy_fallback;
    }
    hygiene.value = hyg;
    blockedExtText.value = hyg.blocked_extensions.join(', ');
    exclusions.value = exc.items;
    libraries.value = libs;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load media management settings.';
  } finally {
    loading.value = false;
  }
}

async function loadOrganizeTargets(): Promise<void> {
  if (!selectedLibraryId.value) {
    organizeTargets.value = [];
    return;
  }
  loadingTargets.value = true;
  error.value = '';
  organizePreviews.value = {};
  selectedOrganizeIds.value = [];
  showOnlyChanged.value = false;
  try {
    const res = await browseLibrary({
      library_id: selectedLibraryId.value === 'all' ? undefined : selectedLibraryId.value,
      has_file: true,
      page: 1,
      page_size: 200,
    });
    organizeTargets.value = res.items;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load library items.';
  } finally {
    loadingTargets.value = false;
  }
}

async function handlePreviewOrganize(targetId: string): Promise<void> {
  previewingTargetId.value = targetId;
  error.value = '';
  try {
    const items = await previewOrganize(targetId);
    organizePreviews.value = { ...organizePreviews.value, [targetId]: items };
    if (items.some((p) => p.changed) && !selectedOrganizeIds.value.includes(targetId)) {
      selectedOrganizeIds.value = [...selectedOrganizeIds.value, targetId];
    }
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to preview renames.';
  } finally {
    previewingTargetId.value = null;
  }
}

async function handlePreviewAll(): Promise<void> {
  if (!organizeTargets.value.length) return;
  previewingAll.value = true;
  error.value = '';
  feedback.value = '';
  previewProgress.done = 0;
  previewProgress.total = organizeTargets.value.length;

  const nextPreviews: Record<string, OrganizePreviewItemResponse[]> = {};
  const nextSelected: string[] = [];
  let failed = 0;
  const BATCH_SIZE = 6;

  try {
    for (let i = 0; i < organizeTargets.value.length; i += BATCH_SIZE) {
      const batch = organizeTargets.value.slice(i, i + BATCH_SIZE);
      const results = await Promise.allSettled(
        batch.map(async (item) => {
          const id = targetKey(item);
          const items = await previewOrganize(id);
          return { id, items };
        }),
      );
      for (const res of results) {
        previewProgress.done += 1;
        if (res.status === 'fulfilled') {
          nextPreviews[res.value.id] = res.value.items;
          if (res.value.items.some((p) => p.changed)) {
            nextSelected.push(res.value.id);
          }
        } else {
          failed += 1;
        }
      }
      organizePreviews.value = { ...nextPreviews };
    }
    selectedOrganizeIds.value = nextSelected;
    if (nextSelected.length > 0) {
      showOnlyChanged.value = true;
      feedback.value = `Preview complete: ${nextSelected.length} title(s) have files to rename.`;
    } else if (failed === 0) {
      feedback.value = 'Preview complete: all scanned files already match your naming templates.';
    }
    if (failed > 0) {
      error.value = `${failed} title(s) could not be previewed.`;
    }
  } finally {
    previewingAll.value = false;
  }
}

async function handleApplyOrganize(targetId: string, title: string): Promise<void> {
  applyingTargetId.value = targetId;
  error.value = '';
  feedback.value = '';
  try {
    const job = await applyOrganize(targetId);
    selectedOrganizeIds.value = selectedOrganizeIds.value.filter((id) => id !== targetId);
    feedback.value = `Rename job queued for "${title}" (job #${job.job_id}).`;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to queue rename job.';
  } finally {
    applyingTargetId.value = null;
  }
}

async function handleApplySelected(): Promise<void> {
  const ids = [...selectedOrganizeIds.value];
  if (!ids.length) return;
  applyingBulk.value = true;
  error.value = '';
  feedback.value = '';
  let queued = 0;
  let failed = 0;
  try {
    const results = await Promise.allSettled(ids.map((id) => applyOrganize(id)));
    const remaining: string[] = [];
    results.forEach((res, idx) => {
      if (res.status === 'fulfilled') {
        queued += 1;
      } else {
        failed += 1;
        remaining.push(ids[idx]!);
      }
    });
    selectedOrganizeIds.value = remaining;
    if (queued > 0) {
      feedback.value = `Queued bulk rename jobs for ${queued} title(s).`;
    }
    if (failed > 0) {
      error.value = `Failed to queue rename jobs for ${failed} title(s).`;
    }
  } finally {
    applyingBulk.value = false;
  }
}

async function saveConfig(): Promise<void> {
  if (!config.value) return;
  saving.value = true;
  error.value = '';
  feedback.value = '';
  try {
    const body: MediaManagementConfig = {
      ...config.value,
      extra_file_extensions: extraExtText.value
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean),
    };
    config.value = await putMediaManagementConfig(body);
    if (automationBase.value && warnOnCopyFallback.value !== automationBase.value.warn_on_copy_fallback) {
      automationBase.value = await putAutomationSettings({
        ...automationBase.value,
        warn_on_copy_fallback: warnOnCopyFallback.value,
        cross_seed_api_key: null,
      });
    }
    await auth.refreshReadOnlyMode();
    feedback.value = 'Media management configuration saved.';
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save configuration.';
  } finally {
    saving.value = false;
  }
}

async function runNamingPreview(): Promise<void> {
  if (!config.value) return;
  error.value = '';
  try {
    preview.value = await previewNaming(config.value);
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to render naming preview.';
  }
}

async function saveHygiene(): Promise<void> {
  if (!hygiene.value) return;
  saving.value = true;
  error.value = '';
  feedback.value = '';
  try {
    hygiene.value = await putHygienePolicy({
      block_no_video_torrents: hygiene.value.block_no_video_torrents,
      blocked_extensions: blockedExtText.value
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean),
    });
    feedback.value = 'File hygiene policy saved.';
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save hygiene policy.';
  } finally {
    saving.value = false;
  }
}

async function handleCleanupRecycleBin(): Promise<void> {
  error.value = '';
  feedback.value = '';
  try {
    const res = await cleanupRecycleBin();
    feedback.value = `Recycle bin cleanup queued (job #${res.job_id}).`;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Cleanup failed.';
  }
}

async function handleAddExclusion(): Promise<void> {
  const tmdbNum = Number(exclusionForm.tmdb_id);
  if (!Number.isFinite(tmdbNum) || tmdbNum <= 0 || !exclusionForm.title.trim()) {
    error.value = 'Enter a valid TMDB ID and title.';
    return;
  }
  addingExclusion.value = true;
  error.value = '';
  feedback.value = '';
  try {
    const yearNum = exclusionForm.year.trim() ? Number(exclusionForm.year) : null;
    const saved = await addImportExclusion({
      media_type: exclusionForm.media_type,
      tmdb_id: Math.trunc(tmdbNum),
      title: exclusionForm.title.trim(),
      year: yearNum && Number.isFinite(yearNum) ? Math.trunc(yearNum) : null,
    });
    exclusions.value = [saved, ...exclusions.value];
    exclusionForm.tmdb_id = '';
    exclusionForm.title = '';
    exclusionForm.year = '';
    addExclusionOpen.value = false;
    feedback.value = `Added import exclusion for "${saved.title}".`;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to add import exclusion.';
  } finally {
    addingExclusion.value = false;
  }
}

async function handleRemoveExclusion(id: string): Promise<void> {
  try {
    await removeImportExclusion(id);
    exclusions.value = exclusions.value.filter((e) => String(e.id) !== id);
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to remove exclusion.';
  }
}

async function copyToken(token: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(token);
    feedback.value = `Copied token ${token}`;
  } catch {
    // Ignore clipboard errors
  }
}

watch([activeTab, selectedLibraryId], ([tab]) => {
  if (tab === 'organize') {
    void loadOrganizeTargets();
  }
});

onMounted(() => void loadAll());
</script>

<template>
  <div class="space-y-4 max-w-5xl min-w-0">
    <p class="text-sm text-muted">
      Configure file &amp; folder naming templates, hardlinks, Recycle Bin, Read-Only Safe Mode, bulk renaming, and import exclusions.
    </p>

    <PageTabs v-model="activeTab" :tabs="tabs" aria-label="Media management sections" />

    <div
      v-if="feedback"
      class="flex items-center gap-2 border border-ok/40 bg-ok-soft text-ok px-3.5 py-2 rounded-ui text-xs font-mono"
      role="status"
    >
      <CheckCircle2 class="h-4 w-4 shrink-0" />
      <span>{{ feedback }}</span>
    </div>
    <p v-if="error" class="alert alert-err" role="alert">{{ error }}</p>

    <div v-if="loading" class="py-12 text-center text-xs font-mono text-muted">Loading configuration…</div>

    <!-- Tab 1: Naming & Folders -->
    <form
      v-else-if="activeTab === 'naming' && config"
      class="border border-border bg-card rounded-ui overflow-hidden"
      @submit.prevent="saveConfig"
    >
      <header class="flex items-center justify-between gap-2 border-b border-border bg-obi px-4 py-2.5">
        <span class="micro-label">NAMING TEMPLATES</span>
        <button type="button" class="btn btn-sm" @click="runNamingPreview">
          <Eye class="h-3.5 w-3.5" />
          <span>Preview Output</span>
        </button>
      </header>

      <div class="p-4 space-y-4">
        <div class="flex flex-wrap gap-4">
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="config.rename_movies" type="checkbox" class="accent-[var(--accent)]" />
            <span>Rename Movies</span>
          </label>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="config.rename_episodes" type="checkbox" class="accent-[var(--accent)]" />
            <span>Rename Episodes</span>
          </label>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="config.replace_illegal_characters" type="checkbox" class="accent-[var(--accent)]" />
            <span>Replace Illegal Characters</span>
          </label>
        </div>

        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Colon Replacement</span>
            <select v-model="config.colon_replacement" class="field text-base sm:text-sm">
              <option value="smart">Smart</option>
              <option value="delete">Delete</option>
              <option value="dash">Dash (-)</option>
              <option value="space_dash">Space Dash ( -)</option>
              <option value="space_dash_space">Space Dash Space ( - )</option>
            </select>
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Multi-Episode Style</span>
            <select v-model="config.multi_episode_style" class="field text-base sm:text-sm">
              <option value="prefixed_range">Prefixed Range (S01E01-E03)</option>
              <option value="range">Range (S01E01-03)</option>
              <option value="extend">Extend (S01E01-02-03)</option>
              <option value="duplicate">Duplicate (S01E01.S01E02)</option>
              <option value="repeat">Repeat (S01E01E02)</option>
              <option value="scene">Scene</option>
            </select>
          </label>
        </div>

        <div class="space-y-3">
          <label class="block space-y-1">
            <span class="micro-label">Movie File Format</span>
            <input v-model="config.movie_file_format" type="text" class="field font-mono text-base sm:text-sm" />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Movie Folder Format</span>
            <input v-model="config.movie_folder_format" type="text" class="field font-mono text-base sm:text-sm" />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Standard Episode Format</span>
            <input v-model="config.standard_episode_format" type="text" class="field font-mono text-base sm:text-sm" />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Anime Episode Format</span>
            <input v-model="config.anime_episode_format" type="text" class="field font-mono text-base sm:text-sm" />
          </label>
          <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <label class="block space-y-1">
              <span class="micro-label">Series Folder Format</span>
              <input v-model="config.series_folder_format" type="text" class="field font-mono text-base sm:text-sm" />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">Season Folder Format</span>
              <input v-model="config.season_folder_format" type="text" class="field font-mono text-base sm:text-sm" />
            </label>
          </div>
        </div>

        <div class="space-y-1.5">
          <span class="micro-label">COMMON TOKENS (CLICK TO COPY)</span>
          <div class="flex flex-wrap gap-1.5">
            <button
              v-for="tok in NAMING_TOKENS"
              :key="tok"
              type="button"
              class="px-2 py-0.5 font-mono text-[11px] border border-border bg-bg hover:border-accent text-muted hover:text-fg rounded-chip cursor-pointer"
              @click="copyToken(tok)"
            >
              {{ tok }}
            </button>
          </div>
        </div>

        <div v-if="preview" class="border border-border bg-bg rounded-ui p-3 space-y-1.5 font-mono text-xs">
          <div class="micro-label text-[10px]">LIVE PREVIEW</div>
          <div class="break-all"><span class="text-muted">Movie:</span> {{ preview.movie_folder }}/{{ preview.movie_file }}</div>
          <div class="break-all"><span class="text-muted">Series:</span> {{ preview.series_folder }}/{{ preview.season_folder }}/{{ preview.standard_episode }}</div>
          <div class="break-all"><span class="text-muted">Anime:</span> {{ preview.anime_episode }}</div>
        </div>
      </div>

      <footer class="border-t border-border bg-obi px-4 py-2.5 flex justify-end">
        <button type="submit" class="btn btn-primary" :disabled="saving">
          <Loader2 v-if="saving" class="h-3.5 w-3.5 animate-spin" />
          <Save v-else class="h-3.5 w-3.5" />
          <span>Save Naming Settings</span>
        </button>
      </footer>
    </form>

    <!-- Tab 2: Importing & Safety -->
    <form
      v-else-if="activeTab === 'importing' && config"
      class="border border-border bg-card rounded-ui overflow-hidden"
      @submit.prevent="saveConfig"
    >
      <header class="border-b border-border bg-obi px-4 py-2.5">
        <span class="micro-label">IMPORTING, RECYCLE BIN &amp; SAFE MODE</span>
      </header>

      <div class="p-4 space-y-4">
        <div class="border border-warn/40 bg-warn-soft p-3.5 rounded-ui flex items-start gap-3">
          <ShieldAlert class="h-4 w-4 text-warn shrink-0 mt-0.5" />
          <label class="flex-1 space-y-1 cursor-pointer">
            <div class="flex items-center gap-2 text-xs font-semibold text-warn">
              <input v-model="config.read_only_mode" type="checkbox" class="accent-[var(--warn)]" />
              <span>Enable Read-Only Safe Mode</span>
            </div>
            <p class="text-xs text-muted">
              Blocks all disk writes, moves, renames, imports, and file deletions across Marquee while keeping inspection and search active.
            </p>
          </label>
        </div>

        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <div class="space-y-1">
            <span class="micro-label">Recycle Bin Path (optional)</span>
            <div class="flex gap-2">
              <input
                v-model="config.recycle_bin_path"
                type="text"
                class="field font-mono text-base sm:text-sm flex-1 min-w-0"
                placeholder="/media/.recycle"
              />
              <button
                type="button"
                class="btn btn-sm shrink-0"
                @click="showRecycleBrowser = !showRecycleBrowser"
              >
                <FolderOpen class="h-3.5 w-3.5" />
                <span>Browse</span>
              </button>
            </div>
            <FolderBrowser
              v-if="showRecycleBrowser"
              :initial-path="config.recycle_bin_path || '/'"
              @select="(p) => { if (config) config.recycle_bin_path = p; showRecycleBrowser = false; }"
              @cancel="showRecycleBrowser = false"
            />
          </div>
          <label class="block space-y-1">
            <span class="micro-label">Recycle Bin Retention (days)</span>
            <input v-model.number="config.recycle_bin_cleanup_days" type="number" min="0" class="field font-mono text-base sm:text-sm" />
          </label>
        </div>

        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Minimum Free Space (MB)</span>
            <input v-model.number="config.minimum_free_space_mb" type="number" min="0" class="field font-mono text-base sm:text-sm" />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Extra File Extensions (comma-separated)</span>
            <input v-model="extraExtText" type="text" class="field font-mono text-base sm:text-sm" />
          </label>
        </div>

        <div class="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="config.use_hardlinks" type="checkbox" class="accent-[var(--accent)]" />
            <span>Use Hardlinks instead of Copy when possible</span>
          </label>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="warnOnCopyFallback" type="checkbox" class="accent-[var(--accent)]" />
            <span>Warn when hardlink falls back to copy</span>
          </label>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="config.use_ffprobe" type="checkbox" class="accent-[var(--accent)]" />
            <span>Analyze media files with ffprobe</span>
          </label>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="config.import_extra_files" type="checkbox" class="accent-[var(--accent)]" />
            <span>Import sidecar/extra files (subtitles, NFO)</span>
          </label>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="config.unmonitor_deleted_media" type="checkbox" class="accent-[var(--accent)]" />
            <span>Unmonitor items deleted from disk</span>
          </label>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="config.delete_empty_folders" type="checkbox" class="accent-[var(--accent)]" />
            <span>Delete empty folders during cleanup</span>
          </label>
        </div>
      </div>

      <footer class="border-t border-border bg-obi px-4 py-2.5 flex flex-wrap items-center justify-between gap-2">
        <button type="button" class="btn btn-sm" @click="handleCleanupRecycleBin">
          <Trash2 class="h-3.5 w-3.5" />
          <span>Run Recycle Bin Cleanup</span>
        </button>
        <button type="submit" class="btn btn-primary" :disabled="saving">
          <Loader2 v-if="saving" class="h-3.5 w-3.5 animate-spin" />
          <Save v-else class="h-3.5 w-3.5" />
          <span>Save Importing Settings</span>
        </button>
      </footer>
    </form>

    <!-- Tab 3: File Hygiene -->
    <form
      v-else-if="activeTab === 'hygiene' && hygiene"
      class="border border-border bg-card rounded-ui overflow-hidden"
      @submit.prevent="saveHygiene"
    >
      <header class="border-b border-border bg-obi px-4 py-2.5">
        <span class="micro-label">DOWNLOAD HYGIENE POLICY</span>
      </header>
      <div class="p-4 space-y-4">
        <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
          <input v-model="hygiene.block_no_video_torrents" type="checkbox" class="accent-[var(--accent)]" />
          <span>Reject downloads containing no video files</span>
        </label>
        <label class="block space-y-1">
          <span class="micro-label">Blocked File Extensions (comma-separated)</span>
          <textarea v-model="blockedExtText" rows="3" class="field font-mono text-base sm:text-sm" />
        </label>
      </div>
      <footer class="border-t border-border bg-obi px-4 py-2.5 flex justify-end">
        <button type="submit" class="btn btn-primary" :disabled="saving">
          <Save class="h-3.5 w-3.5" />
          <span>Save Hygiene Policy</span>
        </button>
      </footer>
    </form>

    <!-- Tab 4: Bulk Organize / Rename -->
    <section v-else-if="activeTab === 'organize'" class="border border-border bg-card rounded-ui overflow-hidden">
      <header class="flex flex-wrap items-center justify-between gap-2 border-b border-border bg-obi px-4 py-2.5">
        <div class="flex items-center gap-2">
          <FolderSync class="h-3.5 w-3.5 text-accent" />
          <span class="micro-label">BULK ORGANIZE &amp; RENAME</span>
        </div>
        <div class="flex flex-wrap items-center gap-2">
          <select v-model="selectedLibraryId" class="field w-auto text-base sm:text-sm" aria-label="Select library">
            <option value="all">All Libraries</option>
            <option v-for="lib in libraries" :key="String(lib.id)" :value="String(lib.id)">
              {{ lib.name }} ({{ lib.media_type }})
            </option>
          </select>
          <button
            type="button"
            class="btn btn-sm"
            :disabled="loadingTargets || previewingAll || organizeTargets.length === 0"
            @click="handlePreviewAll"
          >
            <Loader2 v-if="previewingAll" class="h-3.5 w-3.5 animate-spin" />
            <Eye v-else class="h-3.5 w-3.5" />
            <span>
              {{ previewingAll ? `Scanning ${previewProgress.done}/${previewProgress.total}…` : 'Preview All' }}
            </span>
          </button>
          <button
            type="button"
            class="btn btn-sm btn-primary"
            :disabled="applyingBulk || previewingAll || selectedOrganizeIds.length === 0 || Boolean(config?.read_only_mode)"
            @click="handleApplySelected"
          >
            <Loader2 v-if="applyingBulk" class="h-3.5 w-3.5 animate-spin" />
            <FolderSync v-else class="h-3.5 w-3.5" />
            <span>Rename Selected ({{ selectedOrganizeIds.length }})</span>
          </button>
        </div>
      </header>

      <div
        v-if="config?.read_only_mode"
        class="border-b border-warn/40 bg-warn-soft px-4 py-2 text-xs text-warn flex items-center gap-2"
      >
        <ShieldAlert class="h-4 w-4 shrink-0" />
        <span>Read-Only Safe Mode is active. You can preview renames, but applying changes is blocked.</span>
      </div>

      <!-- Summary & Filter Bar -->
      <div
        v-if="organizeStats.scanned > 0"
        class="border-b border-border bg-bg px-4 py-2.5 flex flex-wrap items-center justify-between gap-3 text-xs"
      >
        <div class="flex flex-wrap items-center gap-3 font-mono tabular-nums text-muted">
          <span>Scanned <strong class="text-fg">{{ organizeStats.scanned }}</strong></span>
          <span>Need rename <strong class="text-accent">{{ organizeStats.needingRename }}</strong></span>
          <span>Files <strong class="text-fg">{{ organizeStats.totalFiles }}</strong></span>
          <span>Clean <strong class="text-ok">{{ organizeStats.alreadyClean }}</strong></span>
        </div>
        <div class="flex flex-wrap items-center gap-4">
          <label
            v-if="changedTargetIds.length > 0"
            class="inline-flex items-center gap-1.5 text-fg cursor-pointer"
          >
            <input
              type="checkbox"
              :checked="allChangedSelected"
              class="accent-[var(--accent)]"
              @change="toggleSelectAllChanged"
            />
            <span>Select all needing rename ({{ changedTargetIds.length }})</span>
          </label>
          <label class="inline-flex items-center gap-1.5 text-fg cursor-pointer">
            <input v-model="showOnlyChanged" type="checkbox" class="accent-[var(--accent)]" />
            <span>Only show titles needing rename</span>
          </label>
        </div>
      </div>

      <div v-if="loadingTargets" class="py-10 text-center text-xs font-mono text-muted">
        Loading library items…
      </div>
      <div v-else-if="organizeTargets.length === 0" class="py-10 text-center text-xs font-mono text-muted">
        No items with files found in this library.
      </div>
      <div
        v-else-if="visibleOrganizeTargets.length === 0"
        class="py-10 text-center text-xs font-mono text-ok"
      >
        All scanned titles already match your naming templates.
      </div>
      <div v-else class="divide-y divide-border">
        <div v-for="item in visibleOrganizeTargets" :key="targetKey(item)" class="p-3.5 space-y-2">
          <div class="flex flex-wrap items-center justify-between gap-2">
            <div class="flex items-center gap-2.5 min-w-0">
              <input
                v-if="changedPreviewItems(targetKey(item)).length > 0"
                type="checkbox"
                :checked="selectedOrganizeIds.includes(targetKey(item))"
                class="accent-[var(--accent)] shrink-0"
                :aria-label="`Select ${item.title} for rename`"
                @change="toggleOrganizeSelect(targetKey(item))"
              />
              <div class="min-w-0">
                <span class="text-sm font-semibold text-fg">{{ item.title }}</span>
                <span v-if="item.year" class="font-mono text-xs text-muted ml-1.5">({{ item.year }})</span>
                <span
                  v-if="organizePreviews[targetKey(item)] && changedPreviewItems(targetKey(item)).length > 0"
                  class="ml-2 px-1.5 py-0.5 font-mono text-[10px] bg-accent/15 text-accent rounded-chip tabular-nums"
                >
                  {{ changedPreviewItems(targetKey(item)).length }} file(s)
                </span>
                <span
                  v-else-if="organizePreviews[targetKey(item)]"
                  class="ml-2 px-1.5 py-0.5 font-mono text-[10px] bg-ok-soft text-ok rounded-chip"
                >
                  Clean
                </span>
              </div>
            </div>
            <div class="flex items-center gap-1.5 shrink-0">
              <button
                type="button"
                class="btn btn-sm"
                :disabled="previewingTargetId === targetKey(item) || previewingAll"
                @click="handlePreviewOrganize(targetKey(item))"
              >
                <Loader2 v-if="previewingTargetId === targetKey(item)" class="h-3.5 w-3.5 animate-spin" />
                <Eye v-else class="h-3.5 w-3.5" />
                <span>Preview</span>
              </button>
              <button
                type="button"
                class="btn btn-sm btn-primary"
                :disabled="applyingTargetId === targetKey(item) || applyingBulk || Boolean(config?.read_only_mode)"
                @click="handleApplyOrganize(targetKey(item), item.title)"
              >
                <Loader2 v-if="applyingTargetId === targetKey(item)" class="h-3.5 w-3.5 animate-spin" />
                <FolderSync v-else class="h-3.5 w-3.5" />
                <span>Apply</span>
              </button>
            </div>
          </div>

          <div
            v-if="organizePreviews[targetKey(item)]"
            class="border border-border bg-bg rounded-ui p-2.5 space-y-1.5 font-mono text-[11px]"
          >
            <div
              v-if="changedPreviewItems(targetKey(item)).length === 0"
              class="text-ok"
            >
              All files already match your naming template.
            </div>
            <div
              v-for="p in changedPreviewItems(targetKey(item))"
              :key="String(p.media_file_id)"
              class="space-y-0.5"
            >
              <div class="text-muted break-all">- {{ p.current_relative_path }}</div>
              <div class="text-ok break-all">+ {{ p.proposed_relative_path }}</div>
            </div>
          </div>
        </div>
      </div>
    </section>

    <!-- Tab 5: Import Exclusions -->
    <section v-else class="border border-border bg-card rounded-ui overflow-hidden">
      <header class="flex items-center justify-between gap-2 border-b border-border bg-obi px-4 py-2.5">
        <span class="micro-label">IMPORT EXCLUSIONS ({{ exclusions.length }})</span>
        <button type="button" class="btn btn-sm btn-primary" @click="addExclusionOpen = true">
          <Plus class="h-3.5 w-3.5" />
          <span>Add Exclusion</span>
        </button>
      </header>
      <div v-if="exclusions.length === 0" class="py-10 text-center text-xs font-mono text-muted">
        No import exclusions configured.
      </div>
      <ul v-else class="divide-y divide-border">
        <li
          v-for="ex in exclusions"
          :key="String(ex.id)"
          class="px-4 py-2.5 flex items-center justify-between gap-2 text-xs"
        >
          <div class="min-w-0">
            <span class="font-medium text-fg">{{ ex.title }}</span>
            <span v-if="ex.year" class="font-mono text-muted ml-1">({{ ex.year }})</span>
            <span class="font-mono text-[10px] uppercase text-muted ml-2">{{ ex.media_type }} · TMDB #{{ ex.tmdb_id }}</span>
          </div>
          <button type="button" class="btn btn-sm text-err" @click="handleRemoveExclusion(String(ex.id))">
            <Trash2 class="h-3.5 w-3.5" />
          </button>
        </li>
      </ul>
    </section>

    <!-- Add Import Exclusion Modal -->
    <ArchitecturalModal
      :open="addExclusionOpen"
      title="Add Import Exclusion"
      size="sm"
      :busy="addingExclusion"
      @close="addExclusionOpen = false"
    >
      <form class="space-y-3" @submit.prevent="handleAddExclusion">
        <label class="block space-y-1">
          <span class="micro-label">Media Type</span>
          <select v-model="exclusionForm.media_type" class="field text-base sm:text-sm">
            <option value="movie">Movie</option>
            <option value="series">Series</option>
            <option value="anime">Anime</option>
          </select>
        </label>
        <label class="block space-y-1">
          <span class="micro-label">TMDB ID</span>
          <input v-model="exclusionForm.tmdb_id" type="number" min="1" class="field font-mono text-base sm:text-sm" required />
        </label>
        <label class="block space-y-1">
          <span class="micro-label">Title</span>
          <input v-model="exclusionForm.title" type="text" class="field text-base sm:text-sm" required />
        </label>
        <label class="block space-y-1">
          <span class="micro-label">Year (optional)</span>
          <input v-model="exclusionForm.year" type="number" min="1880" max="2100" class="field font-mono text-base sm:text-sm" />
        </label>
      </form>
      <template #footer>
        <button type="button" class="btn" @click="addExclusionOpen = false">Cancel</button>
        <button type="button" class="btn btn-primary" :disabled="addingExclusion" @click="handleAddExclusion">
          Add Exclusion
        </button>
      </template>
    </ArchitecturalModal>
  </div>
</template>
