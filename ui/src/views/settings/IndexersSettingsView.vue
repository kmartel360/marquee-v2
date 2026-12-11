<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue';
import {
  CheckCircle2,
  FlaskConical,
  Loader2,
  Pencil,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  Save,
  Trash2,
} from 'lucide-vue-next';
import ConfirmModal from '@/components/common/ConfirmModal.vue';
import ArchitecturalModal from '@/components/primitives/ArchitecturalModal.vue';
import PageTabs from '@/components/primitives/PageTabs.vue';
import DelayProfileFormModal from '@/components/settings/DelayProfileFormModal.vue';
import IndexerFormModal from '@/components/settings/IndexerFormModal.vue';
import {
  deleteIndexer,
  getProwlarrConfig,
  listDownloadClients,
  listIndexers,
  resetIndexerHealth,
  runRssSync,
  runSearchSweep,
  saveProwlarrConfig,
  syncProwlarr,
  testIndexer,
  testProwlarr,
  type DownloadClientResponse,
  type IndexerResponse,
  type ProwlarrConfigResponse,
} from '@/api/acquisition';
import {
  createReleaseProfile,
  deleteDelayProfile,
  deleteReleaseProfile,
  listDelayProfiles,
  listReleaseProfiles,
  updateReleaseProfile,
  type DelayProfileResponse,
  type ReleaseProfileResponse,
} from '@/api/quality';
import {
  getAutomationSettings,
  putAutomationSettings,
  type AutomationSettingsDto,
} from '@/api/settings';
import { listTags, type TagResponse } from '@/api/tags';
import { ApiClientError } from '@/lib/api';
import { formatRelative } from '@/lib/format';

const activeTab = ref<'indexers' | 'prowlarr' | 'release' | 'delay' | 'automation'>('indexers');
const loading = ref(true);
const error = ref('');
const feedback = ref('');

const indexers = ref<IndexerResponse[]>([]);
const downloadClients = ref<DownloadClientResponse[]>([]);
const releaseProfiles = ref<ReleaseProfileResponse[]>([]);
const delayProfiles = ref<DelayProfileResponse[]>([]);
const tags = ref<TagResponse[]>([]);

const tagNameMap = computed<Record<string, string>>(() => {
  const map: Record<string, string> = {};
  for (const t of tags.value) map[String(t.id)] = t.name;
  return map;
});

// Prowlarr sync state
const prowlarrConfig = ref<ProwlarrConfigResponse | null>(null);
const prowlarrModalOpen = ref(false);
const prowlarrForm = reactive({
  base_url: 'http://prowlarr:9696',
  api_key: '',
  sync_indexers: true,
  sync_download_clients: false,
  tag_filter: '',
});
const savingProwlarr = ref(false);
const testingProwlarr = ref(false);
const syncingProwlarr = ref(false);

const prowlarrConfigured = computed(() =>
  Boolean(prowlarrConfig.value?.has_api_key || prowlarrConfig.value?.base_url?.trim()),
);

function openProwlarrModal(): void {
  if (prowlarrConfig.value) {
    prowlarrForm.base_url = prowlarrConfig.value.base_url || 'http://prowlarr:9696';
    prowlarrForm.sync_indexers = prowlarrConfig.value.sync_indexers;
    prowlarrForm.sync_download_clients = prowlarrConfig.value.sync_download_clients;
    prowlarrForm.tag_filter = prowlarrConfig.value.tag_filter || '';
  } else {
    prowlarrForm.base_url = 'http://prowlarr:9696';
    prowlarrForm.sync_indexers = true;
    prowlarrForm.sync_download_clients = false;
    prowlarrForm.tag_filter = '';
  }
  prowlarrForm.api_key = '';
  prowlarrModalOpen.value = true;
}

const testingId = ref<string | null>(null);
const idxModalOpen = ref(false);
const idxEditing = ref<IndexerResponse | null>(null);

const rpModalOpen = ref(false);
const rpEditId = ref<string | null>(null);
const savingRp = ref(false);
const rpForm = reactive({ name: '', enabled: true, requiredText: '', ignoredText: '' });

const dpModalOpen = ref(false);
const dpEditing = ref<DelayProfileResponse | null>(null);
const savingProtocolPref = ref(false);

const deleteTarget = ref<{ kind: 'indexer' | 'rp' | 'dp'; id: string; label: string } | null>(null);
const deleting = ref(false);

// Search & RSS automation settings (persisted via /api/v1/settings/automation)
const automationBase = ref<AutomationSettingsDto | null>(null);
const savingSearchAuto = ref(false);
const searchAuto = reactive({
  rss_sync_interval_minutes: 15,
  missing_upgrade_sweep_interval_minutes: 60,
  sweep_batch_size: 25,
  sweep_cooldown_hours: 24,
  max_auto_grabs_per_hour: 10,
  protocol_preference: 'none',
  auto_search_on_add: true,
  broadcast_pre_air_guard_enabled: true,
});

