<script setup lang="ts">
import { computed, onMounted, ref } from 'vue';
import { useRouter } from 'vue-router';
import {
  ArrowLeft,
  ArrowRight,
  Check,
  CheckCircle2,
  Eye,
  EyeOff,
  FlaskConical,
  Loader2,
  Plus,
  Rocket,
  Sparkles,
  Zap,
} from 'lucide-vue-next';
import MarqueeLogo from '@/components/MarqueeLogo.vue';
import DownloadClientFormModal from '@/components/settings/DownloadClientFormModal.vue';
import IndexerFormModal from '@/components/settings/IndexerFormModal.vue';
import LibraryFormModal from '@/components/settings/LibraryFormModal.vue';
import MediaServerFormModal from '@/components/settings/MediaServerFormModal.vue';
import {
  listDownloadClients,
  listIndexers,
  testDownloadClient,
  testIndexer,
  type DownloadClientResponse,
  type DownloadClientType,
  type IndexerResponse,
} from '@/api/acquisition';
import {
  listMediaServers,
  testMediaServer,
  type MediaServerResponse,
  type MediaServerType,
} from '@/api/integrations';
import { listLibraries, scanAllLibraries, type LibraryResponse } from '@/api/libraries';
import type { MediaType } from '@/api/media';
import { listQualityProfiles, type QualityProfileResponse } from '@/api/quality';
import { useMetadataSettingsForm } from '@/composables/useMetadataSettingsForm';
import { ApiClientError } from '@/lib/api';
import { useAuthStore } from '@/stores/auth';
import { useShellStore } from '@/stores/shell';

type WizardMode = 'quick' | 'full';
type WizardStep = 'metadata' | 'libraries' | 'downloads' | 'indexers' | 'media_servers' | 'finish';

const router = useRouter();
const auth = useAuthStore();
const shell = useShellStore();

// Pre-auth admin creation state
const phase = ref<'welcome' | 'admin' | 'wizard'>(auth.isAuthenticated ? 'wizard' : 'welcome');
const wizardMode = ref<WizardMode>('full');
const username = ref('');
const email = ref('');
const password = ref('');
const confirmPassword = ref('');
const showPassword = ref(false);
const showConfirmPassword = ref(false);
const adminError = ref('');
const creatingAdmin = ref(false);

const passwordMismatch = computed(
  () => confirmPassword.value.length > 0 && password.value !== confirmPassword.value,
);
const passwordMatched = computed(
  () => confirmPassword.value.length > 0 && password.value === confirmPassword.value,
);

// Post-auth wizard state
const currentStep = ref<WizardStep>('metadata');
const stepFeedback = ref('');
const stepError = ref('');
const testingId = ref<string | null>(null);
const scanningOnFinish = ref(false);

// Shared metadata composable (same source of truth as MetadataSettingsView)
const metadata = useMetadataSettingsForm();
const showMetadataKeys = ref(false);

const METADATA_LANGUAGES = [
  { value: 'en-US', label: 'English (US)' },
  { value: 'en-GB', label: 'English (UK)' },
  { value: 'de-DE', label: 'German (de-DE)' },
  { value: 'fr-FR', label: 'French (fr-FR)' },
  { value: 'es-ES', label: 'Spanish (es-ES)' },
  { value: 'it-IT', label: 'Italian (it-IT)' },
  { value: 'pt-BR', label: 'Portuguese (pt-BR)' },
  { value: 'nl-NL', label: 'Dutch (nl-NL)' },
  { value: 'ja-JP', label: 'Japanese (ja-JP)' },
  { value: 'ko-KR', label: 'Korean (ko-KR)' },
  { value: 'zh-CN', label: 'Chinese (zh-CN)' },
];

const METADATA_REGIONS = [
  { value: 'US', label: 'United States (US)' },
  { value: 'GB', label: 'United Kingdom (GB)' },
  { value: 'CA', label: 'Canada (CA)' },
  { value: 'AU', label: 'Australia (AU)' },
  { value: 'DE', label: 'Germany (DE)' },
  { value: 'FR', label: 'France (FR)' },
  { value: 'ES', label: 'Spain (ES)' },
  { value: 'JP', label: 'Japan (JP)' },
];

