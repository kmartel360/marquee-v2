<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue';
import {
  Eye,
  EyeOff,
  FolderSync,
  Loader2,
  Pencil,
  Plus,
  Search,
  Trash2,
  Zap,
} from 'lucide-vue-next';
import ArchitecturalModal from '@/components/primitives/ArchitecturalModal.vue';
import SignalChainCard from '@/components/primitives/SignalChainCard.vue';
import { type LifecycleTone } from '@/components/primitives/types';
import type { LibraryResponse } from '@/api/libraries';
import type { MediaType } from '@/api/media';
import type { QualityProfileResponse } from '@/api/quality';
import type { TagResponse } from '@/api/tags';
import {
  createTarget,
  updateTarget,
  type MinimumAvailability,
  type MonitorPreset,
  type VersionTargetDetailResponse,
} from '@/api/targets';
import { ApiClientError } from '@/lib/api';
import { formatBytes, sanitizeFolderName } from '@/lib/format';

const props = withDefaults(
  defineProps<{
    mediaItemId: string;
    mediaType: MediaType;
    mediaTitle: string;
    targets: VersionTargetDetailResponse[];
    activeTargetId: string | null;
    libraries: LibraryResponse[];
    profiles: QualityProfileResponse[];
    tags: TagResponse[];
    canManage: boolean;
    readOnlyMode?: boolean;
    busyAction?: string | null;
  }>(),
  {
    readOnlyMode: false,
    busyAction: null,
  },
);

const emit = defineEmits<{
  'update:activeTargetId': [id: string];
  changed: [selectTargetId?: string];
  autoSearchTarget: [targetId: string];
  interactiveSearchTarget: [targetId: string];
  organizeTarget: [targetId: string];
  removeTarget: [targetId: string];
}>();

const profileNameMap = computed(() => {
  const m: Record<string, string> = {};
  for (const p of props.profiles) m[String(p.id)] = p.name;
  return m;
});

const tagNameMap = computed(() => {
  const m: Record<string, string> = {};
  for (const t of props.tags) m[String(t.id)] = t.name;
  return m;
});

const compatibleLibraries = computed(() =>
  props.libraries.filter((l) => l.media_type === props.mediaType && l.enabled),
);

const activeTarget = computed(
  () => props.targets.find((t) => String(t.summary.id) === props.activeTargetId) ?? props.targets[0] ?? null,
);

function targetTone(t: VersionTargetDetailResponse): LifecycleTone {
  const s = t.summary;
  if (!s.monitored) return 'muted';
  if (s.cutoff_met) return 'ok';
  if (s.file_count > 0) return 'warn';
  return 'err';
}

function targetStatusLabel(t: VersionTargetDetailResponse): string {
  const s = t.summary;
  if (!s.monitored) return 'Unmonitored';
  if (s.cutoff_met) return 'Cutoff Met';
  if (s.file_count > 0) return 'Upgrade Wanted';
  return 'Missing';
}

function targetSpecs(t: VersionTargetDetailResponse): string | null {
  const first = t.files[0];
  if (first) {
    const parts = [
      first.resolution,
      first.hdr_format,
      first.video_codec,
      first.audio_codec,
      first.audio_channels,
    ].filter((x): x is string => Boolean(x));
    if (parts.length) return parts.join(' · ');
  }
  const fallback = [t.summary.best_resolution, t.summary.best_hdr].filter((x): x is string => Boolean(x));
  return fallback.length ? fallback.join(' · ') : null;
}

function targetCfScore(t: VersionTargetDetailResponse): number | null {
  const scores = t.files
    .map((f) => f.custom_format_score)
    .filter((v): v is number => typeof v === 'number');
  if (!scores.length) return null;
  return Math.max(...scores);
}

// ── Add / Edit Target Modal ───────────────────────────────────────────────

const modalOpen = ref(false);
const modalMode = ref<'create' | 'edit'>('create');
const saving = ref(false);
const formError = ref('');

