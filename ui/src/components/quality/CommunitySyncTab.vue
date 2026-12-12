<script setup lang="ts">
import {
  Check,
  Copy,
  Download,
  Key,
  Loader2,
  Play,
  Plus,
  RefreshCw,
  Save,
  ShieldAlert,
  Sparkles,
  Trash2,
  Upload,
  X,
} from 'lucide-vue-next';
import { computed, onMounted, reactive, ref } from 'vue';
import ConfirmModal from '@/components/common/ConfirmModal.vue';
import ArchitecturalModal from '@/components/primitives/ArchitecturalModal.vue';
import {
  createSyncSource,
  deleteSyncSource,
  getBadGroupsFeed,
  importQualityCatalog,
  importRawQualityPayload,
  listQualityCatalog,
  refreshBadGroupsFeed,
  runSyncSource,
  updateBadGroupsFeed,
  updateSyncSource,
  type BadGroupsFeed,
  type CatalogProfileEntryResponse,
  type ProfileSyncSourceResponse,
} from '@/api/quality';
import { createApiKey } from '@/api/security';
import {
  getAutomationSettings,
  putAutomationSettings,
  type AutomationSettingsDto,
} from '@/api/settings';
import { ApiClientError, resolveBasePath } from '@/lib/api';
import { copyToClipboard } from '@/lib/clipboard';
import { formatRelative } from '@/lib/format';

defineProps<{
  syncSources: ProfileSyncSourceResponse[];
}>();

const emit = defineEmits<{
  reload: [];
  notify: [message: string];
  error: [message: string];
}>();

// ── External Profilarr / Recyclarr Connection URLs & Scoped API Key ────────
const origin = computed(() =>
  typeof window !== 'undefined' ? `${window.location.origin}${resolveBasePath()}` : 'http://marquee:9898',
);
const radarrUrl = computed(() => `${origin.value}/radarr`);
const sonarrUrl = computed(() => `${origin.value}/sonarr`);
const copiedKey = ref<string | null>(null);

const quickKeyName = ref('Profilarr');
const generatingKey = ref(false);
const generatedRawKey = ref<string | null>(null);
const generatedKeyName = ref('');

async function copyUrl(key: string, value: string): Promise<void> {
  const ok = await copyToClipboard(value);
  if (ok) {
    copiedKey.value = key;
    setTimeout(() => {
      if (copiedKey.value === key) copiedKey.value = null;
    }, 1800);
  } else {
    emit('error', 'Unable to copy automatically — please select and copy manually.');
  }
}

async function generateScopedApiKey(): Promise<void> {
  const name = quickKeyName.value.trim() || 'Profilarr';
  generatingKey.value = true;
  try {
    const res = await createApiKey({
      name,
      scopes: ['library.view', 'system.settings'],
    });
    generatedRawKey.value = res.raw_key;
    generatedKeyName.value = res.key.name;
    emit('notify', `Created scoped API key "${res.key.name}". Copy it now — it won't be shown again.`);
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to create API key.');
  } finally {
    generatingKey.value = false;
  }
}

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
const togglingId = ref<string | null>(null);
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

