<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue';
import {
  FolderPlus,
  Loader2,
  Pencil,
  Plus,
  RefreshCw,
  Tag,
  Trash2,
} from 'lucide-vue-next';
import ConfirmModal from '@/components/common/ConfirmModal.vue';
import ArchitecturalModal from '@/components/primitives/ArchitecturalModal.vue';
import PageTabs from '@/components/primitives/PageTabs.vue';
import {
  addRootFolder,
  createLibrary,
  createVirtualLibrary,
  deleteLibrary,
  deleteVirtualLibrary,
  listLibraries,
  listVirtualLibraries,
  removeRootFolder,
  scanLibrary,
  updateLibrary,
  updateVirtualLibrary,
  type LibraryResponse,
  type VirtualLibraryResponse,
  type VirtualMediaType,
} from '@/api/libraries';
import type { MediaType } from '@/api/media';
import { listQualityProfiles, type QualityProfileResponse } from '@/api/quality';
import { createTag, deleteTag, listTags, type TagResponse } from '@/api/tags';
import type { MinimumAvailability, MonitorPreset } from '@/api/targets';
import { ApiClientError } from '@/lib/api';
import { useShellStore } from '@/stores/shell';

const shell = useShellStore();
const activeTab = ref<'libraries' | 'virtual' | 'tags'>('libraries');
const loading = ref(true);
const error = ref('');
const feedback = ref('');

const libraries = ref<LibraryResponse[]>([]);
const virtualLibraries = ref<VirtualLibraryResponse[]>([]);
const profiles = ref<QualityProfileResponse[]>([]);
const tags = ref<TagResponse[]>([]);

// Library modal
const libModalOpen = ref(false);
const libEditingId = ref<string | null>(null);
const savingLib = ref(false);
const libForm = reactive({
  name: '',
  media_type: 'movie' as MediaType,
  default_quality_profile_id: '',
  default_monitor_preset: 'all' as MonitorPreset,
  default_minimum_availability: 'released' as MinimumAvailability,
  default_use_season_folders: true,
  monitor_on_scan: true,
  enabled: true,
  initial_root_folder: '',
});

// Root folder inline input per library
const rootInputs = reactive<Record<string, string>>({});

// Virtual library modal
const vlibModalOpen = ref(false);
const vlibEditingId = ref<string | null>(null);
const savingVlib = ref(false);
const vlibForm = reactive({
  name: '',
  media_type: 'any' as VirtualMediaType,
  enabled: true,
  resolutions: '',
  hdr_formats: '',
  monitored: 'any' as 'any' | 'true' | 'false',
});

// Tags
const newTagName = ref('');
const savingTag = ref(false);

// Delete confirmation
const deleteTarget = ref<{ kind: 'library' | 'vlib' | 'root' | 'tag'; id: string; label: string } | null>(null);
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
    const [libs, vlibs, profs, tgs] = await Promise.all([
      listLibraries(),
      listVirtualLibraries(),
      listQualityProfiles(),
      listTags(),
    ]);
    libraries.value = libs;
    virtualLibraries.value = vlibs;
    profiles.value = profs;
    tags.value = tgs;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load libraries.';
  } finally {
    loading.value = false;
  }
}

function openCreateLibrary(): void {
  libEditingId.value = null;
  libForm.name = '';
  libForm.media_type = 'movie';
  libForm.default_quality_profile_id = profiles.value[0] ? String(profiles.value[0].id) : '';
  libForm.default_monitor_preset = 'all';
  libForm.default_minimum_availability = 'released';
  libForm.default_use_season_folders = true;
  libForm.monitor_on_scan = true;
  libForm.enabled = true;
  libForm.initial_root_folder = '';
  libModalOpen.value = true;
}