const form = reactive({
  id: '',
  library_id: '',
  root_folder_id: '',
  label: 'Standard',
  edition: '',
  folder_path: '',
  quality_profile_id: '',
  minimum_availability: 'released' as MinimumAvailability,
  monitor_preset: 'all' as MonitorPreset,
  use_season_folders: true,
  monitored: true,
  tag_ids: [] as string[],
});

const selectedLibrary = computed(
  () => props.libraries.find((l) => String(l.id) === form.library_id) ?? null,
);
const availableRootFolders = computed(() => selectedLibrary.value?.root_folders ?? []);

watch(
  () => form.library_id,
  () => {
    const roots = availableRootFolders.value;
    if (roots.length && !roots.some((r) => String(r.id) === form.root_folder_id)) {
      form.root_folder_id = String(roots[0].id);
    }
  },
);

function openCreateModal(): void {
  modalMode.value = 'create';
  formError.value = '';
  const defaultLib = compatibleLibraries.value[0] ?? props.libraries[0] ?? null;
  form.id = '';
  form.library_id = defaultLib ? String(defaultLib.id) : '';
  form.root_folder_id = defaultLib?.root_folders[0] ? String(defaultLib.root_folders[0].id) : '';
  form.label = props.targets.length === 0 ? 'Standard' : '4K';
  form.edition = '';
  form.folder_path = sanitizeFolderName(props.mediaTitle);
  form.quality_profile_id =
    defaultLib?.default_quality_profile_id
      ? String(defaultLib.default_quality_profile_id)
      : props.profiles[0]
        ? String(props.profiles[0].id)
        : '';
  form.minimum_availability = (defaultLib?.default_minimum_availability ?? 'released') as MinimumAvailability;
  form.monitor_preset = (defaultLib?.default_monitor_preset ?? 'all') as MonitorPreset;
  form.use_season_folders = defaultLib?.default_use_season_folders ?? true;
  form.monitored = true;
  form.tag_ids = [];
  modalOpen.value = true;
}

function openEditModal(target: VersionTargetDetailResponse): void {
  modalMode.value = 'edit';
  formError.value = '';
  const s = target.summary;
  form.id = String(s.id);
  form.library_id = String(s.library_id);
  form.root_folder_id = String(s.root_folder_id);
  form.label = s.label;
  form.edition = s.edition ?? '';
  form.folder_path = s.folder_path;
  form.quality_profile_id = s.quality_profile_id ? String(s.quality_profile_id) : '';
  form.minimum_availability = s.minimum_availability;
  form.monitor_preset = s.monitor_preset;
  form.use_season_folders = s.use_season_folders;
  form.monitored = s.monitored;
  form.tag_ids = s.tag_ids.map((id) => String(id));
  modalOpen.value = true;
}

function toggleTag(tagId: string): void {
  const idx = form.tag_ids.indexOf(tagId);
  if (idx >= 0) form.tag_ids.splice(idx, 1);
  else form.tag_ids.push(tagId);
}

async function submitTarget(): Promise<void> {
  if (!form.folder_path.trim()) {
    formError.value = 'Folder path is required.';
    return;
  }
  saving.value = true;
  formError.value = '';
  try {
    if (modalMode.value === 'create') {
      if (!form.library_id || !form.root_folder_id) {
        formError.value = 'Select a library and root folder.';
        saving.value = false;
        return;
      }
      const created = await createTarget(props.mediaItemId, {
        library_id: form.library_id,
        root_folder_id: form.root_folder_id,
        folder_path: form.folder_path.trim(),
        label: form.label.trim() || 'Standard',
        edition: form.edition.trim() || null,
        quality_profile_id: form.quality_profile_id || null,
        minimum_availability: form.minimum_availability,
        monitor_preset: form.monitor_preset,
        use_season_folders: form.use_season_folders,
        monitored: form.monitored,
        tag_ids: form.tag_ids,
      });
      modalOpen.value = false;
      emit('changed', String(created.summary.id));
    } else {
      await updateTarget(form.id, {
        label: form.label.trim() || 'Standard',
        edition: form.edition.trim() || null,
        folder_path: form.folder_path.trim(),
        quality_profile_id: form.quality_profile_id || null,
        root_folder_id: form.root_folder_id || null,
        minimum_availability: form.minimum_availability,
        monitor_preset: form.monitor_preset,
        use_season_folders: form.use_season_folders,
        monitored: form.monitored,
        tag_ids: form.tag_ids,
      });
      modalOpen.value = false;
      emit('changed', form.id);
    }
  } catch (err) {
    formError.value = err instanceof ApiClientError ? err.message : 'Failed to save version target.';
  } finally {
    saving.value = false;
  }
}

