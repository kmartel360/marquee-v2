<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue';
import {
  AlertTriangle,
  ArrowDown,
  ArrowRight,
  ArrowUp,
  CheckCircle2,
  FolderGit2,
  Loader2,
  Pencil,
  Play,
  Plus,
  Power,
  RefreshCw,
  Save,
  Trash2,
} from 'lucide-vue-next';
import ConfirmModal from '@/components/common/ConfirmModal.vue';
import PageTabs from '@/components/primitives/PageTabs.vue';
import RoutingRuleFormModal from '@/components/settings/RoutingRuleFormModal.vue';
import { listLibraries, type LibraryResponse } from '@/api/libraries';
import { listGenres, type GenreResponse, type MediaType } from '@/api/media';
import { listQualityProfiles, type QualityProfileResponse } from '@/api/quality';
import { qualityProfileOptionLabel } from '@/lib/quality';
import {
  applyRoutingReconcile,
  deleteRoutingRule,
  evaluateRouting,
  getVersionsSettings,
  listRoutingRules,
  previewRoutingReconcile,
  reorderRoutingRules,
  updateRoutingRule,
  updateVersionsSettings,
  type EvaluateRoutingResponse,
  type HdrMatchMode,
  type MoveCollisionActionBody,
  type ReconcileApplyItemBody,
  type ReconcileItemPreviewResponse,
  type RoutingRuleResponse,
  type RoutingStage,
  type VersionFolderLayout,
} from '@/api/routing';
import { listTags, type TagResponse } from '@/api/tags';
import { updateTarget } from '@/api/targets';
import { ApiClientError } from '@/lib/api';
import { formatBytes } from '@/lib/format';
import { useAuthStore } from '@/stores/auth';
import { useJobsStore } from '@/stores/jobs';

const auth = useAuthStore();
const jobsStore = useJobsStore();

const canEditSettings = computed(() => auth.hasPermission('system.settings'));
const canManage = computed(() => auth.hasPermission('library.manage'));
const canDelete = computed(() => auth.hasPermission('library.delete'));

const activeTab = ref<'rules' | 'simulator' | 'reconcile'>('rules');
const loading = ref(true);
const error = ref('');
const feedback = ref('');

const libraries = ref<LibraryResponse[]>([]);
const profiles = ref<QualityProfileResponse[]>([]);
const tags = ref<TagResponse[]>([]);
const genres = ref<GenreResponse[]>([]);
const rules = ref<RoutingRuleResponse[]>([]);

// Storage & Defaults settings
const settingsForm = reactive<{
  folder_layout: VersionFolderLayout;
  default_label_from_library: boolean;
}>({
  folder_layout: 'shared_folder',
  default_label_from_library: true,
});
const savingSettings = ref(false);

// Rules modal & actions
const ruleModalOpen = ref(false);
const editingRule = ref<RoutingRuleResponse | null>(null);
const reordering = ref(false);
const togglingRuleId = ref<string | null>(null);
const ruleToDelete = ref<RoutingRuleResponse | null>(null);
const deletingRule = ref(false);

// Simulator state
const simForm = reactive({
  stage: 'add' as RoutingStage,
  media_type: 'movie' as MediaType,
  quality_profile_id: '',
  tag_ids: [] as string[],
  genre_ids: [] as string[],
  has_file: false,
  file_resolution: '',
  file_hdr_format: '',
  content_rating: '',
  original_language: '',
  edition: '',
});
const simLoading = ref(false);
const simResult = ref<EvaluateRoutingResponse | null>(null);

// Reconcile state
interface ReconcileRowState {
  selected: boolean;
  resolution: 'keep_both' | 'replace_existing' | 'pin';
  replaceTargetId: string;
  customLabel: string;
  moveFiles: boolean;
}
const reconcileFilterMediaType = ref<'' | MediaType>('');
const reconcileFilterLibraryId = ref('');
const reconcileLoading = ref(false);
const reconcileItems = ref<ReconcileItemPreviewResponse[]>([]);
const reconcileRows = ref<Record<string, ReconcileRowState>>({});
const applyingReconcile = ref(false);

const tabs = computed(() => [
  { id: 'rules', label: 'Routing Rules', count: rules.value.length },
  { id: 'simulator', label: 'Live Simulator' },
  { id: 'reconcile', label: 'Reconcile Preview', count: reconcileItems.value.length || undefined },
]);

const profileNameMap = computed(() => {
  const m: Record<string, string> = {};
  for (const p of profiles.value) m[String(p.id)] = p.name;
  return m;
});

const tagNameMap = computed(() => {
  const m: Record<string, string> = {};
  for (const t of tags.value) m[String(t.id)] = t.name;
  return m;
});

