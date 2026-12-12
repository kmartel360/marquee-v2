<script setup lang="ts">
import { ref, watch } from 'vue';
import { Loader2, Trash2, Zap } from 'lucide-vue-next';
import ArchitecturalModal from '@/components/primitives/ArchitecturalModal.vue';
import { automaticSearch } from '@/api/acquisition';
import { listQualityProfiles, type QualityProfileResponse } from '@/api/quality';
import { listTags, type TagResponse } from '@/api/tags';
import { bulkEditTargets, deleteTarget, type MinimumAvailability } from '@/api/targets';
import { ApiClientError } from '@/lib/api';
import { qualityProfileOptionLabel } from '@/lib/quality';

const props = defineProps<{
  open: boolean;
  targetIds: string[];
}>();

const emit = defineEmits<{
  close: [];
  saved: [];
}>();

const profiles = ref<QualityProfileResponse[]>([]);
const tags = ref<TagResponse[]>([]);

const monitoredChoice = ref<'unchanged' | 'true' | 'false'>('unchanged');
const profileId = ref<string>('');
const minAvailability = ref<'' | MinimumAvailability>('');
const addTagId = ref<string>('');
const removeTagId = ref<string>('');
const saving = ref(false);
const searchingBulk = ref(false);
const deletingBulk = ref(false);
const confirmBulkDelete = ref(false);
const addExclusionsOnDelete = ref(false);
const errorMsg = ref('');
const statusMsg = ref('');

async function loadOptions(): Promise<void> {
  try {
    const [p, t] = await Promise.all([listQualityProfiles(), listTags()]);
    profiles.value = p;
    tags.value = t;
  } catch {
    // non-fatal
  }
}

async function applyBulk(): Promise<void> {
  if (props.targetIds.length === 0) return;
  saving.value = true;
  errorMsg.value = '';
  try {
    await bulkEditTargets({
      target_ids: props.targetIds,
      monitored:
        monitoredChoice.value === 'unchanged' ? undefined : monitoredChoice.value === 'true',
      quality_profile_id: profileId.value || undefined,
      minimum_availability: minAvailability.value || undefined,
      add_tag_ids: addTagId.value ? [addTagId.value] : undefined,
      remove_tag_ids: removeTagId.value ? [removeTagId.value] : undefined,
    });
    emit('saved');
    emit('close');
  } catch (err) {
    errorMsg.value = err instanceof ApiClientError ? err.message : 'Bulk update failed.';
  } finally {
    saving.value = false;
  }
}

async function runBulkSearch(): Promise<void> {
  if (props.targetIds.length === 0) return;
  searchingBulk.value = true;
  errorMsg.value = '';
  statusMsg.value = '';
  let ok = 0;
  try {
    for (const tid of props.targetIds) {
      await automaticSearch({ version_target_id: tid });
      ok += 1;
    }
    statusMsg.value = `Triggered automatic search for ${ok} target(s).`;
  } catch (err) {
    errorMsg.value = err instanceof ApiClientError ? err.message : 'Bulk search failed.';
  } finally {
    searchingBulk.value = false;
  }
}

async function runBulkDelete(): Promise<void> {
  if (props.targetIds.length === 0) return;
  deletingBulk.value = true;
  errorMsg.value = '';
  try {
    for (const tid of props.targetIds) {
      await deleteTarget(tid, addExclusionsOnDelete.value);
    }
    confirmBulkDelete.value = false;
    emit('saved');
    emit('close');
  } catch (err) {
    errorMsg.value = err instanceof ApiClientError ? err.message : 'Bulk remove failed.';
  } finally {
    deletingBulk.value = false;
  }
}

watch(
  () => props.open,
  (isOpen) => {
    if (!isOpen) return;
    errorMsg.value = '';
    statusMsg.value = '';
    confirmBulkDelete.value = false;
    addExclusionsOnDelete.value = false;
    monitoredChoice.value = 'unchanged';
    profileId.value = '';
    minAvailability.value = '';
    addTagId.value = '';
    removeTagId.value = '';
    void loadOptions();
  },
);
</script>