const tabs = computed(() => [
  { id: 'indexers', label: 'Indexers', count: indexers.value.length },
  { id: 'prowlarr', label: 'Prowlarr Sync' },
  { id: 'release', label: 'Release Profiles', count: releaseProfiles.value.length },
  { id: 'delay', label: 'Delay Profiles', count: delayProfiles.value.length },
  { id: 'automation', label: 'Search & Automation' },
]);

async function loadAll(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    const [idx, rp, dp, clients, prow, auto, tagList] = await Promise.all([
      listIndexers(),
      listReleaseProfiles(),
      listDelayProfiles(),
      listDownloadClients().catch(() => [] as DownloadClientResponse[]),
      getProwlarrConfig().catch(() => null),
      getAutomationSettings().catch(() => null),
      listTags().catch(() => [] as TagResponse[]),
    ]);
    indexers.value = idx;
    releaseProfiles.value = rp;
    delayProfiles.value = dp;
    downloadClients.value = clients;
    tags.value = tagList;
    if (prow) {
      prowlarrConfig.value = prow;
      if (prow.base_url) prowlarrForm.base_url = prow.base_url;
      prowlarrForm.sync_indexers = prow.sync_indexers;
      prowlarrForm.sync_download_clients = prow.sync_download_clients;
      prowlarrForm.tag_filter = prow.tag_filter;
    }
    if (auto) {
      automationBase.value = auto;
      searchAuto.rss_sync_interval_minutes = auto.rss_sync_interval_minutes;
      searchAuto.missing_upgrade_sweep_interval_minutes = auto.missing_upgrade_sweep_interval_minutes;
      searchAuto.sweep_batch_size = auto.sweep_batch_size;
      searchAuto.sweep_cooldown_hours = auto.sweep_cooldown_hours;
      searchAuto.max_auto_grabs_per_hour = auto.max_auto_grabs_per_hour;
      searchAuto.protocol_preference = auto.protocol_preference;
      searchAuto.auto_search_on_add = auto.auto_search_on_add;
      searchAuto.broadcast_pre_air_guard_enabled = auto.broadcast_pre_air_guard_enabled;
    }
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load indexer settings.';
  } finally {
    loading.value = false;
  }
}

async function handleSaveSearchAuto(): Promise<void> {
  savingSearchAuto.value = true;
  error.value = '';
  feedback.value = '';
  try {
    const current = automationBase.value ?? (await getAutomationSettings());
    const saved = await putAutomationSettings({
      ...current,
      rss_sync_interval_minutes: searchAuto.rss_sync_interval_minutes,
      missing_upgrade_sweep_interval_minutes: searchAuto.missing_upgrade_sweep_interval_minutes,
      sweep_batch_size: searchAuto.sweep_batch_size,
      sweep_cooldown_hours: searchAuto.sweep_cooldown_hours,
      max_auto_grabs_per_hour: searchAuto.max_auto_grabs_per_hour,
      protocol_preference: searchAuto.protocol_preference,
      auto_search_on_add: searchAuto.auto_search_on_add,
      broadcast_pre_air_guard_enabled: searchAuto.broadcast_pre_air_guard_enabled,
      cross_seed_api_key: null,
    });
    automationBase.value = saved;
    feedback.value = 'Search & RSS automation settings saved.';
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save search automation settings.';
  } finally {
    savingSearchAuto.value = false;
  }
}

async function handleSaveProtocolPreference(): Promise<void> {
  savingProtocolPref.value = true;
  error.value = '';
  feedback.value = '';
  try {
    const current = automationBase.value ?? (await getAutomationSettings());
    const saved = await putAutomationSettings({
      ...current,
      protocol_preference: searchAuto.protocol_preference,
      cross_seed_api_key: null,
    });
    automationBase.value = saved;
    feedback.value = 'Global protocol preference saved.';
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save protocol preference.';
  } finally {
    savingProtocolPref.value = false;
  }
}

async function handleResetHealth(i: IndexerResponse): Promise<void> {
  testingId.value = String(i.id);
  error.value = '';
  feedback.value = '';
  try {
    await resetIndexerHealth(String(i.id));
    feedback.value = `Reset health counters for "${i.name}".`;
    await loadAll();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : `Failed to reset health for "${i.name}".`;
  } finally {
    testingId.value = null;
  }
}

async function handleSaveProwlarr(): Promise<void> {
  savingProwlarr.value = true;
  error.value = '';
  feedback.value = '';
  try {
    const saved = await saveProwlarrConfig({
      base_url: prowlarrForm.base_url.trim(),
      api_key: prowlarrForm.api_key.trim() || null,
      sync_indexers: prowlarrForm.sync_indexers,
      sync_download_clients: prowlarrForm.sync_download_clients,
      tag_filter: prowlarrForm.tag_filter.trim(),
    });
    prowlarrConfig.value = saved;
    prowlarrForm.api_key = '';
    prowlarrModalOpen.value = false;
    feedback.value = 'Saved Prowlarr configuration.';
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save Prowlarr configuration.';
  } finally {
    savingProwlarr.value = false;
  }
}

