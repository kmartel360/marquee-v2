<script setup lang="ts">
import {
  Check,
  Copy,
  Download,
  Loader2,
  Play,
  Plus,
  RefreshCw,
  Trash2,
} from 'lucide-vue-next';
import { computed, reactive, ref } from 'vue';
import ConfirmModal from '@/components/common/ConfirmModal.vue';
import ArchitecturalModal from '@/components/primitives/ArchitecturalModal.vue';
import {
  createSyncSource,
  deleteSyncSource,
  importQualityCatalog,
  listQualityCatalog,
  runSyncSource,
  type CatalogProfileEntryResponse,
  type ProfileSyncSourceResponse,
} from '@/api/quality';
import { ApiClientError } from '@/lib/api';
import { formatRelative } from '@/lib/format';

defineProps<{
  syncSources: ProfileSyncSourceResponse[];
}>();

const emit = defineEmits<{
  reload: [];
  notify: [message: string];
  error: [message: string];
}>();

// ── Interactive Community Catalog (Profilarr / Dictionarry & TRaSH Guides) ─
const catalogKind = ref<'profilarr' | 'trash'>('profilarr');
const catalogRepoUrl = ref('https://github.com/Dictionarry-Hub/database');
const catalogBranch = ref('main');
const catalogMediaType = ref('movie');
const catalogLoading = ref(false);
const catalogImporting = ref(false);
const catalogEntries = ref<CatalogProfileEntryResponse[]>([]);
const selectedUrls = ref<string[]>([]);

function selectEcosystem(kind: 'profilarr' | 'trash'): void {
  catalogKind.value = kind;
  catalogEntries.value = [];
  selectedUrls.value = [];
  if (kind === 'profilarr') {
    catalogRepoUrl.value = 'https://github.com/Dictionarry-Hub/database';
    catalogBranch.value = 'main';
  } else {
    catalogRepoUrl.value = 'https://github.com/TRaSH-Guides/Guides';
    catalogBranch.value = 'master';
  }
}

async function loadCatalog(): Promise<void> {
  catalogLoading.value = true;
  try {
    const entries = await listQualityCatalog({
      kind: catalogKind.value,
      repo_url: catalogRepoUrl.value.trim(),
      branch: catalogBranch.value.trim() || 'main',
      media_type: catalogMediaType.value,
    });
    catalogEntries.value = entries;
    selectedUrls.value = [];
    if (!entries.length) {
      emit('notify', 'No profiles found in that repository path.');
    }
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to load community catalog.');
  } finally {
    catalogLoading.value = false;
  }
}

function toggleUrl(url: string): void {
  if (selectedUrls.value.includes(url)) {
    selectedUrls.value = selectedUrls.value.filter((u) => u !== url);
  } else {
    selectedUrls.value = [...selectedUrls.value, url];
  }
}

async function importSelected(): Promise<void> {
  if (!selectedUrls.value.length) return;
  catalogImporting.value = true;
  try {
    const res = await importQualityCatalog({
      kind: catalogKind.value,
      repo_url: catalogRepoUrl.value.trim(),
      branch: catalogBranch.value.trim() || 'main',
      media_type: catalogMediaType.value,
      selected_urls: selectedUrls.value,
    });
    emit(
      'notify',
      `Imported ${res.profiles_synced} profile(s) and ${res.formats_synced} custom format(s) from ${res.kind}.`,
    );
    selectedUrls.value = [];
    emit('reload');
    await loadCatalog();
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to import selected profiles.');
  } finally {
    catalogImporting.value = false;
  }
}

// ── Saved Sync Sources ─────────────────────────────────────────────────────
const syncModalOpen = ref(false);
const savingSync = ref(false);
const deleteTarget = ref<ProfileSyncSourceResponse | null>(null);
const deleting = ref(false);

const syncForm = reactive({
  name: 'Dictionarry (Profilarr)',
  kind: 'profilarr',
  media_type: 'movie',
  repo_url: 'https://github.com/Dictionarry-Hub/database',
  branch: 'main',
  enabled: true,
});

function openAddSync(): void {
  syncForm.name = catalogKind.value === 'profilarr' ? 'Dictionarry (Profilarr)' : 'TRaSH Guides';
  syncForm.kind = catalogKind.value;
  syncForm.repo_url = catalogRepoUrl.value;
  syncForm.branch = catalogBranch.value;
  syncForm.media_type = catalogMediaType.value;
  syncForm.enabled = true;
  syncModalOpen.value = true;
}