// Loaded resources
const libraries = ref<LibraryResponse[]>([]);
const profiles = ref<QualityProfileResponse[]>([]);
const clients = ref<DownloadClientResponse[]>([]);
const indexers = ref<IndexerResponse[]>([]);
const mediaServers = ref<MediaServerResponse[]>([]);

// Shared Settings modals
const libModalOpen = ref(false);
const libPreset = ref<{ name?: string; media_type?: MediaType; root_folder?: string } | null>(null);
const clientModalOpen = ref(false);
const clientInitialType = ref<DownloadClientType | null>(null);
const indexerModalOpen = ref(false);
const serverModalOpen = ref(false);
const serverInitialType = ref<MediaServerType | null>(null);

const steps = computed<Array<{ id: WizardStep; label: string }>>(() => {
  if (wizardMode.value === 'quick') {
    return [
      { id: 'metadata', label: 'Metadata' },
      { id: 'libraries', label: 'Libraries' },
      { id: 'finish', label: 'Finish' },
    ];
  }
  return [
    { id: 'metadata', label: 'Metadata' },
    { id: 'libraries', label: 'Libraries' },
    { id: 'downloads', label: 'Download Clients' },
    { id: 'indexers', label: 'Indexers' },
    { id: 'media_servers', label: 'Media Servers' },
    { id: 'finish', label: 'Finish' },
  ];
});

const currentStepIndex = computed(() => steps.value.findIndex((s) => s.id === currentStep.value));

async function loadWizardResources(): Promise<void> {
  const [libsRes, profsRes, clientsRes, idxRes, srvRes] = await Promise.allSettled([
    listLibraries(),
    listQualityProfiles(),
    listDownloadClients(),
    listIndexers(),
    listMediaServers(),
  ]);
  if (libsRes.status === 'fulfilled') libraries.value = libsRes.value;
  if (profsRes.status === 'fulfilled') profiles.value = profsRes.value;
  if (clientsRes.status === 'fulfilled') clients.value = clientsRes.value;
  if (idxRes.status === 'fulfilled') indexers.value = idxRes.value;
  if (srvRes.status === 'fulfilled') mediaServers.value = srvRes.value;
  await metadata.load();
}

async function submitAdmin(): Promise<void> {
  adminError.value = '';
  if (password.value !== confirmPassword.value) {
    adminError.value = 'Passwords do not match.';
    return;
  }
  creatingAdmin.value = true;
  try {
    await auth.setup({
      username: username.value.trim(),
      email: email.value.trim() || null,
      password: password.value,
    });
    await shell.initShellTelemetry();
    phase.value = 'wizard';
    currentStep.value = 'metadata';
    await router.replace('/setup?wizard=1');
    await loadWizardResources();
  } catch (err) {
    adminError.value = err instanceof ApiClientError ? err.message : 'Unable to create admin account.';
  } finally {
    creatingAdmin.value = false;
  }
}

function nextStep(): void {
  stepError.value = '';
  stepFeedback.value = '';
  const next = steps.value[currentStepIndex.value + 1];
  if (next) currentStep.value = next.id;
}

function prevStep(): void {
  stepError.value = '';
  stepFeedback.value = '';
  const prev = steps.value[currentStepIndex.value - 1];
  if (prev) currentStep.value = prev.id;
}

async function saveMetadataAndContinue(): Promise<void> {
  const ok = await metadata.save();
  if (ok) nextStep();
}

function openLibraryPreset(name: string, media_type: MediaType, root_folder: string): void {
  libPreset.value = { name, media_type, root_folder };
  libModalOpen.value = true;
}

function openClientPreset(type: DownloadClientType): void {
  clientInitialType.value = type;
  clientModalOpen.value = true;
}

function openServerPreset(type: MediaServerType): void {
  serverInitialType.value = type;
  serverModalOpen.value = true;
}

