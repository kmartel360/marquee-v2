<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import ConfirmModal from '@/components/common/ConfirmModal.vue';
import {
  deleteQualityProfile,
  simulateQualityProfile,
  updateQualityProfile,
  type CustomFormatResponse,
  type QualityDefinitionResponse,
  type QualityProfileResponse,
  type SimulationResponse,
} from '@/api/quality';
import { ApiClientError } from '@/lib/api';
import { toDraft, type DraftState } from './editor/presets';
import ProfileSelectorBar from './editor/ProfileSelectorBar.vue';
import ProfileOutcomeBanner from './editor/ProfileOutcomeBanner.vue';
import SimpleModeEditor from './editor/SimpleModeEditor.vue';
import AdvancedModeEditor from './editor/AdvancedModeEditor.vue';
import LiveReleaseSimulator from './editor/LiveReleaseSimulator.vue';
import CreateProfileModal from './editor/CreateProfileModal.vue';

const props = defineProps<{
  mode: 'simple' | 'advanced';
  profiles: QualityProfileResponse[];
  formats: CustomFormatResponse[];
  definitions: QualityDefinitionResponse[];
  initialProfileId?: string | null;
}>();

const emit = defineEmits<{
  reload: [];
  openSync: [];
  openSizeLimits: [];
  definitionsUpdated: [definitions: QualityDefinitionResponse[]];
  notify: [message: string];
  error: [message: string];
}>();

const selectedId = ref<string>('');
const draft = ref<DraftState | null>(null);
const dirty = ref(false);
const saving = ref(false);
const deleting = ref(false);
const showRawScores = ref(false);
const showAllProfiles = ref(false);
const showCreateModal = ref(false);
const pendingDelete = ref<DraftState | null>(null);

const simulation = ref<SimulationResponse | null>(null);
const simulating = ref(false);
const customReleaseTitle = ref('');
const customSizeGb = ref('8.5');
let simTimer: ReturnType<typeof setTimeout> | null = null;
let simRequestSeq = 0;

const modeProfiles = computed(() =>
  props.profiles.filter((p) => (props.mode === 'simple' ? p.mode === 'simple' : p.mode !== 'simple')),
);

function selectProfile(profile: QualityProfileResponse): void {
  selectedId.value = String(profile.id);
  draft.value = toDraft(profile);
  dirty.value = false;
  if (modeProfiles.value.length > 4) {
    showAllProfiles.value = false;
  }
  void runSimulation();
}

function selectProfileById(id: string): void {
  const match = modeProfiles.value.find((p) => String(p.id) === id);
  if (match) selectProfile(match);
}

watch(
  [modeProfiles, () => props.initialProfileId],
  ([list, initial]) => {
    if (!list.length) {
      selectedId.value = '';
      draft.value = null;
      dirty.value = false;
      simulation.value = null;
      showAllProfiles.value = false;
      return;
    }
    if (!selectedId.value) {
      showAllProfiles.value = list.length <= 4;
    }
    const preferred =
      (initial && list.find((p) => String(p.id) === String(initial))) ||
      list.find((p) => String(p.id) === selectedId.value) ||
      list[0];
    if (!draft.value || String(preferred.id) !== selectedId.value || !dirty.value) {
      selectProfile(preferred);
    }
  },
  { immediate: true },
);

function markDirty(): void {
  dirty.value = true;
  scheduleSimulation();
}

function discardDraft(): void {
  const original = modeProfiles.value.find((p) => String(p.id) === selectedId.value);
  if (original) selectProfile(original);
}

function scheduleSimulation(): void {
  if (simTimer) clearTimeout(simTimer);
  simTimer = setTimeout(() => {
    void runSimulation();
  }, 180);
}

async function runSimulation(): Promise<void> {
  if (!draft.value) return;
  const seq = ++simRequestSeq;
  simulating.value = true;
  try {
    const customReleases = customReleaseTitle.value.trim()
      ? [
          {
            title: customReleaseTitle.value.trim(),
            size_bytes: Math.round((Number(customSizeGb.value) || 8.5) * 1024 * 1024 * 1024),
          },
        ]
      : undefined;
    const result = await simulateQualityProfile({
      mode: draft.value.mode,
      media_type: draft.value.media_type,
      upgrade_allowed: draft.value.upgrade_allowed,
      cutoff_quality: draft.value.cutoff_quality,
      min_format_score: draft.value.min_format_score,
      cutoff_format_score: draft.value.mode === 'simple' ? 0 : draft.value.cutoff_format_score,
      min_upgrade_increment: draft.value.min_upgrade_increment,
      qualities: draft.value.qualities,
      format_scores: draft.value.format_scores,
      simple_config: draft.value.mode === 'simple' ? draft.value.simple_config : null,
      custom_releases: customReleases,
    });
    if (seq === simRequestSeq) {
      simulation.value = result;
    }
  } catch {
    // Non-fatal preview error
  } finally {
    if (seq === simRequestSeq) {
      simulating.value = false;
    }
  }
}

