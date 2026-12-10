<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue';
import { CheckCircle2, FlaskConical, Loader2, Pencil, Play, Plus, Trash2 } from 'lucide-vue-next';
import ConfirmModal from '@/components/common/ConfirmModal.vue';
import ArchitecturalModal from '@/components/primitives/ArchitecturalModal.vue';
import PageTabs from '@/components/primitives/PageTabs.vue';
import IndexerFormModal from '@/components/settings/IndexerFormModal.vue';
import {
  deleteIndexer,
  listIndexers,
  runRssSync,
  runSearchSweep,
  testIndexer,
  type IndexerResponse,
} from '@/api/acquisition';
import {
  createDelayProfile,
  createReleaseProfile,
  deleteDelayProfile,
  deleteReleaseProfile,
  listDelayProfiles,
  listReleaseProfiles,
  updateDelayProfile,
  updateReleaseProfile,
  type DelayProfileResponse,
  type ReleaseProfileResponse,
} from '@/api/quality';
import { ApiClientError } from '@/lib/api';

const activeTab = ref<'indexers' | 'release' | 'delay'>('indexers');
const loading = ref(true);
const error = ref('');
const feedback = ref('');

const indexers = ref<IndexerResponse[]>([]);
const releaseProfiles = ref<ReleaseProfileResponse[]>([]);
const delayProfiles = ref<DelayProfileResponse[]>([]);

const testingId = ref<string | null>(null);
const idxModalOpen = ref(false);
const idxEditing = ref<IndexerResponse | null>(null);

const rpModalOpen = ref(false);
const rpEditId = ref<string | null>(null);
const savingRp = ref(false);
const rpForm = reactive({ name: '', enabled: true, requiredText: '', ignoredText: '' });

const dpModalOpen = ref(false);
const dpEditId = ref<string | null>(null);
const savingDp = ref(false);
const dpForm = reactive({
  name: '',
  enabled: true,
  preferred_protocol: 'usenet' as 'usenet' | 'torrent' | 'none',
  usenet_delay_mins: 0,
  torrent_delay_mins: 0,
  bypass_if_highest_quality: true,
});

const deleteTarget = ref<{ kind: 'indexer' | 'rp' | 'dp'; id: string; label: string } | null>(null);
const deleting = ref(false);

const tabs = computed(() => [
  { id: 'indexers', label: 'Indexers', count: indexers.value.length },
  { id: 'release', label: 'Release Profiles', count: releaseProfiles.value.length },
  { id: 'delay', label: 'Delay Profiles', count: delayProfiles.value.length },
]);

async function loadAll(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    const [idx, rp, dp] = await Promise.all([
      listIndexers(),
      listReleaseProfiles(),
      listDelayProfiles(),
    ]);
    indexers.value = idx;
    releaseProfiles.value = rp;
    delayProfiles.value = dp;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load indexer settings.';
  } finally {
    loading.value = false;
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
  dpEditId.value = null;
  dpForm.name = '';
  dpForm.enabled = true;
  dpForm.preferred_protocol = 'usenet';
  dpForm.usenet_delay_mins = 0;
  dpForm.torrent_delay_mins = 0;
  dpForm.bypass_if_highest_quality = true;
  dpModalOpen.value = true;
}

function openEditDp(dp: DelayProfileResponse): void {
  dpEditId.value = String(dp.id);
  dpForm.name = dp.name;
  dpForm.enabled = dp.enabled;
  dpForm.preferred_protocol = dp.preferred_protocol;
  dpForm.usenet_delay_mins = dp.usenet_delay_mins;
  dpForm.torrent_delay_mins = dp.torrent_delay_mins;
  dpForm.bypass_if_highest_quality = dp.bypass_if_highest_quality;
  dpModalOpen.value = true;
}