async function handleTestClient(c: DownloadClientResponse): Promise<void> {
  testingId.value = `client-${c.id}`;
  stepError.value = '';
  stepFeedback.value = '';
  try {
    const res = await testDownloadClient(String(c.id));
    stepFeedback.value = `Connected to "${c.name}" (${res.version || 'OK'}).`;
  } catch (err) {
    stepError.value = err instanceof ApiClientError ? err.message : `Test failed for "${c.name}".`;
  } finally {
    testingId.value = null;
  }
}

async function handleTestIndexer(i: IndexerResponse): Promise<void> {
  testingId.value = `idx-${i.id}`;
  stepError.value = '';
  stepFeedback.value = '';
  try {
    const caps = await testIndexer(String(i.id));
    stepFeedback.value = `Indexer "${i.name}" OK (${caps.categories.length} categories).`;
  } catch (err) {
    stepError.value = err instanceof ApiClientError ? err.message : `Test failed for "${i.name}".`;
  } finally {
    testingId.value = null;
  }
}

async function handleTestServer(s: MediaServerResponse): Promise<void> {
  testingId.value = `srv-${s.id}`;
  stepError.value = '';
  stepFeedback.value = '';
  try {
    const res = await testMediaServer(String(s.id));
    stepFeedback.value = `Connected to ${res.server_name} (${res.libraries.length} libraries).`;
  } catch (err) {
    stepError.value = err instanceof ApiClientError ? err.message : `Test failed for "${s.name}".`;
  } finally {
    testingId.value = null;
  }
}

async function finishWizard(triggerScan: boolean): Promise<void> {
  if (triggerScan && libraries.value.length > 0) {
    scanningOnFinish.value = true;
    try {
      await scanAllLibraries();
    } catch {
      // Non-fatal
    } finally {
      scanningOnFinish.value = false;
    }
  }
  await shell.refreshLibraries();
  await router.replace('/');
}

onMounted(() => {
  if (auth.isAuthenticated) {
    phase.value = 'wizard';
    void loadWizardResources();
  }
});
</script>