<template>
  <ArchitecturalModal
    :open="open"
    :title="`Mass Edit (${targetIds.length} selected)`"
    size="md"
    @close="emit('close')"
  >
    <div class="space-y-4">
      <p class="text-xs text-muted">
        Only fields you change below will be updated across the selected targets.
      </p>

      <div
        v-if="errorMsg"
        role="alert"
        class="border border-err/50 bg-err-soft px-3 py-2 text-xs text-err rounded-ui"
      >
        {{ errorMsg }}
      </div>

      <div
        v-if="statusMsg"
        role="status"
        class="border border-ok/40 bg-ok-soft px-3 py-2 text-xs font-mono text-ok rounded-ui"
      >
        {{ statusMsg }}
      </div>

      <div class="grid gap-3 sm:grid-cols-2">
        <div class="space-y-1">
          <label class="block micro-label">Monitoring</label>
          <select
            v-model="monitoredChoice"
            class="h-10 sm:h-9 w-full border border-border bg-bg px-2.5 text-base sm:text-sm text-fg rounded-ui"
          >
            <option value="unchanged">No Change</option>
            <option value="true">Monitor</option>
            <option value="false">Unmonitor</option>
          </select>
        </div>

        <div class="space-y-1">
          <label class="block micro-label">Quality Profile</label>
          <select
            v-model="profileId"
            class="h-10 sm:h-9 w-full border border-border bg-bg px-2.5 text-base sm:text-sm text-fg rounded-ui"
          >
            <option value="">No Change</option>
            <option v-for="p in profiles" :key="String(p.id)" :value="String(p.id)">
              {{ qualityProfileOptionLabel(p) }}
            </option>
          </select>
        </div>

        <div class="space-y-1">
          <label class="block micro-label">Minimum Availability</label>
          <select
            v-model="minAvailability"
            class="h-10 sm:h-9 w-full border border-border bg-bg px-2.5 text-base sm:text-sm text-fg rounded-ui"
          >
            <option value="">No Change</option>
            <option value="announced">Announced</option>
            <option value="in_cinemas">In Cinemas</option>
            <option value="released">Released</option>
          </select>
        </div>

        <div class="space-y-1">
          <label class="block micro-label">Add Tag</label>
          <select
            v-model="addTagId"
            class="h-10 sm:h-9 w-full border border-border bg-bg px-2.5 text-base sm:text-sm text-fg rounded-ui"
          >
            <option value="">None</option>
            <option v-for="t in tags" :key="String(t.id)" :value="String(t.id)">
              {{ t.name }}
            </option>
          </select>
        </div>

        <div class="space-y-1 sm:col-span-2">
          <label class="block micro-label">Remove Tag</label>
          <select
            v-model="removeTagId"
            class="h-10 sm:h-9 w-full border border-border bg-bg px-2.5 text-base sm:text-sm text-fg rounded-ui"
          >
            <option value="">None</option>
            <option v-for="t in tags" :key="String(t.id)" :value="String(t.id)">
              {{ t.name }}
            </option>
          </select>
        </div>
      </div>

      <!-- Bulk Actions: Search & Remove -->
      <div class="border-t border-border pt-3 space-y-2.5">
        <span class="micro-label">BULK ACTIONS</span>
        <div class="flex flex-wrap items-center gap-2">
          <button
            type="button"
            class="btn btn-sm"
            :disabled="searchingBulk || saving || deletingBulk || targetIds.length === 0"
            @click="runBulkSearch"
          >
            <Loader2 v-if="searchingBulk" class="h-3.5 w-3.5 animate-spin" />
            <Zap v-else class="h-3.5 w-3.5" />
            <span>Auto-Search Selected ({{ targetIds.length }})</span>
          </button>
          <button
            type="button"
            class="btn btn-sm text-err"
            :disabled="deletingBulk || saving || targetIds.length === 0"
            @click="confirmBulkDelete = !confirmBulkDelete"
          >
            <Trash2 class="h-3.5 w-3.5" />
            <span>Remove Selected…</span>
          </button>
        </div>

        <div
          v-if="confirmBulkDelete"
          class="border border-err/40 bg-err-soft rounded-ui p-3 space-y-2.5 text-xs"
        >
          <p class="text-err font-medium">
            Remove {{ targetIds.length }} target(s) from Marquee? Files on disk will be preserved.
          </p>
          <label class="inline-flex items-center gap-2 text-fg cursor-pointer">
            <input v-model="addExclusionsOnDelete" type="checkbox" class="accent-[var(--accent)]" />
            <span>Add removed items to import exclusion list</span>
          </label>
          <div class="flex gap-2">
            <button
              type="button"
              class="btn btn-sm bg-err text-white border-err"
              :disabled="deletingBulk"
              @click="runBulkDelete"
            >
              <Loader2 v-if="deletingBulk" class="h-3.5 w-3.5 animate-spin" />
              <span>Confirm Remove ({{ targetIds.length }})</span>
            </button>
            <button type="button" class="btn btn-sm" @click="confirmBulkDelete = false">Cancel</button>
          </div>
        </div>
      </div>
    </div>

    <template #footer>
      <div class="flex items-center justify-end gap-2">
        <button
          type="button"
          class="h-9 border border-border bg-bg px-3.5 text-xs font-medium text-fg hover:border-border-strong rounded-ui cursor-pointer"
          @click="emit('close')"
        >
          Cancel
        </button>
        <button
          type="button"
          :disabled="saving || targetIds.length === 0"
          class="inline-flex h-9 items-center gap-1.5 bg-accent px-4 text-xs font-semibold text-accent-fg rounded-ui cursor-pointer disabled:opacity-50"
          @click="applyBulk"
        >
          <Loader2 v-if="saving" class="h-3.5 w-3.5 animate-spin" />
          Apply Changes
        </button>
      </div>
    </template>
  </ArchitecturalModal>
</template>