async function handleTestProwlarr(useDraft = false): Promise<void> {
  testingProwlarr.value = true;
  error.value = '';
  feedback.value = '';
  try {
    const res = await testProwlarr(
      useDraft
        ? {
            base_url: prowlarrForm.base_url.trim() || null,
            api_key: prowlarrForm.api_key.trim() || null,
          }
        : {
            base_url: prowlarrConfig.value?.base_url?.trim() || null,
            api_key: null,
          },
    );
    feedback.value = `Connected to ${res.app_name || 'Prowlarr'} ${res.version || ''} (${res.indexer_count} indexers, ${res.download_client_count} download clients).`;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Prowlarr connection test failed.';
  } finally {
    testingProwlarr.value = false;
  }
}

async function handleSyncProwlarr(): Promise<void> {
  syncingProwlarr.value = true;
  error.value = '';
  feedback.value = '';
  try {
    const res = await syncProwlarr({
      base_url: prowlarrConfig.value?.base_url?.trim() || null,
      api_key: null,
      sync_indexers: prowlarrConfig.value?.sync_indexers ?? true,
      sync_download_clients: prowlarrConfig.value?.sync_download_clients ?? false,
    });
    feedback.value = `Prowlarr synced: +${res.indexers_created} new / ${res.indexers_updated} updated indexers, +${res.download_clients_created} new / ${res.download_clients_updated} updated clients.`;
    await loadAll();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Prowlarr sync failed.';
  } finally {
    syncingProwlarr.value = false;
  }
}

async function handleTestIndexer(i: IndexerResponse): Promise<void> {
  testingId.value = String(i.id);
  error.value = '';
  feedback.value = '';
  try {
    const caps = await testIndexer(String(i.id));
    feedback.value = `Indexer "${i.name}" OK (${caps.categories.length} categories).`;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : `Test failed for "${i.name}".`;
  } finally {
    testingId.value = null;
  }
}

async function triggerRss(): Promise<void> {
  try {
    const res = await runRssSync();
    feedback.value = `RSS Sync queued (job #${res.job_id}).`;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to queue RSS sync.';
  }
}

async function triggerSweep(): Promise<void> {
  try {
    const res = await runSearchSweep();
    feedback.value = `Wanted search sweep queued (job #${res.job_id}).`;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to queue sweep.';
  }
}

function openCreateRp(): void {
  rpEditId.value = null;
  rpForm.name = '';
  rpForm.enabled = true;
  rpForm.requiredText = '';
  rpForm.ignoredText = '';
  rpModalOpen.value = true;
}

function openEditRp(rp: ReleaseProfileResponse): void {
  rpEditId.value = String(rp.id);
  rpForm.name = rp.name;
  rpForm.enabled = rp.enabled;
  rpForm.requiredText = rp.required.join('\n');
  rpForm.ignoredText = rp.ignored.join('\n');
  rpModalOpen.value = true;
}

async function saveRp(): Promise<void> {
  if (!rpForm.name.trim()) return;
  savingRp.value = true;
  const split = (s: string) => s.split('\n').map((x) => x.trim()).filter(Boolean);
  const body = {
    name: rpForm.name.trim(),
    enabled: rpForm.enabled,
    required: split(rpForm.requiredText),
    ignored: split(rpForm.ignoredText),
  };
  try {
    if (rpEditId.value) await updateReleaseProfile(rpEditId.value, body);
    else await createReleaseProfile(body);
    rpModalOpen.value = false;
    await loadAll();
  } finally {
    savingRp.value = false;
  }
}

function openCreateDp(): void {
  dpEditing.value = null;
  dpModalOpen.value = true;
}

function openEditDp(dp: DelayProfileResponse): void {
  dpEditing.value = dp;
  dpModalOpen.value = true;
}

function onDpSaved(message: string): void {
  feedback.value = message;
  void loadAll();
}

function formatDelayProfileSummary(dp: DelayProfileResponse): string {
  const parts: string[] = [];
  if (dp.preferred_protocol === 'usenet') {
    parts.push(
      dp.fallback_protocol_delay_mins > 0
        ? `Prefer Usenet (${dp.fallback_protocol_delay_mins}m fallback)`
        : 'Prefer Usenet',
    );
  } else if (dp.preferred_protocol === 'torrent') {
    parts.push(
      dp.fallback_protocol_delay_mins > 0
        ? `Prefer Torrent (${dp.fallback_protocol_delay_mins}m fallback)`
        : 'Prefer Torrent',
    );
  } else {
    parts.push('Best Score Only');
  }

  if (dp.usenet_delay_mins === dp.torrent_delay_mins) {
    parts.push(dp.usenet_delay_mins > 0 ? `Quality wait ${dp.usenet_delay_mins}m` : 'Immediate grab');
  } else {
    parts.push(`Usenet ${dp.usenet_delay_mins}m · Torrent ${dp.torrent_delay_mins}m`);
  }

  if (dp.bypass_if_highest_quality) parts.push('Cutoff bypass');
  if (dp.bypass_if_above_cf_score != null) parts.push(`CF ≥ ${dp.bypass_if_above_cf_score} bypass`);
  if (dp.min_usenet_age_mins > 0) parts.push(`Usenet age ${dp.min_usenet_age_mins}m`);
  return parts.join(' · ');
}

