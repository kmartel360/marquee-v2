<script setup lang="ts">
import { computed, onMounted, ref } from 'vue';
import { CheckCircle2, Eye, Loader2, Save, ShieldAlert, Trash2 } from 'lucide-vue-next';
import PageTabs from '@/components/primitives/PageTabs.vue';
import {
  cleanupRecycleBin,
  getHygienePolicy,
  getMediaManagementConfig,
  listImportExclusions,
  previewNaming,
  putHygienePolicy,
  putMediaManagementConfig,
  removeImportExclusion,
  type HygienePolicy,
  type ImportExclusionResponse,
  type MediaManagementConfig,
  type NamingPreviewSet,
} from '@/api/mediaManagement';
import { ApiClientError } from '@/lib/api';
import { useAuthStore } from '@/stores/auth';

const auth = useAuthStore();
const activeTab = ref<'naming' | 'importing' | 'hygiene' | 'exclusions'>('naming');
const loading = ref(true);
const saving = ref(false);
const error = ref('');
const feedback = ref('');

const config = ref<MediaManagementConfig | null>(null);
const hygiene = ref<HygienePolicy | null>(null);
const blockedExtText = ref('');
const extraExtText = ref('');
const preview = ref<NamingPreviewSet | null>(null);
const exclusions = ref<ImportExclusionResponse[]>([]);

const tabs = computed(() => [
  { id: 'naming', label: 'Naming & Folders' },
  { id: 'importing', label: 'Importing & Safety' },
  { id: 'hygiene', label: 'File Hygiene' },
  { id: 'exclusions', label: 'Import Exclusions', count: exclusions.value.length },
]);

async function loadAll(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    const [cfg, hyg, exc] = await Promise.all([
      getMediaManagementConfig(),
      getHygienePolicy(),
      listImportExclusions({ page: 1, page_size: 100 }),
    ]);
    config.value = cfg;
    extraExtText.value = cfg.extra_file_extensions.join(', ');
    hygiene.value = hyg;
    blockedExtText.value = hyg.blocked_extensions.join(', ');
    exclusions.value = exc.items;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load media management settings.';
  } finally {
    loading.value = false;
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

async function handleRemoveExclusion(id: string): Promise<void> {
  try {
    await removeImportExclusion(id);
    exclusions.value = exclusions.value.filter((e) => String(e.id) !== id);
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to remove exclusion.';
  }
}

onMounted(() => void loadAll());
</script>

<template>
  <div class="space-y-4 max-w-5xl min-w-0">
    <p class="text-sm text-muted">
      Configure file &amp; folder naming templates, hardlinks, Recycle Bin, Read-Only Safe Mode, and download hygiene.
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
          <label class="block space-y-1">
            <span class="micro-label">Recycle Bin Path (optional)</span>
            <input
              v-model="config.recycle_bin_path"
              type="text"
              class="field font-mono text-base sm:text-sm"
              placeholder="/media/.recycle"
            />
          </label>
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

    <!-- Tab 4: Import Exclusions -->
    <section v-else class="border border-border bg-card rounded-ui overflow-hidden">
      <header class="border-b border-border bg-obi px-4 py-2.5">
        <span class="micro-label">IMPORT EXCLUSIONS ({{ exclusions.length }})</span>
      </header>
      <div v-if="exclusions.length === 0" class="py-10 text-center text-xs text-muted font-mono">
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
  </div>
</template>