async function saveProfile(): Promise<void> {
  if (!draft.value) return;
  saving.value = true;
  try {
    const d = draft.value;
    await updateQualityProfile(d.id, {
      name: d.name.trim() || 'Quality Profile',
      media_type: d.media_type,
      mode: d.mode,
      upgrade_allowed: d.upgrade_allowed,
      cutoff_quality: d.cutoff_quality,
      min_format_score: d.min_format_score,
      cutoff_format_score: d.mode === 'simple' ? 0 : d.cutoff_format_score,
      min_upgrade_increment: d.min_upgrade_increment,
      qualities: d.qualities,
      format_scores: d.format_scores,
      simple_config: d.mode === 'simple' ? d.simple_config : null,
    });
    dirty.value = false;
    emit('notify', `Saved "${d.name}".`);
    emit('reload');
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to save profile.');
  } finally {
    saving.value = false;
  }
}

async function confirmDelete(): Promise<void> {
  if (!pendingDelete.value) return;
  deleting.value = true;
  try {
    await deleteQualityProfile(pendingDelete.value.id);
    emit('notify', `Deleted "${pendingDelete.value.name}".`);
    pendingDelete.value = null;
    selectedId.value = '';
    draft.value = null;
    emit('reload');
  } catch (err) {
    emit('error', err instanceof ApiClientError ? err.message : 'Failed to delete profile.');
  } finally {
    deleting.value = false;
  }
}

function handleProfileCreated(id: string, name: string): void {
  showCreateModal.value = false;
  selectedId.value = id;
  emit('notify', `Created "${name}".`);
  emit('reload');
}

onBeforeUnmount(() => {
  if (simTimer) clearTimeout(simTimer);
});
</script>

<template>
  <div class="space-y-4">
    <ProfileSelectorBar
      :mode="mode"
      :profiles="modeProfiles"
      :selected-id="selectedId"
      :expanded="showAllProfiles"
      :show-raw-scores="showRawScores"
      @update:expanded="showAllProfiles = $event"
      @update:show-raw-scores="showRawScores = $event"
      @select="selectProfile"
      @select-by-id="selectProfileById"
      @open-sync="emit('openSync')"
      @open-create="showCreateModal = true"
    />

    <div v-if="draft" class="grid gap-4 lg:grid-cols-12 items-start">
      <div class="min-w-0 lg:col-span-7 space-y-4">
        <ProfileOutcomeBanner
          :draft="draft"
          :dirty="dirty"
          :saving="saving"
          :simulation="simulation"
          @dirty="markDirty"
          @discard="discardDraft"
          @save="saveProfile"
          @request-delete="pendingDelete = draft"
        />

        <SimpleModeEditor
          v-if="draft.mode === 'simple'"
          :draft="draft"
          :definitions="definitions"
          @dirty="markDirty"
          @resimulate="runSimulation"
          @open-size-limits="emit('openSizeLimits')"
          @definitions-updated="emit('definitionsUpdated', $event)"
          @notify="emit('notify', $event)"
          @error="emit('error', $event)"
        />

        <AdvancedModeEditor
          v-else
          :draft="draft"
          :formats="formats"
          :definitions="definitions"
          :show-raw-scores="showRawScores"
          @dirty="markDirty"
          @reload="emit('reload')"
          @notify="emit('notify', $event)"
          @error="emit('error', $event)"
        />
      </div>

      <LiveReleaseSimulator
        :simulation="simulation"
        :simulating="simulating"
        :show-raw-scores="showRawScores"
        :custom-release-title="customReleaseTitle"
        :custom-size-gb="customSizeGb"
        @update:custom-release-title="customReleaseTitle = $event"
        @update:custom-size-gb="customSizeGb = $event"
        @run="runSimulation"
      />
    </div>

    <CreateProfileModal
      :open="showCreateModal"
      :mode="mode"
      @close="showCreateModal = false"
      @created="handleProfileCreated"
      @error="emit('error', $event)"
    />

    <ConfirmModal
      :open="pendingDelete !== null"
      title="Delete Quality Profile"
      :message="`Delete &quot;${pendingDelete?.name ?? ''}&quot;? Targets using it will fall back to the default profile.`"
      confirm-label="Delete"
      danger
      :busy="deleting"
      @confirm="confirmDelete"
      @close="pendingDelete = null"
    />
  </div>
</template>