async function confirmDelete(): Promise<void> {
  if (!deleteTarget.value) return;
  deleting.value = true;
  try {
    const { kind, id } = deleteTarget.value;
    if (kind === 'indexer') await deleteIndexer(id);
    else if (kind === 'rp') await deleteReleaseProfile(id);
    else await deleteDelayProfile(id);
    deleteTarget.value = null;
    await loadAll();
  } finally {
    deleting.value = false;
  }
}

function indexerProtocolBadgeClass(protocol: string): string {
  const p = protocol.toLowerCase();
  if (p === 'torznab') return 'border-info/40 bg-info-soft text-info';
  if (p === 'newznab') return 'border-warn/40 bg-warn-soft text-warn';
  return 'border-ok/40 bg-ok-soft text-ok';
}

function indexerRowToneClass(idx: IndexerResponse): string {
  if (!idx.enabled) return 'border-l-2 border-l-muted/50 bg-bg/40 opacity-75';
  if (idx.consecutive_failures > 0 || idx.last_error) return 'border-l-2 border-l-[var(--err)]';
  return 'border-l-2 border-l-[var(--ok)]';
}

onMounted(() => void loadAll());
</script>

<template>
  <div class="space-y-4 max-w-5xl min-w-0">
    <p class="text-sm text-muted">
      Configure Newznab/Torznab indexers, required/ignored release profiles, and protocol delay profiles.
    </p>

    <PageTabs v-model="activeTab" :tabs="tabs" aria-label="Indexers sections" />

    <div
      v-if="feedback"
      class="flex items-center gap-2 border border-ok/40 bg-ok-soft text-ok px-3.5 py-2 rounded-ui text-xs font-mono"
      role="status"
    >
      <CheckCircle2 class="h-4 w-4 shrink-0" />
      <span>{{ feedback }}</span>
    </div>
    <p v-if="error" class="alert alert-err" role="alert">{{ error }}</p>

    <div v-if="loading" class="py-12 text-center text-xs font-mono text-muted">Loading indexers…</div>

    <section v-else-if="activeTab === 'indexers'" class="space-y-3">
      <div class="flex flex-wrap items-center justify-between gap-2">
        <div class="flex items-center gap-2">
          <button type="button" class="btn btn-sm" @click="triggerRss">
            <Play class="h-3.5 w-3.5" />
            <span>Run RSS Sync</span>
          </button>
          <button type="button" class="btn btn-sm" @click="triggerSweep">
            <Play class="h-3.5 w-3.5" />
            <span>Run Wanted Sweep</span>
          </button>
        </div>
        <button type="button" class="btn btn-primary" @click="idxEditing = null; idxModalOpen = true">
          <Plus class="h-3.5 w-3.5" />
          <span>Add Indexer</span>
        </button>
      </div>

      <div
        v-if="indexers.length === 0"
        class="border border-dashed border-border rounded-ui py-10 text-center text-sm text-muted"
      >
        No indexers configured yet.
      </div>
      <div v-else class="divide-y divide-border border border-border rounded-ui bg-card overflow-hidden">
        <div
          v-for="idx in indexers"
          :key="String(idx.id)"
          class="p-3.5 flex flex-col sm:flex-row sm:items-center justify-between gap-2 min-w-0 transition-colors"
          :class="indexerRowToneClass(idx)"
        >
          <div class="min-w-0 space-y-1">
            <div class="flex flex-wrap items-center gap-1.5">
              <span class="text-sm font-semibold text-fg">{{ idx.name }}</span>
              <span
                class="inline-flex items-center gap-1 px-1.5 py-0.5 font-mono text-[10px] font-semibold uppercase border rounded-chip"
                :class="
                  idx.enabled
                    ? 'border-ok/40 bg-ok-soft text-ok'
                    : 'border-warn/40 bg-warn-soft text-warn'
                "
              >
                <span
                  class="h-1.5 w-1.5 rounded-full"
                  :class="idx.enabled ? 'bg-[var(--ok)]' : 'bg-[var(--warn)]'"
                />
                <span>{{ idx.enabled ? 'Enabled' : 'Disabled' }}</span>
              </span>
              <span
                class="px-1.5 py-0.5 font-mono text-[10px] font-semibold uppercase border rounded-chip"
                :class="indexerProtocolBadgeClass(idx.protocol)"
              >
                {{ idx.protocol }}
              </span>
              <span
                v-if="idx.source === 'prowlarr'"
                class="inline-flex items-center gap-1 px-1.5 py-0.5 font-mono text-[10px] font-semibold uppercase border border-accent/40 bg-accent-soft text-accent rounded-chip"
                title="Synced automatically from Prowlarr"
              >
                <RefreshCw class="h-2.5 w-2.5" />
                <span>Prowlarr Sync</span>
              </span>
              <span
                v-else
                class="px-1.5 py-0.5 font-mono text-[10px] uppercase border border-border bg-chip text-muted rounded-chip"
                title="Added manually in Marquee"
              >
                Manual
              </span>
            </div>
            <div class="font-mono text-xs text-muted break-all">{{ idx.base_url }}</div>
            <div class="flex flex-wrap items-center gap-2 font-mono text-[11px] text-muted">
              <span>Priority {{ idx.priority }}</span>
              <span v-if="idx.avg_response_ms">· {{ idx.avg_response_ms }}ms avg</span>
              <span v-if="idx.consecutive_failures > 0" class="text-warn">
                · {{ idx.consecutive_failures }} consecutive failure(s)
              </span>
            </div>
            <div v-if="idx.tag_ids?.length > 0" class="flex flex-wrap gap-1 pt-0.5">
              <span
                v-for="tid in idx.tag_ids"
                :key="String(tid)"
                class="px-1.5 py-0.5 font-mono text-[10px] border border-border bg-bg text-muted rounded-chip"
              >
                #{{ tagNameMap[String(tid)] ?? tid }}
              </span>
            </div>
            <div v-if="idx.last_error" class="font-mono text-[11px] text-err break-words">{{ idx.last_error }}</div>
          </div>

          <div class="flex items-center gap-1.5 shrink-0">
            <button
              v-if="idx.consecutive_failures > 0 || idx.last_error || idx.backoff_until"
              type="button"
              class="btn btn-sm"
              title="Reset health & backoff"
              :disabled="testingId === String(idx.id)"
              @click="handleResetHealth(idx)"
            >
              <RotateCcw class="h-3.5 w-3.5" />
              <span>Reset</span>
            </button>
            <button
              type="button"
              class="btn btn-sm"
              :disabled="testingId === String(idx.id)"
              @click="handleTestIndexer(idx)"
            >
              <Loader2 v-if="testingId === String(idx.id)" class="h-3.5 w-3.5 animate-spin" />
              <FlaskConical v-else class="h-3.5 w-3.5" />
              <span>Test</span>
            </button>
            <button type="button" class="btn btn-sm" @click="idxEditing = idx; idxModalOpen = true">
              <Pencil class="h-3.5 w-3.5" />
            </button>
            <button
              type="button"
              class="btn btn-sm text-err"
              @click="deleteTarget = { kind: 'indexer', id: String(idx.id), label: idx.name }"
            >
              <Trash2 class="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      </div>
    </section>

    <section v-else-if="activeTab === 'prowlarr'" class="space-y-3">
      <div class="flex flex-wrap items-center justify-between gap-2">
        <p class="text-xs text-muted">
          Connect Prowlarr to import and keep your Torznab/Newznab indexers (and optionally download clients) synced into Marquee.
        </p>
        <button type="button" class="btn btn-primary shrink-0" @click="openProwlarrModal">
          <Pencil v-if="prowlarrConfigured" class="h-3.5 w-3.5" />
          <Plus v-else class="h-3.5 w-3.5" />
          <span>{{ prowlarrConfigured ? 'Edit Prowlarr' : 'Add Prowlarr' }}</span>
        </button>
      </div>

      <div
        v-if="!prowlarrConfigured"
        class="border border-dashed border-border rounded-ui py-10 text-center text-sm text-muted"
      >
        No Prowlarr service configured yet.
      </div>

      <div v-else class="border border-border rounded-ui bg-card">
        <div class="p-3.5 flex flex-col sm:flex-row sm:items-center justify-between gap-3 min-w-0">
          <div class="min-w-0 space-y-1">
            <div class="flex flex-wrap items-center gap-2">
              <span class="text-sm font-semibold text-fg">Prowlarr</span>
              <span
                v-if="prowlarrConfig?.has_api_key"
                class="px-1.5 py-0.5 font-mono text-[10px] uppercase bg-ok-soft text-ok rounded-chip"
              >
                API Key Saved
              </span>
              <span
                v-else
                class="px-1.5 py-0.5 font-mono text-[10px] uppercase bg-warn-soft text-warn rounded-chip"
              >
                API Key Missing
              </span>
              <span
                v-if="prowlarrConfig?.sync_indexers"
                class="px-1.5 py-0.5 font-mono text-[10px] uppercase border border-border bg-obi text-muted rounded-chip"
              >
                Indexers
              </span>
              <span
                v-if="prowlarrConfig?.sync_download_clients"
                class="px-1.5 py-0.5 font-mono text-[10px] uppercase border border-border bg-obi text-muted rounded-chip"
              >
                Download Clients
              </span>
              <span
                v-if="prowlarrConfig?.tag_filter"
                class="px-1.5 py-0.5 font-mono text-[10px] border border-border bg-obi text-muted rounded-chip"
              >
                Tag: {{ prowlarrConfig.tag_filter }}
              </span>
            </div>
            <div class="font-mono text-xs text-muted break-all">{{ prowlarrConfig?.base_url }}</div>
            <div class="font-mono text-[11px] text-muted">
              {{
                prowlarrConfig?.last_synced_at
                  ? `Last synced ${formatRelative(prowlarrConfig.last_synced_at)}`
                  : 'Not synced yet'
              }}
            </div>
          </div>

          <div class="flex flex-wrap items-center gap-1.5 shrink-0">
            <button
              type="button"
              class="btn btn-sm"
              :disabled="testingProwlarr || syncingProwlarr"
              @click="handleTestProwlarr(false)"
            >
              <Loader2 v-if="testingProwlarr" class="h-3.5 w-3.5 animate-spin" />
              <FlaskConical v-else class="h-3.5 w-3.5" />
              <span>Test</span>
            </button>
            <button
              type="button"
              class="btn btn-sm btn-primary"
              :disabled="syncingProwlarr || testingProwlarr || !prowlarrConfig?.has_api_key"
              @click="handleSyncProwlarr"
            >
              <Loader2 v-if="syncingProwlarr" class="h-3.5 w-3.5 animate-spin" />
              <RefreshCw v-else class="h-3.5 w-3.5" />
              <span>Sync Now</span>
            </button>
            <button type="button" class="btn btn-sm" title="Edit Prowlarr settings" @click="openProwlarrModal">
              <Pencil class="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      </div>
    </section>

    <section v-else-if="activeTab === 'release'" class="space-y-3">
      <div class="flex justify-end">
        <button type="button" class="btn btn-primary" @click="openCreateRp">
          <Plus class="h-3.5 w-3.5" />
          <span>Add Release Profile</span>
        </button>
      </div>
      <div class="divide-y divide-border border border-border rounded-ui bg-card">
        <div v-if="releaseProfiles.length === 0" class="py-10 text-center text-xs font-mono text-muted">
          No release profiles configured.
        </div>
        <div v-for="rp in releaseProfiles" :key="String(rp.id)" class="p-3.5 flex items-center justify-between gap-2">
          <div class="min-w-0">
            <div class="text-sm font-semibold text-fg">{{ rp.name }}</div>
            <div class="font-mono text-xs text-muted">{{ rp.required.length }} required · {{ rp.ignored.length }} ignored</div>
          </div>
          <div class="flex items-center gap-1.5 shrink-0">
            <button type="button" class="btn btn-sm" @click="openEditRp(rp)">
              <Pencil class="h-3.5 w-3.5" />
            </button>
            <button type="button" class="btn btn-sm text-err" @click="deleteTarget = { kind: 'rp', id: String(rp.id), label: rp.name }">
              <Trash2 class="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      </div>
    </section>

    <section v-else-if="activeTab === 'delay'" class="space-y-4">
      <!-- Global Hybrid Protocol Preference (v1 parity) -->
      <div class="border border-border bg-card rounded-ui overflow-hidden">
        <header class="border-b border-border bg-obi px-4 py-2.5">
          <span class="micro-label">GLOBAL HYBRID PROTOCOL PREFERENCE</span>
        </header>
        <div class="p-4 space-y-3">
          <p class="text-xs text-muted">
            Controls how Usenet and Torrent releases are prioritized globally during candidate ranking, and whether your tag-scoped Delay Profiles below decide protocol preference.
          </p>

          <div class="flex flex-col sm:flex-row sm:items-center gap-2">
            <select
              v-model="searchAuto.protocol_preference"
              aria-label="Global Hybrid Protocol Preference"
              class="field text-base sm:text-sm sm:max-w-md"
            >
              <option value="none">Score Only — Defer to Delay Profiles (Recommended)</option>
              <option value="prefer_usenet">Usenet First — Global Override</option>
              <option value="prefer_torrent">Torrent First — Global Override</option>
            </select>
            <button
              type="button"
              class="btn btn-primary shrink-0 self-start sm:self-auto"
              :disabled="savingProtocolPref"
              @click="handleSaveProtocolPreference"
            >
              <Loader2 v-if="savingProtocolPref" class="h-3.5 w-3.5 animate-spin" />
              <Save v-else class="h-3.5 w-3.5" />
              <span>Save Preference</span>
            </button>
          </div>

          <div class="grid grid-cols-1 lg:grid-cols-3 gap-2 text-xs">
            <button
              type="button"
              class="border p-3 text-left rounded-ui transition-colors cursor-pointer"
              :class="
                searchAuto.protocol_preference === 'none'
                  ? 'border-accent bg-accent-soft'
                  : 'border-border bg-bg hover:border-border-strong'
              "
              @click="searchAuto.protocol_preference = 'none'"
            >
              <div class="font-semibold text-fg">Score Only — Defer to Delay Profiles</div>
              <p class="mt-1 text-muted leading-relaxed">
                Ranks releases strictly by Quality Tier and Custom Format Score, letting each item's matching Delay Profile below control preferred protocol and wait timers.
              </p>
            </button>
            <button
              type="button"
              class="border p-3 text-left rounded-ui transition-colors cursor-pointer"
              :class="
                searchAuto.protocol_preference === 'prefer_usenet'
                  ? 'border-accent bg-accent-soft'
                  : 'border-border bg-bg hover:border-border-strong'
              "
              @click="searchAuto.protocol_preference = 'prefer_usenet'"
            >
              <div class="font-semibold text-fg">Usenet First — Global Override</div>
              <p class="mt-1 text-muted leading-relaxed">
                Always prioritizes Usenet releases over Torrents across all libraries, overriding the Preferred Protocol in Delay Profiles. Falls back to Torrents if no Usenet release qualifies.
              </p>
            </button>
            <button
              type="button"
              class="border p-3 text-left rounded-ui transition-colors cursor-pointer"
              :class="
                searchAuto.protocol_preference === 'prefer_torrent'
                  ? 'border-accent bg-accent-soft'
                  : 'border-border bg-bg hover:border-border-strong'
              "
              @click="searchAuto.protocol_preference = 'prefer_torrent'"
            >
              <div class="font-semibold text-fg">Torrent First — Global Override</div>
              <p class="mt-1 text-muted leading-relaxed">
                Always prioritizes Torrent releases over Usenet across all libraries, overriding the Preferred Protocol in Delay Profiles. Falls back to Usenet if no Torrent release qualifies.
              </p>
            </button>
          </div>

          <p
            v-if="searchAuto.protocol_preference !== 'none'"
            class="border border-warn/40 bg-warn-soft px-3 py-2 text-xs text-warn rounded-ui"
          >
            Note: A non-default global protocol preference overrides per-profile protocol priority below during automatic RSS grabs.
          </p>
        </div>
      </div>

      <!-- Delay Profiles Box List -->
      <div class="flex flex-wrap items-center justify-between gap-2">
        <p class="text-xs text-muted">
          Applied automatically during RSS Sync. Manual interactive and automatic searches always grab immediately.
        </p>
        <button type="button" class="btn btn-primary shrink-0" @click="openCreateDp">
          <Plus class="h-3.5 w-3.5" />
          <span>Add Delay Profile</span>
        </button>
      </div>

      <div class="divide-y divide-border border border-border rounded-ui bg-card">
        <div v-if="delayProfiles.length === 0" class="py-10 text-center text-xs font-mono text-muted">
          No delay profiles configured.
        </div>
        <div
          v-for="dp in delayProfiles"
          :key="String(dp.id)"
          class="p-3.5 flex flex-col sm:flex-row sm:items-center justify-between gap-2 min-w-0"
          :class="!dp.enabled ? 'opacity-65' : ''"
        >
          <div class="min-w-0 space-y-1">
            <div class="flex flex-wrap items-center gap-2">
              <span class="text-sm font-semibold text-fg">{{ dp.name }}</span>
              <span
                v-if="dp.is_default"
                class="px-1.5 py-0.5 font-mono text-[10px] uppercase border border-accent/40 bg-accent-soft text-accent rounded-chip"
              >
                Default
              </span>
              <span
                v-if="!dp.enabled"
                class="px-1.5 py-0.5 font-mono text-[10px] uppercase bg-warn-soft text-warn rounded-chip"
              >
                Disabled
              </span>
              <span class="px-1.5 py-0.5 font-mono text-[10px] border border-border bg-obi text-muted rounded-chip tabular-nums">
                Priority {{ dp.priority }}
              </span>
            </div>
            <div class="font-mono text-xs text-muted tabular-nums">
              {{ formatDelayProfileSummary(dp) }}
            </div>
            <div v-if="dp.tag_ids.length > 0" class="flex flex-wrap gap-1 pt-0.5">
              <span
                v-for="tid in dp.tag_ids"
                :key="String(tid)"
                class="px-1.5 py-0.5 font-mono text-[10px] border border-border bg-bg text-fg rounded-chip"
              >
                #{{ tagNameMap[String(tid)] ?? tid }}
              </span>
            </div>
          </div>
          <div class="flex items-center gap-1.5 shrink-0">
            <button type="button" class="btn btn-sm" @click="openEditDp(dp)">
              <Pencil class="h-3.5 w-3.5" />
            </button>
            <button
              v-if="!dp.is_default"
              type="button"
              class="btn btn-sm text-err"
              @click="deleteTarget = { kind: 'dp', id: String(dp.id), label: dp.name }"
            >
              <Trash2 class="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      </div>
    </section>

    <form
      v-else
      class="border border-border bg-card rounded-ui overflow-hidden"
      @submit.prevent="handleSaveSearchAuto"
    >
      <header class="border-b border-border bg-obi px-4 py-2.5">
        <span class="micro-label">RSS SYNC, SWEEP CADENCE &amp; SEARCH RULES</span>
      </header>
      <div class="p-4 space-y-4">
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">RSS Sync Interval (min)</span>
            <input v-model.number="searchAuto.rss_sync_interval_minutes" type="number" min="5" class="field font-mono text-base sm:text-sm" />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Missing / Upgrade Sweep (min)</span>
            <input v-model.number="searchAuto.missing_upgrade_sweep_interval_minutes" type="number" min="15" class="field font-mono text-base sm:text-sm" />
          </label>
        </div>

        <div class="grid grid-cols-1 sm:grid-cols-3 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Sweep Batch Size</span>
            <input v-model.number="searchAuto.sweep_batch_size" type="number" min="1" class="field font-mono text-base sm:text-sm" />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Sweep Cooldown (hrs)</span>
            <input v-model.number="searchAuto.sweep_cooldown_hours" type="number" min="1" class="field font-mono text-base sm:text-sm" />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Max Auto-Grabs / Hr</span>
            <input v-model.number="searchAuto.max_auto_grabs_per_hour" type="number" min="1" class="field font-mono text-base sm:text-sm" />
          </label>
        </div>

        <div class="grid grid-cols-1 sm:grid-cols-2 gap-2.5 pt-2 border-t border-border">
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="searchAuto.auto_search_on_add" type="checkbox" class="accent-[var(--accent)]" />
            <span>Automatically search when adding new titles</span>
          </label>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="searchAuto.broadcast_pre_air_guard_enabled" type="checkbox" class="accent-[var(--accent)]" />
            <span>Guard against pre-air fake releases</span>
          </label>
        </div>
      </div>
      <footer class="border-t border-border bg-obi px-4 py-2.5 flex justify-end">
        <button type="submit" class="btn btn-primary" :disabled="savingSearchAuto">
          <Loader2 v-if="savingSearchAuto" class="h-3.5 w-3.5 animate-spin" />
          <Save v-else class="h-3.5 w-3.5" />
          <span>Save Search Automation</span>
        </button>
      </footer>
    </form>

    <IndexerFormModal
      :open="idxModalOpen"
      :editing="idxEditing"
      :download-clients="downloadClients"
      :tags="tags"
      @close="idxModalOpen = false"
      @saved="loadAll()"
    />

    <ArchitecturalModal
      :open="rpModalOpen"
      :title="rpEditId ? 'Edit Release Profile' : 'Add Release Profile'"
      size="md"
      :busy="savingRp"
      @close="rpModalOpen = false"
    >
      <form class="space-y-3" @submit.prevent="saveRp">
        <label class="block space-y-1">
          <span class="micro-label">Name</span>
          <input v-model="rpForm.name" type="text" class="field text-base sm:text-sm" required />
        </label>
        <label class="block space-y-1">
          <span class="micro-label">Must Contain (one pattern per line)</span>
          <textarea v-model="rpForm.requiredText" rows="3" class="field font-mono text-base sm:text-sm" />
        </label>
        <label class="block space-y-1">
          <span class="micro-label">Must Not Contain (one pattern per line)</span>
          <textarea v-model="rpForm.ignoredText" rows="3" class="field font-mono text-base sm:text-sm" />
        </label>
      </form>
      <template #footer>
        <button type="button" class="btn" @click="rpModalOpen = false">Cancel</button>
        <button type="button" class="btn btn-primary" :disabled="savingRp" @click="saveRp">Save</button>
      </template>
    </ArchitecturalModal>

    <DelayProfileFormModal
      :open="dpModalOpen"
      :editing="dpEditing"
      :tags="tags"
      @close="dpModalOpen = false"
      @saved="onDpSaved"
    />

    <ArchitecturalModal
      :open="prowlarrModalOpen"
      :title="prowlarrConfigured ? 'Edit Prowlarr Sync' : 'Add Prowlarr Sync'"
      size="md"
      :busy="savingProwlarr"
      @close="prowlarrModalOpen = false"
    >
      <form class="space-y-3" @submit.prevent="handleSaveProwlarr">
        <label class="block space-y-1">
          <span class="micro-label">Prowlarr Base URL</span>
          <input
            v-model="prowlarrForm.base_url"
            type="url"
            placeholder="http://prowlarr:9696"
            class="field font-mono text-base sm:text-sm"
            required
          />
        </label>
        <label class="block space-y-1">
          <span class="micro-label">
            API Key {{ prowlarrConfig?.has_api_key ? '(leave blank to keep saved)' : '' }}
          </span>
          <input
            v-model="prowlarrForm.api_key"
            type="password"
            autocomplete="off"
            :placeholder="prowlarrConfig?.has_api_key ? '••••••••' : 'Enter Prowlarr API key'"
            class="field font-mono text-base sm:text-sm"
          />
        </label>
        <label class="block space-y-1">
          <span class="micro-label">Tag Filter (optional)</span>
          <input
            v-model="prowlarrForm.tag_filter"
            type="text"
            placeholder="e.g. marquee"
            class="field font-mono text-base sm:text-sm"
          />
        </label>
        <div class="flex flex-wrap gap-4 pt-1">
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="prowlarrForm.sync_indexers" type="checkbox" class="accent-[var(--accent)]" />
            <span>Sync Indexers</span>
          </label>
          <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
            <input v-model="prowlarrForm.sync_download_clients" type="checkbox" class="accent-[var(--accent)]" />
            <span>Sync Download Clients</span>
          </label>
        </div>
      </form>
      <template #footer>
        <button
          type="button"
          class="btn mr-auto"
          :disabled="testingProwlarr || savingProwlarr"
          @click="handleTestProwlarr(true)"
        >
          <Loader2 v-if="testingProwlarr" class="h-3.5 w-3.5 animate-spin" />
          <FlaskConical v-else class="h-3.5 w-3.5" />
          <span>Test</span>
        </button>
        <button type="button" class="btn" @click="prowlarrModalOpen = false">Cancel</button>
        <button type="button" class="btn btn-primary" :disabled="savingProwlarr" @click="handleSaveProwlarr">
          <Loader2 v-if="savingProwlarr" class="h-3.5 w-3.5 animate-spin" />
          <Save v-else class="h-3.5 w-3.5" />
          <span>Save</span>
        </button>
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