const genreNameMap = computed(() => {
  const m: Record<string, string> = {};
  for (const g of genres.value) m[String(g.id)] = g.name;
  return m;
});

const folderPreviewLines = computed(() => {
  if (settingsForm.folder_layout === 'separate_folders') {
    return [
      '/mnt/media/movies/Dune (2021) [1080p]/Dune (2021) - 1080p.mkv',
      '/mnt/media/movies/Dune (2021) [4K]/Dune (2021) - 4K.mkv',
    ];
  }
  return [
    '/mnt/media/movies/Dune (2021)/Dune (2021) - 1080p.mkv',
    '/mnt/media/movies/Dune (2021)/Dune (2021) - 4K.mkv',
  ];
});

function conditionChips(rule: RoutingRuleResponse): string[] {
  const c = rule.conditions;
  const chips: string[] = [];
  for (const r of c.resolutions) chips.push(r);
  if (c.hdr_mode === 'hdr_only') chips.push('HDR Only');
  if (c.hdr_mode === 'sdr_only') chips.push('SDR Only');
  for (const h of c.hdr_formats) chips.push(h);
  for (const pid of c.quality_profile_ids) {
    chips.push(`Profile: ${profileNameMap.value[String(pid)] ?? pid}`);
  }
  for (const tid of c.tag_ids) {
    chips.push(`#${tagNameMap.value[String(tid)] ?? tid}`);
  }
  for (const gid of c.genre_ids) {
    chips.push(genreNameMap.value[String(gid)] ?? `Genre #${gid}`);
  }
  for (const rating of c.content_ratings) chips.push(rating);
  for (const lang of c.original_languages) chips.push(`lang:${lang}`);
  if (c.edition_regex) chips.push(`edition:/${c.edition_regex}/`);
  return chips;
}

function conflictPolicyLabel(policy: string): string {
  if (policy === 'keep_both_disambiguate') return 'Conflict: Keep Both';
  if (policy === 'replace_existing') return 'Conflict: Replace';
  return 'Conflict: Warn';
}

async function loadAll(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    const [settings, rls, libs, profs, tgs, gnrs] = await Promise.all([
      getVersionsSettings(),
      listRoutingRules(),
      listLibraries(),
      listQualityProfiles(),
      listTags(),
      listGenres(),
    ]);
    settingsForm.folder_layout = settings.folder_layout;
    settingsForm.default_label_from_library = settings.default_label_from_library;
    rules.value = rls;
    libraries.value = libs;
    profiles.value = profs;
    tags.value = tgs;
    genres.value = gnrs;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load Versions & Multi-Library settings.';
  } finally {
    loading.value = false;
  }
}

async function saveSettings(): Promise<void> {
  if (!canEditSettings.value) return;
  savingSettings.value = true;
  error.value = '';
  feedback.value = '';
  try {
    const updated = await updateVersionsSettings({
      folder_layout: settingsForm.folder_layout,
      default_label_from_library: settingsForm.default_label_from_library,
    });
    settingsForm.folder_layout = updated.folder_layout;
    settingsForm.default_label_from_library = updated.default_label_from_library;
    feedback.value = 'Saved version storage and label preferences.';
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save settings.';
  } finally {
    savingSettings.value = false;
  }
}

function openCreateRule(): void {
  editingRule.value = null;
  ruleModalOpen.value = true;
}

function openEditRule(rule: RoutingRuleResponse): void {
  editingRule.value = rule;
  ruleModalOpen.value = true;
}

async function handleRuleSaved(): Promise<void> {
  feedback.value = editingRule.value ? 'Updated routing rule.' : 'Created routing rule.';
  rules.value = await listRoutingRules();
}

async function toggleRuleEnabled(rule: RoutingRuleResponse): Promise<void> {
  if (!canEditSettings.value) return;
  togglingRuleId.value = String(rule.id);
  error.value = '';
  try {
    await updateRoutingRule(String(rule.id), { enabled: !rule.enabled });
    rules.value = await listRoutingRules();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to toggle rule.';
  } finally {
    togglingRuleId.value = null;
  }
}

async function moveRule(index: number, delta: -1 | 1): Promise<void> {
  if (!canEditSettings.value || reordering.value) return;
  const targetIdx = index + delta;
  if (targetIdx < 0 || targetIdx >= rules.value.length) return;
  const next = [...rules.value];
  const [moved] = next.splice(index, 1);
  if (!moved) return;
  next.splice(targetIdx, 0, moved);

  reordering.value = true;
  error.value = '';
  try {
    rules.value = await reorderRoutingRules(next.map((r) => String(r.id)));
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to reorder rules.';
  } finally {
    reordering.value = false;
  }
}