function openEditLibrary(lib: LibraryResponse): void {
  libEditingId.value = String(lib.id);
  libForm.name = lib.name;
  libForm.media_type = lib.media_type;
  libForm.default_quality_profile_id = lib.default_quality_profile_id ? String(lib.default_quality_profile_id) : '';
  libForm.default_monitor_preset = lib.default_monitor_preset;
  libForm.default_minimum_availability = lib.default_minimum_availability;
  libForm.default_use_season_folders = lib.default_use_season_folders;
  libForm.monitor_on_scan = lib.monitor_on_scan;
  libForm.enabled = lib.enabled;
  libForm.initial_root_folder = '';
  libModalOpen.value = true;
}

async function saveLibrary(): Promise<void> {
  if (!libForm.name.trim()) return;
  savingLib.value = true;
  error.value = '';
  try {
    if (libEditingId.value) {
      await updateLibrary(libEditingId.value, {
        name: libForm.name.trim(),
        default_quality_profile_id: libForm.default_quality_profile_id || null,
        default_monitor_preset: libForm.default_monitor_preset,
        default_minimum_availability: libForm.default_minimum_availability,
        default_use_season_folders: libForm.default_use_season_folders,
        monitor_on_scan: libForm.monitor_on_scan,
        enabled: libForm.enabled,
      });
    } else {
      await createLibrary({
        name: libForm.name.trim(),
        media_type: libForm.media_type,
        default_quality_profile_id: libForm.default_quality_profile_id || null,
        default_monitor_preset: libForm.default_monitor_preset,
        default_minimum_availability: libForm.default_minimum_availability,
        default_use_season_folders: libForm.default_use_season_folders,
        monitor_on_scan: libForm.monitor_on_scan,
        enabled: libForm.enabled,
        root_folders: libForm.initial_root_folder.trim() ? [libForm.initial_root_folder.trim()] : [],
      });
    }
    libModalOpen.value = false;
    await Promise.all([loadAll(), shell.refreshLibraries()]);
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save library.';
  } finally {
    savingLib.value = false;
  }
}

async function handleAddRoot(libraryId: string): Promise<void> {
  const path = (rootInputs[libraryId] ?? '').trim();
  if (!path) return;
  error.value = '';
  try {
    await addRootFolder(libraryId, { path });
    rootInputs[libraryId] = '';
    await Promise.all([loadAll(), shell.refreshLibraries()]);
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to add root folder.';
  }
}

async function handleScan(lib: LibraryResponse): Promise<void> {
  try {
    const res = await scanLibrary(String(lib.id));
    feedback.value = `Queued scan for "${lib.name}" (job #${res.job_id}).`;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to queue scan.';
  }
}

function openCreateVlib(): void {
  vlibEditingId.value = null;
  vlibForm.name = '';
  vlibForm.media_type = 'any';
  vlibForm.enabled = true;
  vlibForm.resolutions = '';
  vlibForm.hdr_formats = '';
  vlibForm.monitored = 'any';
  vlibModalOpen.value = true;
}

function openEditVlib(v: VirtualLibraryResponse): void {
  vlibEditingId.value = String(v.id);
  vlibForm.name = v.name;
  vlibForm.media_type = v.media_type;
  vlibForm.enabled = v.enabled;
  vlibForm.resolutions = (v.rules?.resolutions ?? []).join(', ');
  vlibForm.hdr_formats = (v.rules?.hdr_formats ?? []).join(', ');
  vlibForm.monitored = v.rules?.monitored === true ? 'true' : v.rules?.monitored === false ? 'false' : 'any';
  vlibModalOpen.value = true;
}

