<script setup lang="ts">
import { reactive, ref, watch } from 'vue';
import { Loader2 } from 'lucide-vue-next';
import ArchitecturalModal from '@/components/primitives/ArchitecturalModal.vue';
import { createLibrary, updateLibrary, type LibraryResponse } from '@/api/libraries';
import type { MediaType } from '@/api/media';
import type { QualityProfileResponse } from '@/api/quality';
import type { MinimumAvailability, MonitorPreset } from '@/api/targets';
import { ApiClientError } from '@/lib/api';

const props = withDefaults(
  defineProps<{
    open: boolean;
    editing?: LibraryResponse | null;
    profiles: QualityProfileResponse[];
    preset?: { name?: string; media_type?: MediaType; root_folder?: string } | null;
  }>(),
  { editing: null, preset: null },
);

const emit = defineEmits<{
  close: [];
  saved: [library: LibraryResponse];
}>();

const saving = ref(false);
const error = ref('');

const form = reactive({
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

watch(
  () => [props.open, props.editing, props.preset] as const,
  ([isOpen, lib, preset]) => {
    if (!isOpen) return;
    error.value = '';
    if (lib) {
      form.name = lib.name;
      form.media_type = lib.media_type;
      form.default_quality_profile_id = lib.default_quality_profile_id ? String(lib.default_quality_profile_id) : '';
      form.default_monitor_preset = lib.default_monitor_preset;
      form.default_minimum_availability = lib.default_minimum_availability;
      form.default_use_season_folders = lib.default_use_season_folders;
      form.monitor_on_scan = lib.monitor_on_scan;
      form.enabled = lib.enabled;
      form.initial_root_folder = '';
    } else {
      form.name = preset?.name ?? '';
      form.media_type = preset?.media_type ?? 'movie';
      form.default_quality_profile_id = props.profiles[0] ? String(props.profiles[0].id) : '';
      form.default_monitor_preset = 'all';
      form.default_minimum_availability = 'released';
      form.default_use_season_folders = true;
      form.monitor_on_scan = true;
      form.enabled = true;
      form.initial_root_folder = preset?.root_folder ?? '';
    }
  },
  { immediate: true },
);

async function submit(): Promise<void> {
  if (!form.name.trim()) {
    error.value = 'Library name is required.';
    return;
  }
  saving.value = true;
  error.value = '';
  try {
    const saved = props.editing
      ? await updateLibrary(String(props.editing.id), {
          name: form.name.trim(),
          default_quality_profile_id: form.default_quality_profile_id || null,
          default_monitor_preset: form.default_monitor_preset,
          default_minimum_availability: form.default_minimum_availability,
          default_use_season_folders: form.default_use_season_folders,
          monitor_on_scan: form.monitor_on_scan,
          enabled: form.enabled,
        })
      : await createLibrary({
          name: form.name.trim(),
          media_type: form.media_type,
          default_quality_profile_id: form.default_quality_profile_id || null,
          default_monitor_preset: form.default_monitor_preset,
          default_minimum_availability: form.default_minimum_availability,
          default_use_season_folders: form.default_use_season_folders,
          monitor_on_scan: form.monitor_on_scan,
          enabled: form.enabled,
          root_folders: form.initial_root_folder.trim() ? [form.initial_root_folder.trim()] : [],
        });
    emit('saved', saved);
    emit('close');
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save library.';
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <ArchitecturalModal
    :open="open"
    :title="editing ? 'Edit Library' : 'Add Library'"
    size="md"
    :busy="saving"
    @close="emit('close')"
  >
    <form class="space-y-4" @submit.prevent="submit">
      <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
        <label class="block space-y-1">
          <span class="micro-label">Name</span>
          <input v-model="form.name" type="text" class="field text-base sm:text-sm" required />
        </label>
        <label class="block space-y-1">
          <span class="micro-label">Media Type</span>
          <select v-model="form.media_type" class="field text-base sm:text-sm" :disabled="Boolean(editing)">
            <option value="movie">Movies</option>
            <option value="series">TV Series</option>
            <option value="anime">Anime</option>
          </select>
        </label>
      </div>

      <label v-if="!editing" class="block space-y-1">
        <span class="micro-label">Initial Root Folder</span>
        <input
          v-model="form.initial_root_folder"
          type="text"
          class="field font-mono text-base sm:text-sm"
          placeholder="/media/movies"
        />
      </label>

      <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
        <label class="block space-y-1">
          <span class="micro-label">Default Quality Profile</span>
          <select v-model="form.default_quality_profile_id" class="field text-base sm:text-sm">
            <option value="">None</option>
            <option v-for="p in profiles" :key="String(p.id)" :value="String(p.id)">{{ p.name }}</option>
          </select>
        </label>
        <label class="block space-y-1">
          <span class="micro-label">Default Monitor Preset</span>
          <select v-model="form.default_monitor_preset" class="field text-base sm:text-sm">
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
          <input v-model="form.enabled" type="checkbox" class="accent-[var(--accent)]" />
          <span>Enabled</span>
        </label>
        <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
          <input v-model="form.monitor_on_scan" type="checkbox" class="accent-[var(--accent)]" />
          <span>Monitor on Scan</span>
        </label>
        <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
          <input v-model="form.default_use_season_folders" type="checkbox" class="accent-[var(--accent)]" />
          <span>Season Folders</span>
        </label>
      </div>

      <p v-if="error" class="alert alert-err" role="alert">{{ error }}</p>
    </form>

    <template #footer>
      <button type="button" class="btn" :disabled="saving" @click="emit('close')">Cancel</button>
      <button type="button" class="btn btn-primary" :disabled="saving" @click="submit">
        <Loader2 v-if="saving" class="h-3.5 w-3.5 animate-spin" />
        <span>Save</span>
      </button>
    </template>
  </ArchitecturalModal>
</template>