<template>
  <div class="flex min-h-dvh items-center justify-center bg-bg px-4 py-8 text-fg">
    <div class="w-full max-w-2xl border border-border-strong bg-card rounded-ui overflow-hidden">
      <!-- Top Brand Bar -->
      <header class="flex items-center justify-between gap-3 border-b border-border bg-rail px-5 py-4 text-rail-fg">
        <MarqueeLogo />
        <button
          v-if="phase === 'wizard'"
          type="button"
          class="font-mono text-xs text-rail-muted hover:text-rail-fg cursor-pointer"
          @click="finishWizard(false)"
        >
          Skip to Dashboard →
        </button>
      </header>

      <!-- Phase 1: Welcome & Mode Picker -->
      <div v-if="phase === 'welcome'" class="p-6 space-y-5">
        <div class="space-y-1.5">
          <div class="micro-label">FIRST-RUN SETUP</div>
          <h1 class="text-xl font-semibold tracking-tight text-fg">Welcome to Marquee v2</h1>
          <p class="text-sm text-muted">
            Create your administrator account and optionally walk through configuring TMDB, libraries, download clients, indexers, and media servers.
          </p>
        </div>

        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <button
            type="button"
            class="text-left p-4 border rounded-ui space-y-1.5 cursor-pointer transition-colors"
            :class="wizardMode === 'quick' ? 'border-accent bg-obi' : 'border-border bg-bg hover:border-border-strong'"
            @click="wizardMode = 'quick'"
          >
            <div class="flex items-center gap-2 text-sm font-semibold text-fg">
              <Zap class="h-4 w-4 text-accent" />
              <span>Quick Setup</span>
            </div>
            <p class="text-xs text-muted">Admin account, TMDB metadata, and your first media libraries.</p>
          </button>

          <button
            type="button"
            class="text-left p-4 border rounded-ui space-y-1.5 cursor-pointer transition-colors"
            :class="wizardMode === 'full' ? 'border-accent bg-obi' : 'border-border bg-bg hover:border-border-strong'"
            @click="wizardMode = 'full'"
          >
            <div class="flex items-center gap-2 text-sm font-semibold text-fg">
              <Sparkles class="h-4 w-4 text-accent" />
              <span>Full Guided Setup</span>
            </div>
            <p class="text-xs text-muted">Complete stack: Metadata, Libraries, Download Clients, Indexers, and Media Servers.</p>
          </button>
        </div>

        <div class="flex justify-end">
          <button type="button" class="btn btn-primary" @click="phase = 'admin'">
            <span>Create Admin Account</span>
            <ArrowRight class="h-3.5 w-3.5" />
          </button>
        </div>
      </div>

      <!-- Phase 2: Create Initial Admin Account -->
      <form v-else-if="phase === 'admin'" class="p-6 space-y-4" @submit.prevent="submitAdmin">
        <div class="space-y-1">
          <div class="micro-label">STEP 0 · ADMINISTRATOR</div>
          <h1 class="text-lg font-semibold tracking-tight text-fg">Create Admin Account</h1>
          <p class="text-xs text-muted">This account owns full system and RBAC permissions.</p>
        </div>

        <p v-if="adminError" class="alert alert-err" role="alert">{{ adminError }}</p>

        <div class="flex flex-col gap-1.5">
          <label for="setup-username" class="micro-label block">Username</label>
          <input
            id="setup-username"
            v-model="username"
            name="username"
            type="text"
            autocomplete="username"
            required
            class="field text-base sm:text-sm"
          />
        </div>
        <div class="flex flex-col gap-1.5">
          <label for="setup-email" class="micro-label block">Email (optional)</label>
          <input
            id="setup-email"
            v-model="email"
            name="email"
            type="email"
            autocomplete="email"
            class="field text-base sm:text-sm"
          />
        </div>
        <div class="flex flex-col gap-1.5">
          <label for="setup-password" class="micro-label block">Password</label>
          <div class="relative">
            <input
              id="setup-password"
              v-model="password"
              name="password"
              :type="showPassword ? 'text' : 'password'"
              autocomplete="new-password"
              required
              class="field pr-11 text-base sm:text-sm"
            />
            <button
              type="button"
              class="absolute right-1.5 top-1/2 -translate-y-1/2 flex h-8 w-8 items-center justify-center rounded-ui text-muted hover:text-fg cursor-pointer"
              :aria-label="showPassword ? 'Hide password' : 'Show password'"
              :aria-pressed="showPassword"
              @click="showPassword = !showPassword"
            >
              <EyeOff v-if="showPassword" class="h-4 w-4" />
              <Eye v-else class="h-4 w-4" />
            </button>
          </div>
        </div>
        <div class="flex flex-col gap-1.5">
          <label for="setup-confirm-password" class="micro-label block">Confirm Password</label>
          <div class="relative">
            <input
              id="setup-confirm-password"
              v-model="confirmPassword"
              name="confirm-password"
              :type="showConfirmPassword ? 'text' : 'password'"
              autocomplete="new-password"
              required
              class="field pr-11 text-base sm:text-sm"
              :class="passwordMismatch ? 'border-err focus:border-err' : ''"
            />
            <button
              type="button"
              class="absolute right-1.5 top-1/2 -translate-y-1/2 flex h-8 w-8 items-center justify-center rounded-ui text-muted hover:text-fg cursor-pointer"
              :aria-label="showConfirmPassword ? 'Hide confirm password' : 'Show confirm password'"
              :aria-pressed="showConfirmPassword"
              @click="showConfirmPassword = !showConfirmPassword"
            >
              <EyeOff v-if="showConfirmPassword" class="h-4 w-4" />
              <Eye v-else class="h-4 w-4" />
            </button>
          </div>
          <p v-if="passwordMismatch" class="text-xs text-err font-mono" role="alert">
            Passwords do not match.
          </p>
          <p v-else-if="passwordMatched" class="text-xs text-ok font-mono flex items-center gap-1">
            <Check class="h-3.5 w-3.5" />
            <span>Passwords match</span>
          </p>
        </div>

        <div class="flex items-center justify-between pt-2">
          <button type="button" class="btn" @click="phase = 'welcome'">
            <ArrowLeft class="h-3.5 w-3.5" />
            <span>Back</span>
          </button>
          <button
            type="submit"
            class="btn btn-primary"
            :disabled="creatingAdmin || passwordMismatch"
          >
            <Loader2 v-if="creatingAdmin" class="h-3.5 w-3.5 animate-spin" />
            <span>Create Admin &amp; Continue</span>
          </button>
        </div>
      </form>

      <!-- Phase 3: Guided Post-Auth Wizard -->
      <div v-else class="divide-y divide-border">
        <!-- Stepper Strip -->
        <nav class="flex items-center gap-1 overflow-x-auto bg-obi px-4 py-2.5" aria-label="Setup steps">
          <button
            v-for="(s, idx) in steps"
            :key="s.id"
            type="button"
            class="inline-flex items-center gap-1.5 px-2.5 py-1 font-mono text-[11px] rounded-ui whitespace-nowrap cursor-pointer"
            :class="
              s.id === currentStep
                ? 'bg-card border border-border-strong text-fg font-semibold'
                : idx < currentStepIndex
                  ? 'text-ok'
                  : 'text-muted hover:text-fg'
            "
            @click="currentStep = s.id"
          >
            <Check v-if="idx < currentStepIndex" class="h-3 w-3" />
            <span v-else>{{ idx + 1 }}.</span>
            <span>{{ s.label }}</span>
          </button>
        </nav>

        <div class="p-5 sm:p-6 space-y-4">
          <div
            v-if="stepFeedback || metadata.feedback.value"
            class="flex items-center gap-2 border border-ok/40 bg-ok-soft text-ok px-3 py-2 rounded-ui text-xs font-mono"
            role="status"
          >
            <CheckCircle2 class="h-4 w-4 shrink-0" />
            <span>{{ stepFeedback || metadata.feedback.value }}</span>
          </div>
          <p v-if="stepError || metadata.error.value" class="alert alert-err" role="alert">
            {{ stepError || metadata.error.value }}
          </p>

          <!-- Step 1: Metadata (uses shared useMetadataSettingsForm) -->
          <div v-if="currentStep === 'metadata'" class="space-y-4">
            <div>
              <h2 class="text-base font-semibold text-fg">Metadata Providers (TMDB / TVDB)</h2>
              <p class="text-xs text-muted mt-0.5">
                Required for poster artwork, search lookup, collections, and episode calendars.
              </p>
            </div>

            <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
              <div class="space-y-1">
                <label for="setup-tmdb-key" class="micro-label block">
                  TMDB API Key
                  <span v-if="metadata.hasTmdbKey.value" class="text-ok ml-1">(Configured)</span>
                </label>
                <div class="relative">
                  <input
                    id="setup-tmdb-key"
                    v-model="metadata.form.tmdb_api_key"
                    :type="showMetadataKeys ? 'text' : 'password'"
                    class="field pr-10 font-mono text-base sm:text-sm"
                    :placeholder="metadata.hasTmdbKey.value ? '•••••••• (saved)' : 'Enter TMDB v3 key or v4 token'"
                    autocomplete="off"
                  />
                  <button
                    type="button"
                    class="absolute right-2 top-1/2 -translate-y-1/2 text-muted hover:text-fg"
                    @click="showMetadataKeys = !showMetadataKeys"
                  >
                    <EyeOff v-if="showMetadataKeys" class="h-4 w-4" />
                    <Eye v-else class="h-4 w-4" />
                  </button>
                </div>
              </div>
              <div class="space-y-1">
                <label for="setup-tvdb-key" class="micro-label block">
                  TVDB API Key (optional)
                  <span v-if="metadata.hasTvdbKey.value" class="text-ok ml-1">(Configured)</span>
                </label>
                <input
                  id="setup-tvdb-key"
                  v-model="metadata.form.tvdb_api_key"
                  :type="showMetadataKeys ? 'text' : 'password'"
                  class="field font-mono text-base sm:text-sm"
                  :placeholder="metadata.hasTvdbKey.value ? '•••••••• (saved)' : 'Optional'"
                  autocomplete="off"
                />
              </div>
            </div>

            <div class="grid grid-cols-2 gap-3">
              <label class="block space-y-1">
                <span class="micro-label">Language</span>
                <select v-model="metadata.form.language" class="field text-base sm:text-sm">
                  <option v-for="opt in METADATA_LANGUAGES" :key="opt.value" :value="opt.value">
                    {{ opt.label }}
                  </option>
                </select>
              </label>
              <label class="block space-y-1">
                <span class="micro-label">Region</span>
                <select v-model="metadata.form.region" class="field text-base sm:text-sm">
                  <option v-for="opt in METADATA_REGIONS" :key="opt.value" :value="opt.value">
                    {{ opt.label }}
                  </option>
                </select>
              </label>
            </div>

            <div class="flex flex-wrap items-center gap-2">
              <button
                type="button"
                class="btn btn-sm"
                :disabled="Boolean(metadata.testing.value)"
                @click="metadata.runTest('tmdb')"
              >
                <FlaskConical class="h-3.5 w-3.5" />
                <span>Test TMDB</span>
              </button>
              <button
                type="button"
                class="btn btn-sm"
                :disabled="Boolean(metadata.testing.value)"
                @click="metadata.runTest('tvdb')"
              >
                <FlaskConical class="h-3.5 w-3.5" />
                <span>Test TVDB</span>
              </button>
            </div>
          </div>

          <!-- Step 2: Libraries (uses shared LibraryFormModal) -->
          <div v-else-if="currentStep === 'libraries'" class="space-y-4">
            <div>
              <h2 class="text-base font-semibold text-fg">Media Libraries &amp; Root Folders</h2>
              <p class="text-xs text-muted mt-0.5">Add your Movie, TV Series, or Anime libraries and point them at disk folders.</p>
            </div>

            <div class="flex flex-wrap gap-2">
              <button type="button" class="btn btn-sm" @click="openLibraryPreset('Movies', 'movie', '/media/movies')">
                <Plus class="h-3.5 w-3.5" />
                <span>Add Movies</span>
              </button>
              <button type="button" class="btn btn-sm" @click="openLibraryPreset('TV Shows', 'series', '/media/tv')">
                <Plus class="h-3.5 w-3.5" />
                <span>Add TV Shows</span>
              </button>
              <button type="button" class="btn btn-sm" @click="openLibraryPreset('Anime', 'anime', '/media/anime')">
                <Plus class="h-3.5 w-3.5" />
                <span>Add Anime</span>
              </button>
            </div>

            <div v-if="libraries.length" class="divide-y divide-border border border-border rounded-ui bg-bg">
              <div v-for="lib in libraries" :key="String(lib.id)" class="px-3.5 py-2.5 flex items-center justify-between gap-2 text-xs">
                <div class="min-w-0">
                  <span class="font-semibold text-fg">{{ lib.name }}</span>
                  <span class="font-mono text-[10px] uppercase text-muted ml-2">{{ lib.media_type }}</span>
                </div>
                <span class="font-mono text-[11px] text-muted">{{ lib.root_folders.length }} root(s)</span>
              </div>
            </div>
          </div>

          <!-- Step 3: Download Clients (uses shared DownloadClientFormModal) -->
          <div v-else-if="currentStep === 'downloads'" class="space-y-4">
            <div>
              <h2 class="text-base font-semibold text-fg">Download Clients</h2>
              <p class="text-xs text-muted mt-0.5">Connect qBittorrent, SABnzbd, Transmission, Deluge, or NZBGet.</p>
            </div>

            <div class="flex flex-wrap gap-2">
              <button type="button" class="btn btn-sm" @click="openClientPreset('qbittorrent')">
                <Plus class="h-3.5 w-3.5" />
                <span>qBittorrent</span>
              </button>
              <button type="button" class="btn btn-sm" @click="openClientPreset('sabnzbd')">
                <Plus class="h-3.5 w-3.5" />
                <span>SABnzbd</span>
              </button>
              <button type="button" class="btn btn-sm" @click="openClientPreset('transmission')">
                <Plus class="h-3.5 w-3.5" />
                <span>Transmission</span>
              </button>
              <button type="button" class="btn btn-sm" @click="openClientPreset('nzbget')">
                <Plus class="h-3.5 w-3.5" />
                <span>NZBGet</span>
              </button>
            </div>

            <div v-if="clients.length" class="divide-y divide-border border border-border rounded-ui bg-bg">
              <div v-for="c in clients" :key="String(c.id)" class="px-3.5 py-2.5 flex items-center justify-between gap-2 text-xs">
                <div class="min-w-0">
                  <span class="font-semibold text-fg">{{ c.name }}</span>
                  <span class="font-mono text-[10px] uppercase text-muted ml-2">{{ c.client_type }}</span>
                </div>
                <button type="button" class="btn btn-sm" :disabled="testingId === `client-${c.id}`" @click="handleTestClient(c)">
                  <FlaskConical class="h-3 w-3" />
                  <span>Test</span>
                </button>
              </div>
            </div>
          </div>

          <!-- Step 4: Indexers (uses shared IndexerFormModal) -->
          <div v-else-if="currentStep === 'indexers'" class="space-y-4">
            <div>
              <h2 class="text-base font-semibold text-fg">Indexers</h2>
              <p class="text-xs text-muted mt-0.5">Add Torznab, Newznab, or Prowlarr-backed indexers.</p>
            </div>

            <button type="button" class="btn btn-sm" @click="indexerModalOpen = true">
              <Plus class="h-3.5 w-3.5" />
              <span>Add Indexer</span>
            </button>

            <div v-if="indexers.length" class="divide-y divide-border border border-border rounded-ui bg-bg">
              <div v-for="i in indexers" :key="String(i.id)" class="px-3.5 py-2.5 flex items-center justify-between gap-2 text-xs">
                <div class="min-w-0">
                  <span class="font-semibold text-fg">{{ i.name }}</span>
                  <span class="font-mono text-[10px] uppercase text-muted ml-2">{{ i.protocol }}</span>
                </div>
                <button type="button" class="btn btn-sm" :disabled="testingId === `idx-${i.id}`" @click="handleTestIndexer(i)">
                  <FlaskConical class="h-3 w-3" />
                  <span>Test</span>
                </button>
              </div>
            </div>
          </div>

          <!-- Step 5: Media Servers (uses shared MediaServerFormModal) -->
          <div v-else-if="currentStep === 'media_servers'" class="space-y-4">
            <div>
              <h2 class="text-base font-semibold text-fg">Media Servers</h2>
              <p class="text-xs text-muted mt-0.5">Notify Plex, Jellyfin, or Emby automatically on new imports.</p>
            </div>

            <div class="flex flex-wrap gap-2">
              <button type="button" class="btn btn-sm" @click="openServerPreset('plex')">
                <Plus class="h-3.5 w-3.5" />
                <span>Add Plex</span>
              </button>
              <button type="button" class="btn btn-sm" @click="openServerPreset('jellyfin')">
                <Plus class="h-3.5 w-3.5" />
                <span>Add Jellyfin</span>
              </button>
              <button type="button" class="btn btn-sm" @click="openServerPreset('emby')">
                <Plus class="h-3.5 w-3.5" />
                <span>Add Emby</span>
              </button>
            </div>

            <div v-if="mediaServers.length" class="divide-y divide-border border border-border rounded-ui bg-bg">
              <div v-for="s in mediaServers" :key="String(s.id)" class="px-3.5 py-2.5 flex items-center justify-between gap-2 text-xs">
                <div class="min-w-0">
                  <span class="font-semibold text-fg">{{ s.name }}</span>
                  <span class="font-mono text-[10px] uppercase text-muted ml-2">{{ s.server_type }}</span>
                </div>
                <button type="button" class="btn btn-sm" :disabled="testingId === `srv-${s.id}`" @click="handleTestServer(s)">
                  <FlaskConical class="h-3 w-3" />
                  <span>Test</span>
                </button>
              </div>
            </div>
          </div>

          <!-- Step 6: Finish -->
          <div v-else class="space-y-4">
            <div class="flex items-center gap-2 text-fg">
              <Rocket class="h-5 w-5 text-accent" />
              <h2 class="text-base font-semibold">You're Ready to Launch</h2>
            </div>

            <div class="grid grid-cols-2 sm:grid-cols-3 gap-2.5 font-mono text-xs">
              <div class="border border-border bg-bg rounded-ui p-3">
                <div class="text-muted text-[10px]">TMDB METADATA</div>
                <div :class="metadata.hasTmdbKey.value ? 'text-ok' : 'text-muted'">
                  {{ metadata.hasTmdbKey.value ? 'Configured' : 'Skipped' }}
                </div>
              </div>
              <div class="border border-border bg-bg rounded-ui p-3">
                <div class="text-muted text-[10px]">LIBRARIES</div>
                <div class="text-fg">{{ libraries.length }} configured</div>
              </div>
              <div class="border border-border bg-bg rounded-ui p-3">
                <div class="text-muted text-[10px]">DOWNLOAD CLIENTS</div>
                <div class="text-fg">{{ clients.length }} configured</div>
              </div>
              <div class="border border-border bg-bg rounded-ui p-3">
                <div class="text-muted text-[10px]">INDEXERS</div>
                <div class="text-fg">{{ indexers.length }} configured</div>
              </div>
              <div class="border border-border bg-bg rounded-ui p-3">
                <div class="text-muted text-[10px]">MEDIA SERVERS</div>
                <div class="text-fg">{{ mediaServers.length }} configured</div>
              </div>
            </div>
          </div>
        </div>

        <!-- Footer Navigation -->
        <footer class="flex flex-wrap items-center justify-between gap-2 bg-obi px-5 py-3">
          <button
            type="button"
            class="btn"
            :disabled="currentStepIndex <= 0"
            @click="prevStep"
          >
            <ArrowLeft class="h-3.5 w-3.5" />
            <span>Back</span>
          </button>

          <div class="flex items-center gap-2">
            <template v-if="currentStep === 'metadata'">
              <button type="button" class="btn" @click="nextStep">Skip</button>
              <button
                type="button"
                class="btn btn-primary"
                :disabled="metadata.saving.value"
                @click="saveMetadataAndContinue"
              >
                <Loader2 v-if="metadata.saving.value" class="h-3.5 w-3.5 animate-spin" />
                <span>Save &amp; Continue</span>
              </button>
            </template>

            <template v-else-if="currentStep === 'finish'">
              <button
                v-if="libraries.length > 0"
                type="button"
                class="btn"
                :disabled="scanningOnFinish"
                @click="finishWizard(true)"
              >
                <Loader2 v-if="scanningOnFinish" class="h-3.5 w-3.5 animate-spin" />
                <span>Scan Libraries &amp; Open Dashboard</span>
              </button>
              <button type="button" class="btn btn-primary" @click="finishWizard(false)">
                <span>Open Dashboard</span>
                <ArrowRight class="h-3.5 w-3.5" />
              </button>
            </template>

            <button v-else type="button" class="btn btn-primary" @click="nextStep">
              <span>Continue</span>
              <ArrowRight class="h-3.5 w-3.5" />
            </button>
          </div>
        </footer>
      </div>
    </div>

    <!-- Shared Settings Modals (single source of truth with Settings views) -->
    <LibraryFormModal
      :open="libModalOpen"
      :profiles="profiles"
      :preset="libPreset"
      @close="libModalOpen = false"
      @saved="loadWizardResources()"
    />
    <DownloadClientFormModal
      :open="clientModalOpen"
      :initial-type="clientInitialType"
      @close="clientModalOpen = false"
      @saved="loadWizardResources()"
    />
    <IndexerFormModal
      :open="indexerModalOpen"
      :download-clients="clients"
      @close="indexerModalOpen = false"
      @saved="loadWizardResources()"
    />
    <MediaServerFormModal
      :open="serverModalOpen"
      :initial-type="serverInitialType"
      @close="serverModalOpen = false"
      @saved="loadWizardResources()"
    />
  </div>
</template>
