<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { ArrowRight, CheckCircle2, FolderSync, Loader2, ShieldAlert } from 'lucide-vue-next';
import SlideOverInspector from '@/components/primitives/SlideOverInspector.vue';
import {
  applyOrganize,
  previewOrganize,
  type OrganizePreviewItemResponse,
} from '@/api/mediaManagement';
import { ApiClientError } from '@/lib/api';

const props = withDefaults(
  defineProps<{
    open: boolean;
    targetId: string | null;
    targetLabel?: string | null;
    readOnlyMode?: boolean;
  }>(),
  {
    targetLabel: null,
    readOnlyMode: false,
  },
);

const emit = defineEmits<{
  close: [];
  applied: [];
}>();

const loading = ref(false);
const applying = ref(false);
const error = ref('');
const feedback = ref('');
const items = ref<OrganizePreviewItemResponse[]>([]);

const changedItems = computed(() => items.value.filter((i) => i.changed));
const unchangedCount = computed(() => items.value.length - changedItems.value.length);

async function loadPreview(): Promise<void> {
  if (!props.open || !props.targetId) return;
  loading.value = true;
  error.value = '';
  feedback.value = '';
  try {
    items.value = await previewOrganize(props.targetId);
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to preview rename plan.';
  } finally {
    loading.value = false;
  }
}

watch(
  () => [props.open, props.targetId],
  ([isOpen]) => {
    if (isOpen) void loadPreview();
  },
  { immediate: true },
);

async function handleApply(): Promise<void> {
  if (!props.targetId || props.readOnlyMode || changedItems.value.length === 0) return;
  applying.value = true;
  error.value = '';
  feedback.value = '';
  try {
    const res = await applyOrganize(props.targetId);
    feedback.value = `Rename job queued (#${res.job_id}). Files will update automatically on completion.`;
    emit('applied');
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to queue organize job.';
  } finally {
    applying.value = false;
  }
}
</script>

<template>
  <SlideOverInspector
    :open="open"
    title="Organize & Rename Preview"
    :subtitle="targetLabel || 'Version Target'"
    mode="overlay"
    width-class="sm:w-[540px]"
    @close="emit('close')"
  >
    <div class="space-y-4">
      <div
        v-if="readOnlyMode"
        class="flex items-start gap-2 border border-warn/40 bg-warn-soft text-warn p-3 rounded-ui text-xs"
      >
        <ShieldAlert class="h-4 w-4 shrink-0 mt-0.5" />
        <span>
          Read-Only Safe Mode is active. You can inspect the proposed paths below, but applying renames is disabled.
        </span>
      </div>

      <div v-if="loading" class="py-10 flex flex-col items-center justify-center gap-2 text-muted">
        <Loader2 class="h-5 w-5 animate-spin text-accent" />
        <span class="font-mono text-xs">Computing rename diff…</span>
      </div>

      <p v-else-if="error" class="alert alert-err" role="alert">{{ error }}</p>

      <template v-else>
        <div
          v-if="feedback"
          class="flex items-start gap-2 border border-ok/40 bg-ok-soft text-ok p-3 rounded-ui text-xs"
        >
          <CheckCircle2 class="h-4 w-4 shrink-0 mt-0.5" />
          <span>{{ feedback }}</span>
        </div>

        <div class="border border-border bg-obi px-3 py-2 rounded-ui font-mono text-xs text-muted tabular-nums">
          <strong class="text-fg">{{ changedItems.length }}</strong> to rename ·
          <strong class="text-fg">{{ unchangedCount }}</strong> already compliant
        </div>

        <div
          v-if="items.length === 0"
          class="border border-dashed border-border rounded-ui py-8 text-center text-xs text-muted"
        >
          No owned files found for this target.
        </div>

        <div
          v-else-if="changedItems.length === 0"
          class="border border-border bg-bg rounded-ui p-4 text-center text-xs text-ok font-mono"
        >
          All {{ items.length }} file(s) already match the configured naming scheme.
        </div>

        <div v-else class="space-y-2.5">
          <div
            v-for="item in changedItems"
            :key="String(item.media_file_id)"
            class="border border-border bg-bg rounded-ui p-3 space-y-1.5 font-mono text-xs min-w-0"
          >
            <div class="text-muted break-all line-through decoration-err/60">
              {{ item.current_relative_path }}
            </div>
            <div class="flex items-start gap-1.5 text-ok break-all">
              <ArrowRight class="h-3.5 w-3.5 shrink-0 mt-0.5" />
              <span>{{ item.proposed_relative_path }}</span>
            </div>
          </div>
        </div>
      </template>
    </div>

    <template #footer>
      <div class="flex items-center justify-end gap-2">
        <button type="button" class="btn" :disabled="applying" @click="emit('close')">
          Close
        </button>
        <button
          type="button"
          class="btn btn-primary"
          :disabled="applying || loading || readOnlyMode || changedItems.length === 0"
          @click="handleApply"
        >
          <Loader2 v-if="applying" class="h-3.5 w-3.5 animate-spin" />
          <FolderSync v-else class="h-3.5 w-3.5" />
          <span>Apply Rename ({{ changedItems.length }})</span>
        </button>
      </div>
    </template>
  </SlideOverInspector>
</template>