const togglingMonitor = ref(false);
const monitorError = ref('');
async function toggleActiveMonitor(): Promise<void> {
  if (!activeTarget.value || !props.canManage) return;
  togglingMonitor.value = true;
  monitorError.value = '';
  try {
    await updateTarget(String(activeTarget.value.summary.id), {
      monitored: !activeTarget.value.summary.monitored,
    });
    emit('changed', String(activeTarget.value.summary.id));
  } catch (err) {
    monitorError.value = err instanceof ApiClientError ? err.message : 'Failed to update target monitoring.';
  } finally {
    togglingMonitor.value = false;
  }
}
</script>

<template>
  <section class="border border-border bg-card rounded-ui overflow-hidden">
    <div
      v-if="monitorError"
      role="alert"
      class="border-b border-err/40 bg-err-soft px-4 py-2 text-xs text-err"
    >
      {{ monitorError }}
    </div>
    <header class="flex items-center justify-between gap-2 border-b border-border bg-obi px-4 py-2.5">
      <div class="flex items-center gap-2 min-w-0">
        <span class="micro-label">VERSION TARGETS</span>
        <span class="font-mono text-[11px] tabular-nums text-muted">
          ({{ targets.length }})
        </span>
      </div>
      <button
        v-if="canManage"
        type="button"
        class="btn btn-sm"
        @click="openCreateModal"
      >
        <Plus class="h-3.5 w-3.5" />
        <span>Add Version</span>
      </button>
    </header>

    <div class="p-4 space-y-4">
      <div v-if="targets.length === 0" class="py-6 text-center space-y-2">
        <p class="text-sm text-muted">No version targets configured for this title yet.</p>
        <button v-if="canManage" type="button" class="btn btn-primary" @click="openCreateModal">
          <Plus class="h-3.5 w-3.5" />
          <span>Add Version Target</span>
        </button>
      </div>

      <template v-else>
        <!-- Signal-Chain Multi-Version Target Grid -->
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <SignalChainCard
            v-for="target in targets"
            :key="String(target.summary.id)"
            :label="target.summary.label"
            :profile-name="
              target.summary.quality_profile_id
                ? profileNameMap[String(target.summary.quality_profile_id)] ?? 'Profile'
                : 'No Profile'
            "
            :status="targetTone(target)"
            :status-label="targetStatusLabel(target)"
            :size-label="target.summary.total_size_bytes > 0 ? formatBytes(target.summary.total_size_bytes) : '0 B'"
            :specs="targetSpecs(target)"
            :release-group="target.files[0]?.release_group ?? null"
            :cf-score="targetCfScore(target)"
            :monitored="target.summary.monitored"
            :active="String(target.summary.id) === String(activeTarget?.summary.id)"
            clickable
            @select="emit('update:activeTargetId', String(target.summary.id))"
          />
        </div>

        <!-- Active Version Target Control Strip -->
        <div
          v-if="activeTarget"
          class="border border-border bg-bg rounded-ui p-3.5 space-y-3"
        >
          <div
            v-if="canManage || activeTarget.summary.edition || activeTarget.summary.tag_ids.length > 0"
            class="flex flex-wrap items-center justify-between gap-2.5 min-w-0"
          >
            <div v-if="canManage" class="flex flex-wrap items-center gap-1.5">
              <button
                type="button"
                class="btn btn-sm"
                :disabled="togglingMonitor"
                @click="toggleActiveMonitor"
              >
                <Loader2 v-if="togglingMonitor" class="h-3.5 w-3.5 animate-spin" />
                <Eye v-else-if="activeTarget.summary.monitored" class="h-3.5 w-3.5 text-ok" />
                <EyeOff v-else class="h-3.5 w-3.5 text-subtle" />
                <span>{{ activeTarget.summary.monitored ? 'Monitored' : 'Unmonitored' }}</span>
              </button>

              <button
                type="button"
                class="btn btn-sm"
                :disabled="Boolean(busyAction)"
                @click="emit('autoSearchTarget', String(activeTarget.summary.id))"
              >
                <Zap class="h-3.5 w-3.5" />
                <span>Search</span>
              </button>

              <button
                type="button"
                class="btn btn-sm"
                :disabled="Boolean(busyAction)"
                @click="emit('interactiveSearchTarget', String(activeTarget.summary.id))"
              >
                <Search class="h-3.5 w-3.5" />
                <span>Interactive</span>
              </button>

              <button
                type="button"
                class="btn btn-sm"
                @click="emit('organizeTarget', String(activeTarget.summary.id))"
              >
                <FolderSync class="h-3.5 w-3.5" />
                <span>Organize</span>
              </button>

              <button
                type="button"
                class="btn btn-sm"
                @click="openEditModal(activeTarget)"
              >
                <Pencil class="h-3.5 w-3.5" />
                <span>Edit</span>
              </button>

              <button
                v-if="targets.length > 1"
                type="button"
                class="btn btn-sm text-err hover:bg-err-soft"
                :disabled="readOnlyMode"
                :title="readOnlyMode ? 'Disabled in Read-Only Safe Mode' : 'Delete version'"
                aria-label="Delete version"
                @click="emit('removeTarget', String(activeTarget.summary.id))"
              >
                <Trash2 class="h-3.5 w-3.5" />
              </button>
            </div>

            <div
              v-if="activeTarget.summary.edition || activeTarget.summary.tag_ids.length > 0"
              class="flex flex-wrap items-center gap-1.5 font-mono text-[11px] text-muted"
            >
              <span v-if="activeTarget.summary.edition" class="px-1.5 py-0.5 border border-border bg-card rounded-chip">
                Edition: {{ activeTarget.summary.edition }}
              </span>
              <span
                v-for="tid in activeTarget.summary.tag_ids"
                :key="String(tid)"
                class="px-1.5 py-0.5 border border-border bg-obi text-fg rounded-chip"
              >
                #{{ tagNameMap[String(tid)] ?? tid }}
              </span>
            </div>
          </div>

          <!-- Slot for OwnedFilesLedger -->
          <slot name="files" :target="activeTarget" />
        </div>
      </template>
    </div>

    <!-- Add / Edit Version Target Modal -->
    <ArchitecturalModal
      :open="modalOpen"
      :title="modalMode === 'create' ? 'Add Version Target' : 'Edit Version Target'"
      :subtitle="mediaTitle"
      size="md"
      :busy="saving"
      @close="modalOpen = false"
    >
      <form class="space-y-4" @submit.prevent="submitTarget">
        <div v-if="modalMode === 'create'" class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Library</span>
            <select v-model="form.library_id" class="field text-base sm:text-sm" required>
              <option v-for="lib in compatibleLibraries" :key="String(lib.id)" :value="String(lib.id)">
                {{ lib.name }}
              </option>
            </select>
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Root Folder</span>
            <select v-model="form.root_folder_id" class="field text-base sm:text-sm" required>
              <option v-for="rf in availableRootFolders" :key="String(rf.id)" :value="String(rf.id)">
                {{ rf.path }}
              </option>
            </select>
          </label>
        </div>

        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Version Label</span>
            <input
              v-model="form.label"
              type="text"
              class="field text-base sm:text-sm"
              placeholder="e.g. 4K Remux, 1080p"
              required
            />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Edition (optional)</span>
            <input
              v-model="form.edition"
              type="text"
              class="field text-base sm:text-sm"
              placeholder="Director's Cut, IMAX..."
            />
          </label>
        </div>

        <label class="block space-y-1">
          <span class="micro-label">Folder Path</span>
          <input
            v-model="form.folder_path"
            type="text"
            class="field font-mono text-base sm:text-sm"
            required
          />
        </label>

        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <label class="block space-y-1">
            <span class="micro-label">Quality Profile</span>
            <select v-model="form.quality_profile_id" class="field text-base sm:text-sm">
              <option value="">None</option>
              <option v-for="p in profiles" :key="String(p.id)" :value="String(p.id)">
                {{ p.name }}
              </option>
            </select>
          </label>

          <label v-if="mediaType === 'movie'" class="block space-y-1">
            <span class="micro-label">Minimum Availability</span>
            <select v-model="form.minimum_availability" class="field text-base sm:text-sm">
              <option value="announced">Announced</option>
              <option value="in_cinemas">In Cinemas</option>
              <option value="released">Released</option>
            </select>
          </label>

          <label v-else class="block space-y-1">
            <span class="micro-label">Monitor Preset</span>
            <select v-model="form.monitor_preset" class="field text-base sm:text-sm">
              <option value="all">All Episodes</option>
              <option value="future">Future Episodes</option>
              <option value="missing">Missing Episodes</option>
              <option value="existing">Existing Episodes</option>
              <option value="first_season">First Season</option>
              <option value="latest_season">Latest Season</option>
              <option value="pilot">Pilot Episode</option>
              <option value="none">None</option>
            </select>
          </label>
        </div>

        <div class="flex flex-wrap items-center gap-4 pt-1">
          <label class="inline-flex items-center gap-2 text-sm text-fg cursor-pointer">
            <input v-model="form.monitored" type="checkbox" class="accent-[var(--accent)]" />
            <span>Monitored</span>
          </label>
          <label v-if="mediaType !== 'movie'" class="inline-flex items-center gap-2 text-sm text-fg cursor-pointer">
            <input v-model="form.use_season_folders" type="checkbox" class="accent-[var(--accent)]" />
            <span>Use Season Folders</span>
          </label>
        </div>

        <div v-if="tags.length > 0" class="space-y-1.5">
          <span class="micro-label">Tags</span>
          <div class="flex flex-wrap gap-1.5">
            <button
              v-for="tag in tags"
              :key="String(tag.id)"
              type="button"
              class="px-2 py-1 text-xs font-mono border rounded-chip transition-colors cursor-pointer"
              :class="
                form.tag_ids.includes(String(tag.id))
                  ? 'border-accent bg-accent text-accent-fg'
                  : 'border-border bg-bg text-muted hover:text-fg'
              "
              @click="toggleTag(String(tag.id))"
            >
              #{{ tag.name }}
            </button>
          </div>
        </div>

        <p v-if="formError" class="alert alert-err" role="alert">{{ formError }}</p>
      </form>

      <template #footer>
        <button type="button" class="btn" :disabled="saving" @click="modalOpen = false">
          Cancel
        </button>
        <button type="button" class="btn btn-primary" :disabled="saving" @click="submitTarget">
          <Loader2 v-if="saving" class="h-3.5 w-3.5 animate-spin" />
          <span>{{ modalMode === 'create' ? 'Create Target' : 'Save Changes' }}</span>
        </button>
      </template>
    </ArchitecturalModal>
  </section>
</template>