async function saveDp(): Promise<void> {
  if (!dpForm.name.trim()) return;
  savingDp.value = true;
  const body = {
    name: dpForm.name.trim(),
    enabled: dpForm.enabled,
    preferred_protocol: dpForm.preferred_protocol,
    usenet_delay_mins: dpForm.usenet_delay_mins,
    torrent_delay_mins: dpForm.torrent_delay_mins,
    bypass_if_highest_quality: dpForm.bypass_if_highest_quality,
  };
  try {
    if (dpEditId.value) await updateDelayProfile(dpEditId.value, body);
    else await createDelayProfile(body);
    dpModalOpen.value = false;
    await loadAll();
  } finally {
    savingDp.value = false;
  }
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
      <div v-else class="divide-y divide-border border border-border rounded-ui bg-card">
        <div
          v-for="idx in indexers"
          :key="String(idx.id)"
          class="p-3.5 flex flex-col sm:flex-row sm:items-center justify-between gap-2 min-w-0"
        >
          <div class="min-w-0 space-y-0.5">
            <div class="flex flex-wrap items-center gap-2">
              <span class="text-sm font-semibold text-fg">{{ idx.name }}</span>
              <span class="px-1.5 py-0.5 font-mono text-[10px] uppercase border border-border bg-obi text-muted rounded-chip">
                {{ idx.protocol }}
              </span>
              <span v-if="!idx.enabled" class="px-1.5 py-0.5 font-mono text-[10px] bg-warn-soft text-warn rounded-chip">
                Disabled
              </span>
            </div>
            <div class="font-mono text-xs text-muted break-all">{{ idx.base_url }}</div>
            <div v-if="idx.last_error" class="font-mono text-[11px] text-err break-words">{{ idx.last_error }}</div>
          </div>

          <div class="flex items-center gap-1.5 shrink-0">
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

    <section v-else class="space-y-3">
      <div class="flex justify-end">
        <button type="button" class="btn btn-primary" @click="openCreateDp">
          <Plus class="h-3.5 w-3.5" />
          <span>Add Delay Profile</span>
        </button>
      </div>
      <div class="divide-y divide-border border border-border rounded-ui bg-card">
        <div v-if="delayProfiles.length === 0" class="py-10 text-center text-xs font-mono text-muted">
          No delay profiles configured.
        </div>
        <div v-for="dp in delayProfiles" :key="String(dp.id)" class="p-3.5 flex items-center justify-between gap-2">
          <div class="min-w-0">
            <div class="text-sm font-semibold text-fg">{{ dp.name }}</div>
            <div class="font-mono text-xs text-muted tabular-nums">
              Prefer {{ dp.preferred_protocol }} · Usenet {{ dp.usenet_delay_mins }}m · Torrent {{ dp.torrent_delay_mins }}m
            </div>
          </div>
          <div class="flex items-center gap-1.5 shrink-0">
            <button type="button" class="btn btn-sm" @click="openEditDp(dp)">
              <Pencil class="h-3.5 w-3.5" />
            </button>
            <button type="button" class="btn btn-sm text-err" @click="deleteTarget = { kind: 'dp', id: String(dp.id), label: dp.name }">
              <Trash2 class="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      </div>
    </section>

    <IndexerFormModal
      :open="idxModalOpen"
      :editing="idxEditing"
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

    <ArchitecturalModal
      :open="dpModalOpen"
      :title="dpEditId ? 'Edit Delay Profile' : 'Add Delay Profile'"
      size="md"
      :busy="savingDp"
      @close="dpModalOpen = false"
    >
      <form class="space-y-3" @submit.prevent="saveDp">
        <label class="block space-y-1">
          <span class="micro-label">Name</span>
          <input v-model="dpForm.name" type="text" class="field text-base sm:text-sm" required />
        </label>
        <label class="block space-y-1">
          <span class="micro-label">Preferred Protocol</span>
          <select v-model="dpForm.preferred_protocol" class="field text-base sm:text-sm">
            <option value="usenet">Usenet</option>
            <option value="torrent">Torrent</option>
            <option value="none">None</option>
          </select>
        </label>
        <div class="grid grid-cols-2 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Usenet Delay (min)</span>
            <input v-model.number="dpForm.usenet_delay_mins" type="number" min="0" class="field font-mono text-base sm:text-sm" />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Torrent Delay (min)</span>
            <input v-model.number="dpForm.torrent_delay_mins" type="number" min="0" class="field font-mono text-base sm:text-sm" />
          </label>
        </div>
        <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
          <input v-model="dpForm.bypass_if_highest_quality" type="checkbox" class="accent-[var(--accent)]" />
          <span>Bypass delay if release meets highest quality</span>
        </label>
      </form>
      <template #footer>
        <button type="button" class="btn" @click="dpModalOpen = false">Cancel</button>
        <button type="button" class="btn btn-primary" :disabled="savingDp" @click="saveDp">Save</button>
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