async function confirmDeleteRule(): Promise<void> {
  if (!ruleToDelete.value) return;
  deletingRule.value = true;
  error.value = '';
  try {
    await deleteRoutingRule(String(ruleToDelete.value.id));
    ruleToDelete.value = null;
    rules.value = await listRoutingRules();
    feedback.value = 'Deleted routing rule.';
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to delete rule.';
  } finally {
    deletingRule.value = false;
  }
}

function toggleSimChip(list: string[], value: string): void {
  const idx = list.indexOf(value);
  if (idx >= 0) list.splice(idx, 1);
  else list.push(value);
}

async function runSimulation(): Promise<void> {
  simLoading.value = true;
  error.value = '';
  try {
    simResult.value = await evaluateRouting({
      stage: simForm.stage,
      media_type: simForm.media_type,
      quality_profile_id: simForm.quality_profile_id || null,
      tag_ids: [...simForm.tag_ids],
      genre_ids: [...simForm.genre_ids],
      has_file: simForm.has_file || Boolean(simForm.file_resolution || simForm.file_hdr_format),
      file_resolution: simForm.file_resolution || null,
      file_hdr_format: simForm.file_hdr_format || null,
      content_rating: simForm.content_rating.trim() || null,
      original_language: simForm.original_language.trim() || null,
      edition: simForm.edition.trim() || null,
    });
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Simulation failed.';
  } finally {
    simLoading.value = false;
  }
}

async function loadReconcilePreview(): Promise<void> {
  if (!canManage.value) return;
  reconcileLoading.value = true;
  error.value = '';
  try {
    const items = await previewRoutingReconcile({
      library_id: reconcileFilterLibraryId.value || undefined,
      media_type: reconcileFilterMediaType.value || undefined,
    });
    reconcileItems.value = items;
    const nextRows: Record<string, ReconcileRowState> = {};
    for (const item of items) {
      const id = String(item.version_target_id);
      nextRows[id] = {
        selected: item.collision.level === 'none',
        resolution: 'keep_both',
        replaceTargetId: item.existing_siblings[0]
          ? String(item.existing_siblings[0].version_target_id)
          : '',
        customLabel: item.suggested_label ?? item.dest_library_name,
        moveFiles: true,
      };
    }
    reconcileRows.value = nextRows;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to preview reconciliation.';
  } finally {
    reconcileLoading.value = false;
  }
}

const selectedReconcileItems = computed(() =>
  reconcileItems.value.filter((item) => reconcileRows.value[String(item.version_target_id)]?.selected),
);

async function applySelectedReconcile(): Promise<void> {
  if (selectedReconcileItems.value.length === 0) return;
  applyingReconcile.value = true;
  error.value = '';
  feedback.value = '';
  try {
    const movePayload: ReconcileApplyItemBody[] = [];
    let pinnedCount = 0;

    for (const item of selectedReconcileItems.value) {
      const row = reconcileRows.value[String(item.version_target_id)];
      if (!row) continue;

      if (row.resolution === 'pin') {
        await updateTarget(String(item.version_target_id), { routing_mode: 'pinned' });
        pinnedCount += 1;
        continue;
      }

      let collision_action: MoveCollisionActionBody = { action: 'fail' };
      if (item.collision.level !== 'none') {
        if (row.resolution === 'replace_existing' && row.replaceTargetId) {
          collision_action = {
            action: 'replace_existing',
            replace_target_id: row.replaceTargetId,
          };
        } else {
          collision_action = { action: 'keep_both' };
        }
      }

      movePayload.push({
        version_target_id: String(item.version_target_id),
        dest_library_id: String(item.dest_library_id),
        dest_root_folder_id: String(item.dest_root_folder_id),
        dest_folder_path: item.suggested_folder_path ?? null,
        new_label: row.customLabel.trim() || item.suggested_label || null,
        routed_by_rule_id: String(item.matched_rule_id),
        collision_action,
        move_files: row.moveFiles,
      });
    }

    if (movePayload.length > 0) {
      const job = await applyRoutingReconcile({ items: movePayload });
      jobsStore.track(String(job.job_id), job.kind);
    }

    const parts: string[] = [];
    if (movePayload.length > 0) parts.push(`Queued reconciliation for ${movePayload.length} target(s).`);
    if (pinnedCount > 0) parts.push(`Pinned ${pinnedCount} target(s) in place.`);
    feedback.value = parts.join(' ');
    await loadReconcilePreview();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to apply reconciliation.';
  } finally {
    applyingReconcile.value = false;
  }
}

function handleTabChange(tabId: string): void {
  activeTab.value = tabId as 'rules' | 'simulator' | 'reconcile';
  if (tabId === 'reconcile' && reconcileItems.value.length === 0 && !reconcileLoading.value) {
    void loadReconcilePreview();
  }
}