async function saveSync(): Promise<void> {
  if (!syncForm.name.trim() || !syncForm.repo_url.trim()) return;
  savingSync.value = true;
  try {
    await createSyncSource({
      name: syncForm.name.trim(),
      kind: syncForm.kind,
      media_type: syncForm.media_type,
      repo_url: syncForm.repo_url.trim(),
      branch: syncForm.branch.trim() || 'main',
      enabled: syncForm.enabled,
    });
    syncModalOpen.value = false;
    emit('notify', `Saved sync source "${syncForm.name.trim()}".`);
    emit('reload');
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to create sync source.');
  } finally {
    savingSync.value = false;
  }
}

async function handleRunSync(s: ProfileSyncSourceResponse): Promise<void> {
  try {
    const res = await runSyncSource(String(s.id));
    emit('notify', `Queued profile sync for "${s.name}" (job #${res.job_id}).`);
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to queue profile sync.');
  }
}

async function confirmDeleteSync(): Promise<void> {
  if (!deleteTarget.value) return;
  deleting.value = true;
  try {
    const name = deleteTarget.value.name;
    await deleteSyncSource(String(deleteTarget.value.id));
    deleteTarget.value = null;
    emit('notify', `Deleted sync source "${name}".`);
    emit('reload');
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to delete sync source.');
  } finally {
    deleting.value = false;
  }
}

// ── External Profilarr / Recyclarr Connection URLs ─────────────────────────
const origin = computed(() =>
  typeof window !== 'undefined' ? window.location.origin : 'http://marquee:9898',
);
const radarrUrl = computed(() => `${origin.value}/radarr`);
const sonarrUrl = computed(() => `${origin.value}/sonarr`);
const copiedKey = ref<string | null>(null);

async function copyUrl(key: string, value: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(value);
    copiedKey.value = key;
    setTimeout(() => {
      if (copiedKey.value === key) copiedKey.value = null;
    }, 1800);
  } catch {
    emit('error', 'Unable to copy to clipboard.');
  }
}
</script>