async function toggleSyncEnabled(s: ProfileSyncSourceResponse): Promise<void> {
  togglingId.value = String(s.id);
  try {
    await updateSyncSource(String(s.id), {
      name: s.name,
      kind: s.kind,
      repo_url: s.repo_url,
      branch: s.branch,
      media_type: s.media_type,
      enabled: !s.enabled,
    });
    emit('notify', `${!s.enabled ? 'Enabled' : 'Paused'} auto-sync for "${s.name}".`);
    emit('reload');
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to update sync source.');
  } finally {
    togglingId.value = null;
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

// ── Direct Paste Import (Profilarr YAML / TRaSH JSON) ──────────────────────
const importKind = ref<'profilarr' | 'trash'>('profilarr');
const importMediaType = ref('movie');
const importPayload = ref('');
const importingRaw = ref(false);

async function handleImportRaw(): Promise<void> {
  if (!importPayload.value.trim()) return;
  importingRaw.value = true;
  try {
    const res = await importRawQualityPayload({
      kind: importKind.value,
      media_type: importMediaType.value,
      payload: importPayload.value,
    });
    importPayload.value = '';
    emit(
      'notify',
      `Imported ${res.profiles_synced} profile(s) and ${res.formats_synced} custom format(s).`,
    );
    emit('reload');
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to import pasted payload.');
  } finally {
    importingRaw.value = false;
  }
}

// ── Community Bad Release Groups Feed ──────────────────────────────────────
const badGroupsFeed = ref<BadGroupsFeed | null>(null);
const badGroupsSource = ref<'trash' | 'dictionarry' | 'both' | 'custom'>('trash');
const badGroupsCustomUrl = ref('');
const savingBadGroups = ref(false);
const refreshingBadGroups = ref(false);
const showBadGroupsList = ref(false);

// ── SeaDex Anime Scoring & Community Bad Groups Master Toggle ──────────────
const automationBase = ref<AutomationSettingsDto | null>(null);
const savingScoring = ref(false);
const scoringForm = reactive({
  bad_groups_enabled: true,
  seadex_enabled: true,
  seadex_best_bonus: 2000,
  seadex_preferred_bonus: 1000,
});

async function loadScoringSettings(): Promise<void> {
  try {
    const auto = await getAutomationSettings();
    automationBase.value = auto;
    scoringForm.bad_groups_enabled = auto.bad_groups_enabled;
    scoringForm.seadex_enabled = auto.seadex_enabled;
    scoringForm.seadex_best_bonus = auto.seadex_best_bonus;
    scoringForm.seadex_preferred_bonus = auto.seadex_preferred_bonus;
  } catch {
    // Non-fatal
  }
}

async function saveScoringSettings(): Promise<void> {
  savingScoring.value = true;
  try {
    const current = automationBase.value ?? (await getAutomationSettings());
    const saved = await putAutomationSettings({
      ...current,
      bad_groups_enabled: scoringForm.bad_groups_enabled,
      seadex_enabled: scoringForm.seadex_enabled,
      seadex_best_bonus: scoringForm.seadex_best_bonus,
      seadex_preferred_bonus: scoringForm.seadex_preferred_bonus,
      cross_seed_api_key: null,
    });
    automationBase.value = saved;
    emit('notify', 'SeaDex & release filtering settings saved.');
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to save scoring settings.');
  } finally {
    savingScoring.value = false;
  }
}

async function loadBadGroups(): Promise<void> {
  try {
    const feed = await getBadGroupsFeed();
    badGroupsFeed.value = feed;
    badGroupsSource.value =
      feed.source === 'dictionarry' || feed.source === 'both' || feed.source === 'custom'
        ? feed.source
        : 'trash';
    badGroupsCustomUrl.value = feed.custom_url ?? '';
  } catch {
    // Non-fatal
  }
}

async function saveBadGroups(): Promise<void> {
  savingBadGroups.value = true;
  try {
    const updated = await updateBadGroupsFeed({
      source: badGroupsSource.value,
      custom_url: badGroupsSource.value === 'custom' ? badGroupsCustomUrl.value.trim() || null : null,
      refresh: true,
    });
    badGroupsFeed.value = updated;
    if (updated.last_error) emit('error', `Blocklist sync warning: ${updated.last_error}`);
    else emit('notify', `Synced ${updated.groups.length} community bad release groups.`);
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to save bad-groups feed.');
  } finally {
    savingBadGroups.value = false;
  }
}

async function refreshBadGroups(): Promise<void> {
  refreshingBadGroups.value = true;
  try {
    const updated = await refreshBadGroupsFeed();
    badGroupsFeed.value = updated;
    if (updated.last_error) emit('error', `Blocklist sync warning: ${updated.last_error}`);
    else emit('notify', `Refreshed ${updated.groups.length} community bad release groups.`);
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to refresh bad-groups feed.');
  } finally {
    refreshingBadGroups.value = false;
  }
}

onMounted(() => {
  void loadBadGroups();
  void loadScoringSettings();
});
</script>

<template>
  <div class="space-y-5">
    <!-- External Profilarr / Recyclarr Push Card + Inline Scoped API Key -->
    <div class="plate border-accent/30">
      <div class="plate-header flex-wrap gap-2">
        <div class="flex items-center gap-2">
          <span class="micro-label">EXTERNAL PROFILARR / RECYCLARR PUSH ENDPOINTS</span>
          <span class="chip text-accent text-[10px]">*ARR V3 BRIDGE</span>
        </div>
      </div>
      <div class="plate-body space-y-4 text-xs">
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <div class="space-y-1.5 rounded-ui border border-border bg-bg p-3">
            <div class="flex items-center justify-between gap-2">
              <span class="font-semibold text-fg">Movies (Radarr v3)</span>
              <span class="chip text-[10px]">RADARR V3</span>
            </div>
            <div class="flex items-center gap-1.5">
              <input :value="radarrUrl" readonly class="field flex-1 font-mono text-base sm:text-xs" />
              <button type="button" class="btn btn-sm shrink-0" @click="copyUrl('radarr', radarrUrl)">
                <Check v-if="copiedKey === 'radarr'" class="h-3.5 w-3.5 text-ok" />
                <Copy v-else class="h-3.5 w-3.5" />
              </button>
            </div>
          </div>

          <div class="space-y-1.5 rounded-ui border border-border bg-bg p-3">
            <div class="flex items-center justify-between gap-2">
              <span class="font-semibold text-fg">TV &amp; Anime (Sonarr v3)</span>
              <span class="chip text-[10px]">SONARR V3</span>
            </div>
            <div class="flex items-center gap-1.5">
              <input :value="sonarrUrl" readonly class="field flex-1 font-mono text-base sm:text-xs" />
              <button type="button" class="btn btn-sm shrink-0" @click="copyUrl('sonarr', sonarrUrl)">
                <Check v-if="copiedKey === 'sonarr'" class="h-3.5 w-3.5 text-ok" />
                <Copy v-else class="h-3.5 w-3.5" />
              </button>
            </div>
          </div>
        </div>

        <!-- Inline Scoped API Key Generator -->
        <div class="rounded-ui border border-border bg-obi/40 p-3 space-y-2.5">
          <div class="flex flex-col sm:flex-row sm:items-end gap-2">
            <label class="block flex-1 space-y-1">
              <span class="micro-label">
                Quick-Create Scoped API Key (scopes: <code class="font-mono">library.view</code>, <code class="font-mono">system.settings</code>)
              </span>
              <input
                v-model="quickKeyName"
                type="text"
                placeholder="Profilarr"
                class="field text-base sm:text-xs"
                @keydown.enter.prevent="generateScopedApiKey"
              />
            </label>
            <button
              type="button"
              class="btn btn-sm btn-primary shrink-0"
              :disabled="generatingKey"
              @click="generateScopedApiKey"
            >
              <Loader2 v-if="generatingKey" class="h-3.5 w-3.5 animate-spin" />
              <Key v-else class="h-3.5 w-3.5" />
              <span>Generate API Key</span>
            </button>
          </div>

          <div
            v-if="generatedRawKey"
            role="status"
            class="rounded-ui border border-ok/50 bg-ok-soft p-3 space-y-2"
          >
            <div class="flex items-start justify-between gap-2">
              <div>
                <div class="font-semibold text-ok">API key "{{ generatedKeyName }}" created</div>
                <div class="text-[11px] text-muted">Copy this key now — it is shown only once.</div>
              </div>
              <button type="button" class="btn btn-sm" aria-label="Dismiss key" @click="generatedRawKey = null">
                <X class="h-3.5 w-3.5" />
              </button>
            </div>
            <div class="flex items-center gap-1.5">
              <code class="flex-1 min-w-0 break-all rounded-ui border border-border bg-bg px-2.5 py-1.5 font-mono text-xs select-all">
                {{ generatedRawKey }}
              </code>
              <button type="button" class="btn btn-sm shrink-0" @click="copyUrl('api-key', generatedRawKey)">
                <Check v-if="copiedKey === 'api-key'" class="h-3.5 w-3.5 text-ok" />
                <Copy v-else class="h-3.5 w-3.5" />
                <span>{{ copiedKey === 'api-key' ? 'Copied' : 'Copy' }}</span>
              </button>
            </div>
          </div>
        </div>
      </div>
    </div>

    <!-- Interactive Community Catalog Browser -->
    <div class="plate">
      <div class="plate-header flex-wrap gap-2">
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
          class="grid gap-2 sm:grid-cols-2 lg:grid-cols-3 max-h-72 overflow-y-auto pr-0.5"
        >
          <label
            v-for="entry in catalogEntries"
            :key="entry.download_url"
            class="flex items-center justify-between gap-2 rounded-ui border px-3 py-2 text-xs cursor-pointer transition-colors"
            :class="
              selectedUrls.includes(entry.download_url)
                ? 'border-accent bg-accent/10'
                : 'border-border bg-bg hover:border-border-strong'
            "
          >
            <div class="flex items-center gap-2 min-w-0">
              <input
                type="checkbox"
                :checked="selectedUrls.includes(entry.download_url)"
                class="accent-[var(--accent)]"
                @change="toggleUrl(entry.download_url)"
              />
              <span class="font-medium text-fg truncate">{{ entry.name }}</span>
            </div>
            <span v-if="entry.already_imported" class="chip text-ok text-[10px] shrink-0">IMPORTED</span>
          </label>
        </div>
      </div>
    </div>

    <!-- Saved Auto-Sync Sources & Direct Paste Import -->
    <div class="grid gap-5 lg:grid-cols-2">
      <!-- Saved Recurring Sync Sources -->
      <div class="plate">
        <div class="plate-header">
          <span class="micro-label">SAVED AUTO-SYNC SOURCES ({{ syncSources.length }})</span>
          <button type="button" class="btn btn-sm" @click="openAddSync">
            <Plus class="h-3.5 w-3.5" />
            <span>Add Source</span>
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
              class="flex flex-wrap items-center justify-between gap-2 px-3 py-2.5 text-xs"
              :class="{ 'opacity-65': !s.enabled }"
            >
              <div class="min-w-0 flex-1">
                <div class="flex flex-wrap items-center gap-1.5">
                  <span class="font-semibold text-fg">{{ s.name }}</span>
                  <span class="chip uppercase text-[10px]">{{ s.kind }}</span>
                  <span class="chip uppercase text-[10px]">{{ s.media_type }}</span>
                  <span v-if="!s.enabled" class="chip text-warn text-[10px]">PAUSED</span>
                </div>
                <div class="font-mono text-[11px] text-muted truncate">
                  {{ s.repo_url }} ({{ s.branch }}) · {{ s.last_synced_at ? formatRelative(s.last_synced_at) : 'Never synced' }}
                </div>
              </div>
              <div class="flex items-center gap-1 shrink-0">
                <button
                  type="button"
                  class="btn btn-sm"
                  :disabled="togglingId === String(s.id)"
                  @click="toggleSyncEnabled(s)"
                >
                  {{ s.enabled ? 'Pause' : 'Enable' }}
                </button>
                <button type="button" class="btn btn-sm" aria-label="Sync now" title="Sync now" @click="handleRunSync(s)">
                  <Play class="h-3.5 w-3.5" />
                </button>
                <button type="button" class="btn btn-sm btn-danger" aria-label="Delete source" title="Delete source" @click="deleteTarget = s">
                  <Trash2 class="h-3.5 w-3.5" />
                </button>
              </div>
            </div>
          </div>
        </div>
      </div>

      <!-- Direct Paste Import -->
      <div class="plate">
        <div class="plate-header">
          <span class="micro-label">DIRECT PASTE IMPORT</span>
        </div>
        <div class="plate-body space-y-2.5 text-xs">
          <p class="text-muted">
            Paste a single Profilarr YAML or TRaSH JSON Custom Format or Quality Profile to import immediately.
          </p>
          <div class="flex flex-wrap gap-2">
            <select v-model="importKind" class="field w-auto text-base sm:text-xs">
              <option value="profilarr">Profilarr YAML</option>
              <option value="trash">TRaSH JSON</option>
            </select>
            <select v-model="importMediaType" class="field w-auto text-base sm:text-xs">
              <option value="movie">Movies</option>
              <option value="series">TV Series</option>
              <option value="anime">Anime</option>
              <option value="any">Any</option>
            </select>
          </div>
          <textarea
            v-model="importPayload"
            rows="4"
            placeholder="Paste Profilarr YAML or TRaSH JSON payload here…"
            class="field w-full font-mono text-base sm:text-xs"
          />
          <button
            type="button"
            class="btn btn-sm btn-primary"
            :disabled="importingRaw || !importPayload.trim()"
            @click="handleImportRaw"
          >
            <Loader2 v-if="importingRaw" class="h-3.5 w-3.5 animate-spin" />
            <Upload v-else class="h-3.5 w-3.5" />
            <span>Import Payload</span>
          </button>
        </div>
      </div>
    </div>

    <!-- SeaDex Anime Scoring & Release Filtering -->
    <form class="plate" @submit.prevent="saveScoringSettings">
      <div class="plate-header flex-wrap gap-2">
        <div class="flex items-center gap-2">
          <Sparkles class="h-3.5 w-3.5 text-accent" />
          <span class="micro-label">SEADEX ANIME SCORING &amp; RELEASE FILTERING</span>
        </div>
        <button type="submit" class="btn btn-sm btn-primary" :disabled="savingScoring">
          <Loader2 v-if="savingScoring" class="h-3.5 w-3.5 animate-spin" />
          <Save v-else class="h-3.5 w-3.5" />
          <span>Save Scoring</span>
        </button>
      </div>
      <div class="plate-body space-y-3 text-xs">
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">SeaDex Best Bonus</span>
            <input
              v-model.number="scoringForm.seadex_best_bonus"
              type="number"
              class="field font-mono text-base sm:text-sm"
            />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">SeaDex Alt Bonus</span>
            <input
              v-model.number="scoringForm.seadex_preferred_bonus"
              type="number"
              class="field font-mono text-base sm:text-sm"
            />
          </label>
        </div>
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-2.5 pt-1">
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="scoringForm.seadex_enabled" type="checkbox" class="accent-[var(--accent)]" />
            <span>Enable SeaDex anime release scoring</span>
          </label>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="scoringForm.bad_groups_enabled" type="checkbox" class="accent-[var(--accent)]" />
            <span>Enable Community Bad Groups filter</span>
          </label>
        </div>
      </div>
    </form>

    <!-- Community Bad Release Groups Feed -->
    <div v-if="badGroupsFeed" class="plate">
      <div class="plate-header flex-wrap gap-2">
        <div class="flex items-center gap-2">
          <ShieldAlert class="h-3.5 w-3.5 text-accent" />
          <span class="micro-label">COMMUNITY BAD RELEASE GROUPS FEED</span>
          <span class="chip font-mono text-[10px]">{{ badGroupsFeed.groups.length }} groups</span>
        </div>
        <div class="flex items-center gap-1.5">
          <button type="button" class="btn btn-sm" @click="showBadGroupsList = !showBadGroupsList">
            {{ showBadGroupsList ? 'Hide List' : 'View Active Groups' }}
          </button>
          <button type="button" class="btn btn-sm" :disabled="refreshingBadGroups" @click="refreshBadGroups">
            <RefreshCw class="h-3.5 w-3.5" :class="{ 'animate-spin': refreshingBadGroups }" />
            <span>Refresh Now</span>
          </button>
        </div>
      </div>
      <div class="plate-body space-y-3 text-xs">
        <p class="text-muted">
          Feeds the "Auto-block known low-quality groups" toggle in Simple Lifecycle Mode across both live acquisition and the simulator.
        </p>
        <div class="flex flex-col sm:flex-row gap-2">
          <select v-model="badGroupsSource" class="field flex-1 text-base sm:text-xs">
            <option value="trash">TRaSH Guides (LQ + Bad Dual Groups)</option>
            <option value="dictionarry">Dictionarry / Profilarr Banned Groups</option>
            <option value="both">Both (TRaSH + Dictionarry Combined)</option>
            <option value="custom">Custom Raw URL</option>
          </select>
          <input
            v-if="badGroupsSource === 'custom'"
            v-model="badGroupsCustomUrl"
            type="url"
            placeholder="https://raw.githubusercontent.com/.../groups.txt"
            class="field flex-1 font-mono text-base sm:text-xs"
          />
          <button
            type="button"
            class="btn btn-sm btn-primary shrink-0"
            :disabled="savingBadGroups || (badGroupsSource === 'custom' && !badGroupsCustomUrl.trim())"
            @click="saveBadGroups"
          >
            <Loader2 v-if="savingBadGroups" class="h-3.5 w-3.5 animate-spin" />
            <span>Save &amp; Sync</span>
          </button>
        </div>

        <div class="flex flex-wrap items-center justify-between gap-2 text-[11px] text-muted">
          <span>
            {{
              badGroupsFeed.last_synced_at
                ? `Last synced ${formatRelative(badGroupsFeed.last_synced_at)}`
                : 'Using built-in seed until first sync'
            }}
          </span>
          <span v-if="badGroupsFeed.last_error" class="text-err">{{ badGroupsFeed.last_error }}</span>
        </div>

        <div v-if="showBadGroupsList" class="flex flex-wrap gap-1.5 rounded-ui border border-border bg-bg p-3 max-h-48 overflow-y-auto">
          <span v-for="g in badGroupsFeed.groups" :key="g" class="chip font-mono text-[10px]">
            {{ g }}
          </span>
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
        <div class="grid grid-cols-1 sm:grid-cols-3 gap-3">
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