onMounted(() => {
  void loadAll();
});
</script>

<template>
  <div class="space-y-6">
    <header class="flex flex-wrap items-start justify-between gap-3">
      <div>
        <h1 class="text-xl font-semibold tracking-tight text-fg">Versions &amp; Multi-Library</h1>
        <p class="text-sm text-muted mt-0.5">
          Configure multi-version folder layouts, priority-ordered library routing rules, and batch reconciliation.
        </p>
      </div>
      <button
        v-if="canEditSettings && activeTab === 'rules'"
        type="button"
        class="btn btn-primary"
        @click="openCreateRule"
      >
        <Plus class="h-4 w-4" />
        <span>Add Routing Rule</span>
      </button>
    </header>

    <div
      v-if="error"
      role="alert"
      class="border border-err/40 bg-err-soft px-4 py-2.5 text-sm text-err rounded-ui"
    >
      {{ error }}
    </div>
    <div
      v-if="feedback"
      role="status"
      class="border border-ok/40 bg-ok-soft px-4 py-2.5 text-sm text-ok rounded-ui"
    >
      {{ feedback }}
    </div>

    <!-- Version Storage & Defaults Card -->
    <section class="border border-border bg-card rounded-ui overflow-hidden">
      <header class="flex items-center justify-between gap-2 border-b border-border bg-obi px-4 py-2.5">
        <div class="flex items-center gap-2">
          <FolderGit2 class="h-4 w-4 text-accent" />
          <span class="micro-label">VERSION STORAGE &amp; DEFAULTS</span>
        </div>
        <button
          v-if="canEditSettings"
          type="button"
          class="btn btn-sm btn-primary"
          :disabled="savingSettings || loading"
          @click="saveSettings"
        >
          <Loader2 v-if="savingSettings" class="h-3.5 w-3.5 animate-spin" />
          <Save v-else class="h-3.5 w-3.5" />
          <span>Save Preferences</span>
        </button>
      </header>

      <div class="p-4 space-y-4">
        <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
          <label
            class="flex items-start gap-3 border rounded-ui p-3 cursor-pointer transition-colors"
            :class="
              settingsForm.folder_layout === 'shared_folder'
                ? 'border-accent bg-accent-soft/40'
                : 'border-border bg-bg hover:border-border-strong'
            "
          >
            <input
              v-model="settingsForm.folder_layout"
              type="radio"
              value="shared_folder"
              :disabled="!canEditSettings"
              class="mt-1 accent-[var(--accent)]"
            />
            <div class="min-w-0">
              <div class="text-sm font-medium text-fg">
                Shared folder per title
                <span class="ml-1.5 px-1.5 py-0.5 text-[10px] font-mono border border-accent/40 text-accent rounded-chip">
                  Default
                </span>
              </div>
              <p class="text-xs text-muted mt-0.5">
                Auto-groups versions in Plex &amp; Jellyfin with disambiguated filenames inside one title folder (TRaSH recommended).
              </p>
            </div>
          </label>

          <label
            class="flex items-start gap-3 border rounded-ui p-3 cursor-pointer transition-colors"
            :class="
              settingsForm.folder_layout === 'separate_folders'
                ? 'border-accent bg-accent-soft/40'
                : 'border-border bg-bg hover:border-border-strong'
            "
          >
            <input
              v-model="settingsForm.folder_layout"
              type="radio"
              value="separate_folders"
              :disabled="!canEditSettings"
              class="mt-1 accent-[var(--accent)]"
            />
            <div class="min-w-0">
              <div class="text-sm font-medium text-fg">Separate folder per version</div>
              <p class="text-xs text-muted mt-0.5">
                Creates an isolated subfolder per version label or edition (ideal for Plex Editions with per-edition extras).
              </p>
            </div>
          </label>
        </div>

        <div class="border border-border bg-bg rounded-ui px-3 py-2 font-mono text-[11px] text-muted space-y-0.5 overflow-x-auto">
          <div class="text-[10px] uppercase tracking-wider text-subtle mb-1">Path Preview</div>
          <div v-for="line in folderPreviewLines" :key="line" class="whitespace-nowrap">
            {{ line }}
          </div>
        </div>

        <label class="flex items-start gap-2.5 text-sm text-fg cursor-pointer">
          <input
            v-model="settingsForm.default_label_from_library"
            type="checkbox"
            :disabled="!canEditSettings"
            class="mt-1 accent-[var(--accent)]"
          />
          <span>
            <span class="font-medium block">Use owning Library name as default version label</span>
            <span class="text-xs text-muted">
              Labels multi-library versions after their library (e.g. "4K Movies", "Kids Movies") instead of "Default" when no custom label is set.
            </span>
          </span>
        </label>
      </div>
    </section>

    <PageTabs :tabs="tabs" :model-value="activeTab" @update:model-value="handleTabChange" />

    <!-- Tab 1: Routing Rules -->
    <section v-if="activeTab === 'rules'" class="space-y-3">
      <div v-if="loading" class="py-12 text-center text-sm text-muted">
        <Loader2 class="h-5 w-5 animate-spin inline-block mr-2" />
        Loading routing rules…
      </div>

      <div
        v-else-if="rules.length === 0"
        class="border border-border bg-card rounded-ui p-8 text-center space-y-3"
      >
        <p class="text-sm text-muted">
          No library routing rules yet. Create rules to automatically route 4K, Kids, Anime, or tagged titles to dedicated libraries.
        </p>
        <button v-if="canEditSettings" type="button" class="btn btn-primary" @click="openCreateRule">
          <Plus class="h-4 w-4" />
          <span>Create First Routing Rule</span>
        </button>
      </div>

      <div v-else class="space-y-2.5">
        <article
          v-for="(rule, index) in rules"
          :key="String(rule.id)"
          class="border border-border bg-card rounded-ui p-3.5 transition-colors"
          :class="{ 'opacity-60': !rule.enabled }"
        >
          <div class="flex flex-col sm:flex-row sm:items-start justify-between gap-3">
            <div class="min-w-0 flex-1 space-y-2">
              <div class="flex flex-wrap items-center gap-2">
                <span class="px-1.5 py-0.5 font-mono text-[11px] font-semibold bg-obi border border-border rounded-chip tabular-nums">
                  #{{ index + 1 }}
                </span>
                <span class="text-sm font-semibold text-fg">{{ rule.name }}</span>
                <span class="px-1.5 py-0.5 font-mono text-[10px] uppercase border border-border bg-bg text-muted rounded-chip">
                  {{ rule.media_type }}
                </span>
                <span
                  v-if="!rule.enabled"
                  class="px-1.5 py-0.5 font-mono text-[10px] uppercase border border-border text-subtle rounded-chip"
                >
                  Disabled
                </span>
              </div>

              <!-- Condition Chips -->
              <div class="flex flex-wrap items-center gap-1.5">
                <span
                  v-for="chip in conditionChips(rule)"
                  :key="chip"
                  class="px-2 py-0.5 font-mono text-[11px] border border-border bg-bg text-fg rounded-chip"
                >
                  {{ chip }}
                </span>
              </div>

              <!-- Destination & Behaviors -->
              <div class="flex flex-wrap items-center gap-2 text-xs text-muted">
                <span class="inline-flex items-center gap-1.5 font-medium text-accent">
                  <ArrowRight class="h-3.5 w-3.5" />
                  <span>{{ rule.target_library_name }}</span>
                </span>
                <span class="font-mono text-[11px] text-subtle truncate max-w-full">
                  {{ rule.target_root_folder_path }}
                </span>
                <span v-if="rule.default_label" class="px-1.5 py-0.5 font-mono text-[10px] border border-border bg-obi rounded-chip">
                  Label: {{ rule.default_label }}
                </span>
                <span v-if="rule.relocate_on_import" class="px-1.5 py-0.5 font-mono text-[10px] border border-ok/40 bg-ok-soft text-ok rounded-chip">
                  Relocate on Import
                </span>
                <span v-if="rule.relocate_on_import" class="px-1.5 py-0.5 font-mono text-[10px] border border-border bg-bg text-muted rounded-chip">
                  {{ conflictPolicyLabel(rule.import_conflict_policy) }}
                </span>
                <span v-if="rule.auto_move_on_retag" class="px-1.5 py-0.5 font-mono text-[10px] border border-warn/40 bg-warn-soft text-warn rounded-chip">
                  Auto-Move on Retag
                </span>
                <span v-if="rule.apply_to_unified_arr" class="px-1.5 py-0.5 font-mono text-[10px] border border-border bg-bg text-muted rounded-chip">
                  Unified *arr Override
                </span>
              </div>
            </div>

            <!-- Touch-friendly Actions (no hover-only) -->
            <div v-if="canEditSettings" class="flex flex-wrap items-center gap-1.5 shrink-0">
              <button
                type="button"
                class="btn btn-sm"
                :disabled="index === 0 || reordering"
                aria-label="Move rule up"
                title="Move up"
                @click="moveRule(index, -1)"
              >
                <ArrowUp class="h-3.5 w-3.5" />
              </button>
              <button
                type="button"
                class="btn btn-sm"
                :disabled="index === rules.length - 1 || reordering"
                aria-label="Move rule down"
                title="Move down"
                @click="moveRule(index, 1)"
              >
                <ArrowDown class="h-3.5 w-3.5" />
              </button>
              <button
                type="button"
                class="btn btn-sm"
                :disabled="togglingRuleId === String(rule.id)"
                :aria-label="rule.enabled ? 'Disable rule' : 'Enable rule'"
                :title="rule.enabled ? 'Disable rule' : 'Enable rule'"
                @click="toggleRuleEnabled(rule)"
              >
                <Power class="h-3.5 w-3.5" :class="rule.enabled ? 'text-ok' : 'text-subtle'" />
              </button>
              <button
                type="button"
                class="btn btn-sm"
                aria-label="Edit rule"
                @click="openEditRule(rule)"
              >
                <Pencil class="h-3.5 w-3.5" />
                <span>Edit</span>
              </button>
              <button
                type="button"
                class="btn btn-sm text-err hover:bg-err-soft"
                aria-label="Delete rule"
                @click="ruleToDelete = rule"
              >
                <Trash2 class="h-3.5 w-3.5" />
              </button>
            </div>
          </div>
        </article>
      </div>
    </section>

    <!-- Tab 2: Live Simulator -->
    <section v-else-if="activeTab === 'simulator'" class="grid grid-cols-1 lg:grid-cols-2 gap-4">
      <form
        class="border border-border bg-card rounded-ui p-4 space-y-4"
        @submit.prevent="runSimulation"
      >
        <div class="micro-label">SIMULATION INPUTS</div>

        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <label class="block space-y-1">
            <span class="text-xs text-muted">Stage</span>
            <select v-model="simForm.stage" class="field text-base sm:text-sm">
              <option value="add">Add Time</option>
              <option value="retag">Tag / Profile Edit</option>
              <option value="import">Import Time (File Specs)</option>
              <option value="reconcile">Reconcile</option>
            </select>
          </label>
          <label class="block space-y-1">
            <span class="text-xs text-muted">Media Type</span>
            <select v-model="simForm.media_type" class="field text-base sm:text-sm">
              <option value="movie">Movie</option>
              <option value="series">TV Series</option>
              <option value="anime">Anime</option>
            </select>
          </label>
        </div>

        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <label class="block space-y-1">
            <span class="text-xs text-muted">Quality Profile</span>
            <select v-model="simForm.quality_profile_id" class="field text-base sm:text-sm">
              <option value="">None</option>
              <option v-for="p in profiles" :key="String(p.id)" :value="String(p.id)">
                {{ qualityProfileOptionLabel(p) }}
              </option>
            </select>
          </label>
          <label class="block space-y-1">
            <span class="text-xs text-muted">File Resolution (optional)</span>
            <select v-model="simForm.file_resolution" class="field text-base sm:text-sm">
              <option value="">None / Unknown</option>
              <option value="2160p">2160p</option>
              <option value="1080p">1080p</option>
              <option value="720p">720p</option>
              <option value="480p">480p</option>
            </select>
          </label>
        </div>

        <div class="grid grid-cols-1 sm:grid-cols-3 gap-3">
          <label class="block space-y-1">
            <span class="text-xs text-muted">HDR Format</span>
            <select v-model="simForm.file_hdr_format" class="field text-base sm:text-sm">
              <option value="">SDR / None</option>
              <option value="DV">DV</option>
              <option value="HDR10+">HDR10+</option>
              <option value="HDR10">HDR10</option>
              <option value="HLG">HLG</option>
            </select>
          </label>
          <label class="block space-y-1">
            <span class="text-xs text-muted">Content Rating</span>
            <input v-model="simForm.content_rating" type="text" class="field text-base sm:text-sm" placeholder="PG, R..." />
          </label>
          <label class="block space-y-1">
            <span class="text-xs text-muted">Language</span>
            <input v-model="simForm.original_language" type="text" class="field text-base sm:text-sm" placeholder="en, ja..." />
          </label>
        </div>

        <label class="block space-y-1">
          <span class="text-xs text-muted">Edition</span>
          <input v-model="simForm.edition" type="text" class="field text-base sm:text-sm" placeholder="Director's Cut, IMAX..." />
        </label>

        <div v-if="tags.length > 0" class="space-y-1.5">
          <span class="text-xs text-muted">Tags</span>
          <div class="flex flex-wrap gap-1.5">
            <button
              v-for="t in tags"
              :key="String(t.id)"
              type="button"
              class="px-2 py-0.5 text-xs font-mono border rounded-chip"
              :class="
                simForm.tag_ids.includes(String(t.id))
                  ? 'border-accent bg-accent-soft text-accent font-semibold'
                  : 'border-border bg-bg text-muted'
              "
              @click="toggleSimChip(simForm.tag_ids, String(t.id))"
            >
              #{{ t.name }}
            </button>
          </div>
        </div>

        <div v-if="genres.length > 0" class="space-y-1.5">
          <span class="text-xs text-muted">Genres</span>
          <div class="flex flex-wrap gap-1.5 max-h-24 overflow-y-auto">
            <button
              v-for="g in genres"
              :key="String(g.id)"
              type="button"
              class="px-2 py-0.5 text-xs border rounded-chip"
              :class="
                simForm.genre_ids.includes(String(g.id))
                  ? 'border-accent bg-accent-soft text-accent font-semibold'
                  : 'border-border bg-bg text-muted'
              "
              @click="toggleSimChip(simForm.genre_ids, String(g.id))"
            >
              {{ g.name }}
            </button>
          </div>
        </div>

        <button type="submit" class="btn btn-primary" :disabled="simLoading">
          <Loader2 v-if="simLoading" class="h-4 w-4 animate-spin" />
          <Play v-else class="h-4 w-4" />
          <span>Evaluate Rules</span>
        </button>
      </form>

      <div class="border border-border bg-card rounded-ui p-4 space-y-4">
        <div class="micro-label">EVALUATION RESULT &amp; TRACE</div>

        <div v-if="!simResult" class="py-10 text-center text-sm text-muted">
          Configure sample attributes and click <strong>Evaluate Rules</strong> to inspect rule priority and match trace.
        </div>

        <template v-else>
          <div
            v-if="simResult.evaluation.matched_rule_id"
            class="border border-ok/40 bg-ok-soft rounded-ui p-3.5 space-y-1"
          >
            <div class="flex items-center gap-2 text-sm font-semibold text-ok">
              <CheckCircle2 class="h-4 w-4" />
              <span>Matched: {{ simResult.evaluation.matched_rule_name }}</span>
            </div>
            <div class="text-xs text-fg">
              Destination: <strong>{{ simResult.target_library_name }}</strong>
              <span class="font-mono text-muted ml-1">({{ simResult.target_root_folder_path }})</span>
            </div>
            <div v-if="simResult.resolved_label" class="text-xs text-muted">
              Resolved Version Label: <span class="font-mono text-fg">{{ simResult.resolved_label }}</span>
            </div>
          </div>

          <div
            v-else
            class="border border-border bg-bg rounded-ui p-3.5 text-sm text-muted"
          >
            No routing rule matched — default library placement will be used.
          </div>

          <div class="space-y-1.5">
            <div class="text-xs font-medium text-muted">Rule-by-Rule Trace</div>
            <div
              v-for="entry in simResult.evaluation.trace"
              :key="String(entry.rule_id)"
              class="flex items-start justify-between gap-2 border border-border bg-bg rounded-ui px-3 py-2 text-xs"
            >
              <div class="min-w-0">
                <span class="font-medium text-fg">{{ entry.rule_name }}</span>
                <div v-if="entry.reason" class="text-[11px] text-muted mt-0.5">{{ entry.reason }}</div>
              </div>
              <span
                class="px-1.5 py-0.5 font-mono text-[10px] uppercase rounded-chip border shrink-0"
                :class="
                  entry.matched
                    ? 'border-ok/40 bg-ok-soft text-ok'
                    : 'border-border bg-card text-subtle'
                "
              >
                {{ entry.matched ? 'Matched' : 'Skipped' }}
              </span>
            </div>
          </div>
        </template>
      </div>
    </section>

    <!-- Tab 3: Reconcile Preview -->
    <section v-else class="space-y-4">
      <div class="flex flex-wrap items-end justify-between gap-3 border border-border bg-card rounded-ui p-3.5">
        <div class="flex flex-wrap items-end gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Media Type</span>
            <select v-model="reconcileFilterMediaType" class="field text-base sm:text-sm">
              <option value="">All</option>
              <option value="movie">Movies</option>
              <option value="series">TV Series</option>
              <option value="anime">Anime</option>
            </select>
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Current Library</span>
            <select v-model="reconcileFilterLibraryId" class="field text-base sm:text-sm">
              <option value="">All Libraries</option>
              <option v-for="lib in libraries" :key="String(lib.id)" :value="String(lib.id)">
                {{ lib.name }}
              </option>
            </select>
          </label>
          <button
            type="button"
            class="btn"
            :disabled="reconcileLoading"
            @click="loadReconcilePreview"
          >
            <Loader2 v-if="reconcileLoading" class="h-4 w-4 animate-spin" />
            <RefreshCw v-else class="h-4 w-4" />
            <span>Scan Diff</span>
          </button>
        </div>

        <button
          v-if="canManage"
          type="button"
          class="btn btn-primary"
          :disabled="selectedReconcileItems.length === 0 || applyingReconcile"
          @click="applySelectedReconcile"
        >
          <Loader2 v-if="applyingReconcile" class="h-4 w-4 animate-spin" />
          <span>Apply Selected ({{ selectedReconcileItems.length }})</span>
        </button>
      </div>

      <div v-if="reconcileLoading" class="py-10 text-center text-sm text-muted">
        <Loader2 class="h-5 w-5 animate-spin inline-block mr-2" />
        Evaluating non-pinned targets against routing rules…
      </div>

      <div
        v-else-if="reconcileItems.length === 0"
        class="border border-border bg-card rounded-ui p-8 text-center text-sm text-muted"
      >
        All auto-routed version targets already match their winning library routing rules.
      </div>

      <div v-else class="space-y-2.5">
        <article
          v-for="item in reconcileItems"
          :key="String(item.version_target_id)"
          class="border border-border bg-card rounded-ui p-3.5 space-y-2.5"
        >
          <div class="flex flex-wrap items-start justify-between gap-3">
            <label class="flex items-start gap-2.5 cursor-pointer min-w-0 flex-1">
              <input
                v-if="reconcileRows[String(item.version_target_id)]"
                v-model="reconcileRows[String(item.version_target_id)]!.selected"
                type="checkbox"
                class="mt-1 accent-[var(--accent)]"
              />
              <div class="min-w-0">
                <div class="flex flex-wrap items-center gap-2">
                  <span class="text-sm font-semibold text-fg">
                    {{ item.title }}
                    <span v-if="item.year" class="text-muted font-normal">({{ item.year }})</span>
                  </span>
                  <span class="px-1.5 py-0.5 font-mono text-[10px] border border-border bg-bg rounded-chip">
                    {{ item.current_label }}
                  </span>
                  <span v-if="item.total_size_bytes > 0" class="font-mono text-[11px] text-muted">
                    {{ formatBytes(item.total_size_bytes) }}
                  </span>
                  <span
                    v-if="item.collision.level !== 'none'"
                    class="inline-flex items-center gap-1 px-1.5 py-0.5 font-mono text-[10px] border border-warn/40 bg-warn-soft text-warn rounded-chip"
                  >
                    <AlertTriangle class="h-3 w-3" />
                    <span>Sibling Exists</span>
                  </span>
                </div>
                <div class="flex flex-wrap items-center gap-1.5 text-xs text-muted mt-1">
                  <span>{{ item.current_library_name }}</span>
                  <ArrowRight class="h-3 w-3 text-accent" />
                  <span class="text-accent font-medium">{{ item.dest_library_name }}</span>
                  <span class="text-subtle">· Rule: {{ item.matched_rule_name }}</span>
                </div>
              </div>
            </label>

            <div
              v-if="reconcileRows[String(item.version_target_id)]"
              class="flex flex-wrap items-center gap-2"
            >
              <select
                v-model="reconcileRows[String(item.version_target_id)]!.resolution"
                class="field !w-auto text-base sm:text-xs py-1"
              >
                <option value="keep_both">
                  {{ item.collision.level === 'none' ? 'Move to Destination' : 'Keep Both (Disambiguate)' }}
                </option>
                <option
                  v-if="item.collision.level !== 'none' && canDelete && item.existing_siblings.length > 0"
                  value="replace_existing"
                >
                  Replace Existing Sibling
                </option>
                <option value="pin">Skip &amp; Pin in Current Library</option>
              </select>

              <input
                v-if="reconcileRows[String(item.version_target_id)]!.resolution === 'keep_both'"
                v-model="reconcileRows[String(item.version_target_id)]!.customLabel"
                type="text"
                class="field !w-36 text-base sm:text-xs py-1"
                placeholder="Version label"
              />
            </div>
          </div>
        </article>
      </div>
    </section>

    <RoutingRuleFormModal
      :open="ruleModalOpen"
      :editing="editingRule"
      :libraries="libraries"
      :profiles="profiles"
      :tags="tags"
      :genres="genres"
      @close="ruleModalOpen = false"
      @saved="handleRuleSaved"
    />

    <ConfirmModal
      :open="Boolean(ruleToDelete)"
      title="Delete Routing Rule"
      :message="`Delete routing rule '${ruleToDelete?.name ?? ''}'? Existing targets routed by this rule will stay in their current libraries.`"
      confirm-label="Delete Rule"
      destructive
      :busy="deletingRule"
      @cancel="ruleToDelete = null"
      @confirm="confirmDeleteRule"
    />
  </div>
</template>