<template>
  <div class="space-y-5">
    <!-- Interactive Community Catalog Browser -->
    <div class="plate">
      <div class="plate-header flex-wrap">
        <span class="micro-label">COMMUNITY PROFILE CATALOG (TRASH GUIDES &amp; PROFILARR)</span>
        <div class="flex items-center gap-1.5">
          <button
            type="button"
            class="px-2.5 py-1 rounded-ui border font-mono text-[11px] cursor-pointer"
            :class="catalogKind === 'profilarr' ? 'border-accent bg-accent text-accent-fg font-semibold' : 'border-border bg-bg text-muted'"
            @click="selectEcosystem('profilarr')"
          >
            Profilarr / Dictionarry
          </button>
          <button
            type="button"
            class="px-2.5 py-1 rounded-ui border font-mono text-[11px] cursor-pointer"
            :class="catalogKind === 'trash' ? 'border-accent bg-accent text-accent-fg font-semibold' : 'border-border bg-bg text-muted'"
            @click="selectEcosystem('trash')"
          >
            TRaSH Guides
          </button>
        </div>
      </div>

      <div class="plate-body space-y-3">
        <p class="text-xs text-muted">
          Browse community profiles and cherry-pick the exact ones you want — Marquee imports each selected profile along with its referenced Custom Formats.
        </p>

        <div class="grid grid-cols-1 sm:grid-cols-4 gap-2.5">
          <label class="block space-y-1 sm:col-span-2">
            <span class="micro-label">Repository URL</span>
            <input v-model="catalogRepoUrl" type="url" class="field font-mono text-base sm:text-xs" />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Branch</span>
            <input v-model="catalogBranch" type="text" class="field font-mono text-base sm:text-xs" />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Media Type</span>
            <select v-model="catalogMediaType" class="field text-base sm:text-xs">
              <option value="movie">Movies (Radarr)</option>
              <option value="series">TV Series (Sonarr)</option>
              <option value="anime">Anime (Sonarr)</option>
            </select>
          </label>
        </div>

        <div class="flex flex-wrap items-center justify-between gap-2">
          <button type="button" class="btn btn-sm btn-primary" :disabled="catalogLoading" @click="loadCatalog">
            <Loader2 v-if="catalogLoading" class="h-3.5 w-3.5 animate-spin" />
            <RefreshCw v-else class="h-3.5 w-3.5" />
            <span>Load Catalog</span>
          </button>

          <div v-if="catalogEntries.length" class="flex items-center gap-2">
            <button
              type="button"
              class="btn btn-sm"
              @click="selectedUrls = catalogEntries.map((e) => e.download_url)"
            >
              Select All ({{ catalogEntries.length }})
            </button>
            <button
              type="button"
              class="btn btn-sm btn-primary"
              :disabled="catalogImporting || selectedUrls.length === 0"
              @click="importSelected"
            >
              <Loader2 v-if="catalogImporting" class="h-3.5 w-3.5 animate-spin" />
              <Download v-else class="h-3.5 w-3.5" />
              <span>Import Selected ({{ selectedUrls.length }})</span>
            </button>
          </div>
        </div>

        <div
          v-if="catalogEntries.length"
          class="max-h-72 overflow-y-auto divide-y divide-border rounded-ui border border-border bg-bg"
        >
          <label
            v-for="entry in catalogEntries"
            :key="entry.download_url"
            class="flex items-center justify-between gap-3 px-3 py-2 text-xs hover:bg-obi/50 cursor-pointer"
          >
            <div class="flex items-center gap-2.5 min-w-0">
              <input
                type="checkbox"
                :checked="selectedUrls.includes(entry.download_url)"
                class="accent-[var(--accent)]"
                @change="toggleUrl(entry.download_url)"
              />
              <span class="font-medium text-fg truncate">{{ entry.name }}</span>
            </div>
            <span v-if="entry.already_imported" class="chip text-ok shrink-0">IMPORTED</span>
          </label>
        </div>
      </div>
    </div>

    <!-- Saved Recurring Sync Sources -->
    <div class="plate">
      <div class="plate-header">
        <span class="micro-label">SAVED SYNC SOURCES ({{ syncSources.length }})</span>
        <button type="button" class="btn btn-sm" @click="openAddSync">
          <Plus class="h-3.5 w-3.5" />
          <span>Add Sync Source</span>
        </button>
      </div>
      <div class="plate-body">
        <p v-if="!syncSources.length" class="text-xs text-muted">
          No recurring sync sources configured yet. Add one to keep imported profiles synced on a schedule.
        </p>
        <div v-else class="divide-y divide-border rounded-ui border border-border bg-bg">
          <div
            v-for="s in syncSources"
            :key="String(s.id)"
            class="flex flex-wrap items-center justify-between gap-2 px-3.5 py-2.5 text-xs"
          >
            <div class="min-w-0">
              <div class="flex items-center gap-2">
                <span class="font-semibold text-fg">{{ s.name }}</span>
                <span class="chip uppercase">{{ s.kind }}</span>
                <span class="chip uppercase">{{ s.media_type }}</span>
              </div>
              <div class="font-mono text-[11px] text-muted truncate">
                {{ s.repo_url }} ({{ s.branch }}) · {{ s.last_synced_at ? formatRelative(s.last_synced_at) : 'Never synced' }}
              </div>
            </div>
            <div class="flex items-center gap-1.5 shrink-0">
              <button type="button" class="btn btn-sm" @click="handleRunSync(s)">
                <Play class="h-3.5 w-3.5" />
                <span>Sync Now</span>
              </button>
              <button type="button" class="btn btn-sm btn-danger" @click="deleteTarget = s">
                <Trash2 class="h-3.5 w-3.5" />
              </button>
            </div>
          </div>
        </div>
      </div>
    </div>

    <!-- External Profilarr / Recyclarr Endpoints -->
    <div class="plate">
      <div class="plate-header">
        <span class="micro-label">EXTERNAL PROFILARR / RECYCLARR PUSH ENDPOINTS</span>
      </div>
      <div class="plate-body grid grid-cols-1 sm:grid-cols-2 gap-3 text-xs">
        <div class="space-y-1">
          <span class="micro-label">Radarr v3 Bridge URL</span>
          <div class="flex items-center gap-1.5">
            <input :value="radarrUrl" readonly class="field flex-1 font-mono text-base sm:text-xs" />
            <button type="button" class="btn btn-sm shrink-0" @click="copyUrl('radarr', radarrUrl)">
              <Check v-if="copiedKey === 'radarr'" class="h-3.5 w-3.5 text-ok" />
              <Copy v-else class="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
        <div class="space-y-1">
          <span class="micro-label">Sonarr v3 Bridge URL</span>
          <div class="flex items-center gap-1.5">
            <input :value="sonarrUrl" readonly class="field flex-1 font-mono text-base sm:text-xs" />
            <button type="button" class="btn btn-sm shrink-0" @click="copyUrl('sonarr', sonarrUrl)">
              <Check v-if="copiedKey === 'sonarr'" class="h-3.5 w-3.5 text-ok" />
              <Copy v-else class="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- Add Sync Source Modal -->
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
        <div class="grid grid-cols-3 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Kind</span>
            <select v-model="syncForm.kind" class="field text-base sm:text-sm">
              <option value="profilarr">Profilarr</option>
              <option value="trash">TRaSH</option>
            </select>
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Media Type</span>
            <select v-model="syncForm.media_type" class="field text-base sm:text-sm">
              <option value="movie">Movies</option>
              <option value="series">TV Series</option>
              <option value="anime">Anime</option>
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
      title="Delete Sync Source"
      :message="`Delete sync source '${deleteTarget?.name ?? ''}'?`"
      confirm-label="Delete"
      danger
      :busy="deleting"
      @close="deleteTarget = null"
      @confirm="confirmDeleteSync"
    />
  </div>
</template>