async function saveVlib(): Promise<void> {
  if (!vlibForm.name.trim()) return;
  savingVlib.value = true;
  error.value = '';
  const split = (s: string) =>
    s
      .split(',')
      .map((x) => x.trim())
      .filter(Boolean);
  const body = {
    name: vlibForm.name.trim(),
    media_type: vlibForm.media_type,
    enabled: vlibForm.enabled,
    rules: {
      resolutions: split(vlibForm.resolutions),
      hdr_formats: split(vlibForm.hdr_formats),
      monitored: vlibForm.monitored === 'any' ? null : vlibForm.monitored === 'true',
    },
  };
  try {
    if (vlibEditingId.value) await updateVirtualLibrary(vlibEditingId.value, body);
    else await createVirtualLibrary(body);
    vlibModalOpen.value = false;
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
    else if (kind === 'root') await removeRootFolder(id);
    else if (kind === 'tag') await deleteTag(id);
    deleteTarget.value = null;
    await Promise.all([loadAll(), shell.refreshLibraries()]);
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Delete failed.';
  } finally {
    deleting.value = false;
  }
}

onMounted(() => void loadAll());
</script>

<template>
  <div class="space-y-4 max-w-5xl min-w-0">
    <p class="text-sm text-muted">
      Manage media libraries, root storage folders, smart virtual libraries, and organizational tags.
    </p>

    <PageTabs v-model="activeTab" :tabs="tabs" aria-label="Libraries sections" />

    <p v-if="feedback" class="alert alert-ok font-mono text-xs" role="status">{{ feedback }}</p>
    <p v-if="error" class="alert alert-err" role="alert">{{ error }}</p>

    <!-- Tab 1: Libraries & Roots -->
    <section v-if="activeTab === 'libraries'" class="space-y-4">
      <div class="flex justify-end">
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
              <span
                v-if="!lib.enabled"
                class="px-1.5 py-0.5 font-mono text-[10px] uppercase bg-warn-soft text-warn rounded-chip"
              >
                Disabled
              </span>
            </div>

            <div class="flex items-center gap-1.5 shrink-0">
              <button type="button" class="btn btn-sm" @click="handleScan(lib)">
                <RefreshCw class="h-3.5 w-3.5" />
                <span>Scan</span>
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
            <div class="micro-label">ROOT FOLDERS ({{ lib.root_folders.length }})</div>
            <ul v-if="lib.root_folders.length" class="divide-y divide-border border border-border rounded-ui bg-bg">
              <li
                v-for="rf in lib.root_folders"
                :key="String(rf.id)"
                class="px-3 py-2 flex items-center justify-between gap-2 text-xs font-mono min-w-0"
              >
                <span class="text-fg break-all">{{ rf.path }}</span>
                <button
                  type="button"
                  class="text-muted hover:text-err shrink-0 cursor-pointer"
                  aria-label="Remove root folder"
                  @click="deleteTarget = { kind: 'root', id: String(rf.id), label: rf.path }"
                >
                  <Trash2 class="h-3.5 w-3.5" />
                </button>
              </li>
            </ul>

            <form class="flex flex-col sm:flex-row gap-2" @submit.prevent="handleAddRoot(String(lib.id))">
              <input
                v-model="rootInputs[String(lib.id)]"
                type="text"
                class="field font-mono text-base sm:text-sm flex-1"
                placeholder="/media/movies"
              />
              <button type="submit" class="btn btn-sm shrink-0">
                <FolderPlus class="h-3.5 w-3.5" />
                <span>Add Root Folder</span>
              </button>
            </form>
          </div>
        </article>
      </div>
    </section>

    <!-- Tab 2: Virtual Libraries -->
    <section v-else-if="activeTab === 'virtual'" class="space-y-4">
      <div class="flex justify-end">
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
          class="p-3.5 flex items-center justify-between gap-3"
        >
          <div class="min-w-0">
            <div class="text-sm font-semibold text-fg truncate">{{ v.name }}</div>
            <div class="font-mono text-xs text-muted uppercase">{{ v.media_type }}</div>
          </div>
          <div class="flex items-center gap-1.5 shrink-0">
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

    <!-- Tab 3: Tags -->
    <section v-else class="space-y-4">
      <form class="flex gap-2 max-w-md" @submit.prevent="handleCreateTag">
        <input
          v-model="newTagName"
          type="text"
          class="field text-base sm:text-sm flex-1"
          placeholder="New tag name (e.g. 4k, anime-bd)"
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

    <!-- Create / Edit Library Modal -->
    <ArchitecturalModal
      :open="libModalOpen"
      :title="libEditingId ? 'Edit Library' : 'Add Library'"
      size="md"
      :busy="savingLib"
      @close="libModalOpen = false"
    >
      <form class="space-y-4" @submit.prevent="saveLibrary">
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Name</span>
            <input v-model="libForm.name" type="text" class="field text-base sm:text-sm" required />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Media Type</span>
            <select v-model="libForm.media_type" class="field text-base sm:text-sm" :disabled="Boolean(libEditingId)">
              <option value="movie">Movies</option>
              <option value="series">TV Series</option>
              <option value="anime">Anime</option>
            </select>
          </label>
        </div>

        <label v-if="!libEditingId" class="block space-y-1">
          <span class="micro-label">Initial Root Folder (optional)</span>
          <input v-model="libForm.initial_root_folder" type="text" class="field font-mono text-base sm:text-sm" placeholder="/media/movies" />
        </label>

        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Default Quality Profile</span>
            <select v-model="libForm.default_quality_profile_id" class="field text-base sm:text-sm">
              <option value="">None</option>
              <option v-for="p in profiles" :key="String(p.id)" :value="String(p.id)">{{ p.name }}</option>
            </select>
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Default Monitor Preset</span>
            <select v-model="libForm.default_monitor_preset" class="field text-base sm:text-sm">
              <option value="all">All</option>
              <option value="future">Future</option>
              <option value="missing">Missing</option>
              <option value="existing">Existing</option>
              <option value="none">None</option>
            </select>
          </label>
        </div>

        <div class="flex flex-wrap gap-4">
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="libForm.enabled" type="checkbox" class="accent-[var(--accent)]" />
            <span>Enabled</span>
          </label>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="libForm.monitor_on_scan" type="checkbox" class="accent-[var(--accent)]" />
            <span>Monitor on Scan</span>
          </label>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="libForm.default_use_season_folders" type="checkbox" class="accent-[var(--accent)]" />
            <span>Season Folders</span>
          </label>
        </div>
      </form>
      <template #footer>
        <button type="button" class="btn" :disabled="savingLib" @click="libModalOpen = false">Cancel</button>
        <button type="button" class="btn btn-primary" :disabled="savingLib" @click="saveLibrary">
          <Loader2 v-if="savingLib" class="h-3.5 w-3.5 animate-spin" />
          <span>Save</span>
        </button>
      </template>
    </ArchitecturalModal>

    <!-- Virtual Library Modal -->
    <ArchitecturalModal
      :open="vlibModalOpen"
      :title="vlibEditingId ? 'Edit Virtual Library' : 'Add Virtual Library'"
      size="md"
      :busy="savingVlib"
      @close="vlibModalOpen = false"
    >
      <form class="space-y-4" @submit.prevent="saveVlib">
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Name</span>
            <input v-model="vlibForm.name" type="text" class="field text-base sm:text-sm" required />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Media Type</span>
            <select v-model="vlibForm.media_type" class="field text-base sm:text-sm">
              <option value="any">Any</option>
              <option value="movie">Movies</option>
              <option value="series">TV Series</option>
              <option value="anime">Anime</option>
            </select>
          </label>
        </div>
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Resolutions (comma-separated)</span>
            <input v-model="vlibForm.resolutions" type="text" class="field font-mono text-base sm:text-sm" placeholder="2160p, 1080p" />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">HDR Formats (comma-separated)</span>
            <input v-model="vlibForm.hdr_formats" type="text" class="field font-mono text-base sm:text-sm" placeholder="DV, HDR10+" />
          </label>
        </div>
        <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
          <input v-model="vlibForm.enabled" type="checkbox" class="accent-[var(--accent)]" />
          <span>Enabled</span>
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
