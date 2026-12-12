<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import {
  Activity,
  AlertTriangle,
  Check,
  CheckCircle2,
  Copy,
  Globe,
  Info,
  Link2,
  Loader2,
  Plus,
  RefreshCw,
  RotateCcw,
  Save,
  SlidersHorizontal,
} from 'lucide-vue-next';
import PageTabs, { type PageTabItem } from '@/components/primitives/PageTabs.vue';
import {
  getGeneralSettings,
  getProxyDiagnostics,
  putGeneralSettings,
  type GeneralSettingsDto,
  type ProxyDiagnosticsResponse,
} from '@/api/settings';
import { ApiClientError, resolveBasePath } from '@/lib/api';
import { copyToClipboard } from '@/lib/clipboard';

const { t } = useI18n();

type NetworkTabId = 'proxy' | 'diagnostics';

interface ProxyPreset {
  id: string;
  label: string;
  cidrs: string;
  tip: string;
  snippet?: string;
}

const PROXY_PRESET_STORAGE_KEY = 'marquee.proxy_preset';

const proxyPresets = computed<ProxyPreset[]>(() => [
  {
    id: 'direct',
    label: t('settingsNetwork.presets.directLabel'),
    cidrs: '',
    tip: t('settingsNetwork.presets.directTip'),
  },
  {
    id: 'pangolin',
    label: t('settingsNetwork.presets.pangolinLabel'),
    cidrs: '127.0.0.1/32,172.16.0.0/12,10.0.0.0/8,192.168.0.0/16',
    tip: t('settingsNetwork.presets.pangolinTip'),
  },
  {
    id: 'npm',
    label: t('settingsNetwork.presets.npmLabel'),
    cidrs: '127.0.0.1/32,172.16.0.0/12,10.0.0.0/8,192.168.0.0/16',
    tip: t('settingsNetwork.presets.npmTip'),
    snippet:
      'proxy_set_header X-Forwarded-Proto $scheme;\nproxy_set_header X-Forwarded-Host $host;\nproxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;',
  },
  {
    id: 'caddy',
    label: t('settingsNetwork.presets.caddyLabel'),
    cidrs: '127.0.0.1/32,172.16.0.0/12',
    tip: t('settingsNetwork.presets.caddyTip'),
    snippet: 'marquee.example.com {\n    reverse_proxy marquee:9898\n}',
  },
  {
    id: 'traefik',
    label: t('settingsNetwork.presets.traefikLabel'),
    cidrs: '127.0.0.1/32,172.16.0.0/12,10.0.0.0/8',
    tip: t('settingsNetwork.presets.traefikTip'),
  },
  {
    id: 'cloudflare',
    label: t('settingsNetwork.presets.cloudflareLabel'),
    cidrs: '127.0.0.1/32,172.16.0.0/12,10.0.0.0/8,192.168.0.0/16',
    tip: t('settingsNetwork.presets.cloudflareTip'),
  },
  {
    id: 'tailscale',
    label: t('settingsNetwork.presets.tailscaleLabel'),
    cidrs: '127.0.0.1/32,::1/128,172.16.0.0/12',
    tip: t('settingsNetwork.presets.tailscaleTip'),
  },
  {
    id: 'custom',
    label: t('settingsNetwork.presets.customLabel'),
    cidrs: '',
    tip: t('settingsNetwork.presets.customTip'),
  },
]);

const tabs = computed<PageTabItem<NetworkTabId>[]>(() => [
  { id: 'proxy', label: t('settingsNetwork.tabProxy'), icon: Globe },
  { id: 'diagnostics', label: t('settingsNetwork.tabDiagnostics'), icon: Activity },
]);

const activeTab = ref<NetworkTabId>('proxy');
const loading = ref(true);
const refreshing = ref(false);
const savingProxy = ref(false);
const savingInstance = ref(false);
const error = ref('');
const feedback = ref('');
const copiedKey = ref<string | null>(null);

const savedGeneral = ref<GeneralSettingsDto | null>(null);
const diagnostics = ref<ProxyDiagnosticsResponse | null>(null);

const selectedPreset = ref('direct');
const publicUrlInput = ref('');
const trustedProxiesInput = ref('');
const frameAncestorsInput = ref("'self'");

const instanceForm = reactive({
  instance_name: 'Marquee',
  timezone: 'UTC',
  language: 'en',
  log_level: 'info',
  analytics_enabled: false,
});

const activePreset = computed(
  () =>
    proxyPresets.value.find((p) => p.id === selectedPreset.value) ??
    proxyPresets.value[proxyPresets.value.length - 1]!,
);

const isProxyDirty = computed(() => {
  const s = savedGeneral.value;
  if (!s) return false;
  return (
    publicUrlInput.value.trim().replace(/\/+$/, '') !== (s.public_url ?? '').trim().replace(/\/+$/, '') ||
    trustedProxiesInput.value.trim() !== (s.trusted_proxies ?? []).join(',') ||
    (frameAncestorsInput.value.trim() || "'self'") !== (s.frame_ancestors || "'self'")
  );
});

const isInstanceDirty = computed(() => {
  const s = savedGeneral.value;
  if (!s) return false;
  return (
    instanceForm.instance_name.trim() !== s.instance_name ||
    instanceForm.timezone.trim() !== s.timezone ||
    instanceForm.language.trim() !== s.language ||
    instanceForm.log_level !== s.log_level
  );
});

const restartRequiredForSubpath = computed(() => {
  const d = diagnostics.value;
  if (!d) return false;
  return (d.active_base_path ?? '') !== (d.mounted_base_path ?? '');
});

const effectiveOrigin = computed(() => {
  const configured = (
    savedGeneral.value?.public_url ||
    diagnostics.value?.active_public_url ||
    diagnostics.value?.effective_origin ||
    ''
  )
    .trim()
    .replace(/\/+$/, '');
  if (configured) return configured;
  return typeof window !== 'undefined' ? window.location.origin : 'http://localhost:9898';
});

const headerRows = computed(() => {
  const h = diagnostics.value?.observed_headers;
  if (!h) return [];
  return [
    { name: 'Host', value: h.host },
    { name: 'X-Forwarded-For', value: h.x_forwarded_for },
    { name: 'X-Forwarded-Proto', value: h.x_forwarded_proto },
    { name: 'X-Forwarded-Host', value: h.x_forwarded_host },
    { name: 'CF-Connecting-IP', value: h.cf_connecting_ip },
  ];
});

const detectedForwardAuthList = computed(() => {
  const map = diagnostics.value?.detected_forward_auth_headers ?? {};
  return Object.entries(map);
});

function syncProxyForm(g: GeneralSettingsDto): void {
  publicUrlInput.value = g.public_url ?? '';
  trustedProxiesInput.value = (g.trusted_proxies ?? []).join(',');
  frameAncestorsInput.value = g.frame_ancestors || "'self'";

  if (!g.public_url && (g.trusted_proxies ?? []).length === 0) {
    selectedPreset.value = 'direct';
    return;
  }

  let storedPresetId: string | null = null;
  try {
    storedPresetId = localStorage.getItem(PROXY_PRESET_STORAGE_KEY);
  } catch {
    // ignore storage errors
  }

  const savedPreset = storedPresetId
    ? proxyPresets.value.find((p) => p.id === storedPresetId && p.cidrs === trustedProxiesInput.value)
    : undefined;
  const matched =
    savedPreset ?? proxyPresets.value.find((p) => p.cidrs && p.cidrs === trustedProxiesInput.value);
  selectedPreset.value = matched ? matched.id : 'custom';
}

function syncInstanceForm(g: GeneralSettingsDto): void {
  instanceForm.instance_name = g.instance_name;
  instanceForm.timezone = g.timezone;
  instanceForm.language = g.language;
  instanceForm.log_level = g.log_level;
  instanceForm.analytics_enabled = g.analytics_enabled;
}

function onPresetChange(): void {
  const preset = activePreset.value;
  try {
    localStorage.setItem(PROXY_PRESET_STORAGE_KEY, preset.id);
  } catch {
    // ignore storage errors
  }
  if (preset.id === 'direct') {
    publicUrlInput.value = '';
    trustedProxiesInput.value = '';
  } else if (preset.id !== 'custom') {
    trustedProxiesInput.value = preset.cidrs;
  }
}

function useCurrentBrowserUrl(): void {
  if (typeof window === 'undefined') return;
  const base = resolveBasePath();
  publicUrlInput.value = `${window.location.origin}${base}`.replace(/\/+$/, '');
}

function addCurrentPeerIp(switchToProxyTab = false): void {
  const ip = diagnostics.value?.observed_peer_ip;
  if (!ip) return;
  const cidr = ip.includes(':') ? `${ip}/128` : `${ip}/32`;
  const existing = trustedProxiesInput.value
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean);
  if (!existing.includes(cidr) && !existing.includes(ip)) {
    existing.push(cidr);
    trustedProxiesInput.value = existing.join(',');
    selectedPreset.value = 'custom';
  }
  if (switchToProxyTab) {
    activeTab.value = 'proxy';
  }
}

function discardProxyChanges(): void {
  if (!savedGeneral.value) return;
  syncProxyForm(savedGeneral.value);
  error.value = '';
}

async function copyText(key: string, text: string): Promise<void> {
  const ok = await copyToClipboard(text);
  if (ok) {
    copiedKey.value = key;
    setTimeout(() => {
      if (copiedKey.value === key) copiedKey.value = null;
    }, 2000);
  }
}

async function loadDiagnostics(): Promise<void> {
  refreshing.value = true;
  error.value = '';
  try {
    diagnostics.value = await getProxyDiagnostics();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : t('settingsNetwork.diagLoadFailed');
  } finally {
    refreshing.value = false;
  }
}

async function load(isRefresh = false): Promise<void> {
  if (isRefresh) {
    refreshing.value = true;
  } else {
    loading.value = true;
  }
  error.value = '';
  try {
    const [g, d] = await Promise.all([
      getGeneralSettings(),
      getProxyDiagnostics().catch(() => null),
    ]);
    savedGeneral.value = g;
    diagnostics.value = d;
    if (!isRefresh || !isProxyDirty.value) {
      syncProxyForm(g);
    }
    if (!isRefresh || !isInstanceDirty.value) {
      syncInstanceForm(g);
    }
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : t('settingsNetwork.loadFailed');
  } finally {
    loading.value = false;
    refreshing.value = false;
  }
}

async function saveProxy(): Promise<void> {
  if (!savedGeneral.value) return;
  savingProxy.value = true;
  error.value = '';
  feedback.value = '';
  try {
    const trusted_proxies = trustedProxiesInput.value
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean);
    const saved = await putGeneralSettings({
      ...savedGeneral.value,
      public_url: publicUrlInput.value.trim(),
      trusted_proxies,
      frame_ancestors: frameAncestorsInput.value.trim() || "'self'",
    });
    savedGeneral.value = saved;
    syncProxyForm(saved);
    // Refresh diagnostics immediately so Peer IP trust, HTTPS, and active runtime state reflect live changes.
    const freshDiag = await getProxyDiagnostics().catch(() => diagnostics.value);
    diagnostics.value = freshDiag;
    feedback.value =
      freshDiag && freshDiag.active_base_path !== freshDiag.mounted_base_path
        ? t('settingsNetwork.savedRestartRequired')
        : t('settingsNetwork.savedImmediate');
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : t('settingsNetwork.saveFailed');
  } finally {
    savingProxy.value = false;
  }
}

async function saveInstance(): Promise<void> {
  if (!savedGeneral.value) return;
  savingInstance.value = true;
  error.value = '';
  feedback.value = '';
  try {
    const saved = await putGeneralSettings({
      ...savedGeneral.value,
      instance_name: instanceForm.instance_name.trim(),
      timezone: instanceForm.timezone.trim(),
      language: instanceForm.language.trim(),
      log_level: instanceForm.log_level,
      analytics_enabled: instanceForm.analytics_enabled,
    });
    savedGeneral.value = saved;
    syncInstanceForm(saved);
    feedback.value = t('settingsNetwork.instanceSaved');
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : t('settingsNetwork.saveFailed');
  } finally {
    savingInstance.value = false;
  }
}

watch(activeTab, (tab) => {
  if (tab === 'diagnostics') void loadDiagnostics();
});

onMounted(() => void load(false));
</script>

<template>
  <div class="space-y-4 max-w-5xl min-w-0">
    <p class="text-sm text-muted">
      {{ t('settingsNetwork.subtitle') }}
    </p>

    <div v-if="loading && !savedGeneral" class="py-12 flex items-center justify-center gap-2 text-muted font-mono text-xs">
      <Loader2 class="h-5 w-5 animate-spin text-accent" />
      <span>{{ t('settingsNetwork.loading') }}</span>
    </div>

    <div
      v-else-if="!savedGeneral && error"
      class="alert alert-err flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between"
      role="alert"
    >
      <span>{{ error }}</span>
      <button type="button" class="btn btn-sm h-10 sm:h-8 shrink-0" @click="load(false)">
        <RefreshCw class="h-3.5 w-3.5" />
        <span>{{ t('settingsNetwork.retry') }}</span>
      </button>
    </div>

    <template v-else-if="savedGeneral">
      <PageTabs v-model="activeTab" :tabs="tabs" :aria-label="t('settingsNetwork.tabsAria')" />

      <div
        v-if="feedback"
        class="flex items-center gap-2 border border-ok/40 bg-ok-soft text-ok px-3.5 py-2.5 rounded-ui text-xs font-mono"
        role="status"
      >
        <CheckCircle2 class="h-4 w-4 shrink-0" />
        <span>{{ feedback }}</span>
      </div>

      <p v-if="error" class="alert alert-err" role="alert">{{ error }}</p>

      <!-- Persistent Subpath Restart Banner -->
      <div
        v-if="restartRequiredForSubpath && diagnostics"
        class="flex items-start gap-3 border border-warn/40 border-l-2 border-l-warn bg-warn-soft rounded-ui px-4 py-3 text-xs"
        role="status"
      >
        <AlertTriangle class="mt-0.5 h-4 w-4 shrink-0 text-warn" />
        <div class="space-y-1 min-w-0">
          <p class="font-semibold text-warn">{{ t('settingsNetwork.restartBannerTitle') }}</p>
          <p class="text-fg">
            {{
              t('settingsNetwork.restartBannerBody', {
                mounted: diagnostics.mounted_base_path || '/',
                active: diagnostics.active_base_path || '/',
              })
            }}
          </p>
        </div>
      </div>

      <!-- TAB 1: Proxy & URLs -->
      <div v-if="activeTab === 'proxy'" class="space-y-4">
        <form class="border border-border bg-card rounded-ui overflow-hidden" @submit.prevent="saveProxy">
          <header
            class="border-b border-border bg-obi px-4 py-3 flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between"
          >
            <div class="min-w-0 space-y-0.5">
              <div class="flex flex-wrap items-center gap-2">
                <span class="micro-label">{{ t('settingsNetwork.proxyCardTitle') }}</span>
                <span
                  v-if="isProxyDirty"
                  class="inline-flex items-center px-1.5 py-0.5 rounded-chip border border-warn/40 bg-warn-soft text-warn font-mono text-[10px] uppercase tracking-wider"
                >
                  {{ t('settingsNetwork.unsavedChanges') }}
                </span>
              </div>
              <p class="text-xs text-muted">{{ t('settingsNetwork.proxyCardDesc') }}</p>
            </div>

            <!-- Live Peer IP Status Strip -->
            <div
              v-if="diagnostics"
              class="flex flex-wrap items-center gap-2 border border-border bg-bg/80 rounded-ui px-2.5 py-1.5 text-xs shrink-0"
            >
              <span class="micro-label text-[10px]">{{ t('settingsNetwork.peerIpLabel') }}</span>
              <code class="font-mono tabular-nums text-fg break-all">
                {{ diagnostics.observed_peer_ip || '—' }}
              </code>
              <span
                class="inline-flex items-center px-1.5 py-0.5 rounded-chip border font-mono text-[10px]"
                :class="
                  diagnostics.matched_trusted_proxy
                    ? 'border-ok/40 bg-ok-soft text-ok'
                    : 'border-border bg-chip text-muted'
                "
              >
                {{
                  diagnostics.matched_trusted_proxy
                    ? t('settingsNetwork.trustedBadge')
                    : t('settingsNetwork.untrustedBadge')
                }}
              </span>
              <button
                v-if="!diagnostics.matched_trusted_proxy && diagnostics.observed_peer_ip"
                type="button"
                class="btn btn-sm h-9 sm:h-7"
                @click="addCurrentPeerIp(false)"
              >
                <Plus class="h-3 w-3" />
                <span>{{ t('settingsNetwork.trustIp') }}</span>
              </button>
            </div>
          </header>

          <div class="p-4 sm:p-5 space-y-5">
            <!-- Preset Selector & Guidance -->
            <div class="space-y-2.5">
              <label class="block space-y-1">
                <span class="micro-label">{{ t('settingsNetwork.presetLabel') }}</span>
                <select
                  v-model="selectedPreset"
                  class="field text-base sm:text-sm"
                  @change="onPresetChange"
                >
                  <option v-for="p in proxyPresets" :key="p.id" :value="p.id">
                    {{ p.label }}
                  </option>
                </select>
              </label>

              <div class="flex items-start gap-2.5 border border-border bg-bg rounded-ui p-3 text-xs text-muted">
                <Info class="mt-0.5 h-4 w-4 shrink-0 text-fg" />
                <div class="min-w-0 flex-1 space-y-2.5">
                  <p class="leading-relaxed">{{ activePreset.tip }}</p>
                  <div v-if="activePreset.snippet" class="space-y-1.5">
                    <div class="flex items-center justify-between gap-2">
                      <span class="micro-label text-[10px]">
                        {{ t('settingsNetwork.recommendedConfig') }}
                      </span>
                      <button
                        type="button"
                        class="btn btn-sm h-8 sm:h-7"
                        @click="copyText('snippet', activePreset.snippet!)"
                      >
                        <Check v-if="copiedKey === 'snippet'" class="h-3.5 w-3.5 text-ok" />
                        <Copy v-else class="h-3.5 w-3.5" />
                        <span>
                          {{ copiedKey === 'snippet' ? t('settingsNetwork.copied') : t('settingsNetwork.copy') }}
                        </span>
                      </button>
                    </div>
                    <pre
                      class="overflow-x-auto border border-border bg-card rounded-ui p-2.5 font-mono text-[11px] text-fg"
                    >{{ activePreset.snippet }}</pre>
                  </div>
                </div>
              </div>
            </div>

            <!-- Public URL -->
            <div class="space-y-1.5">
              <span class="micro-label">{{ t('settingsNetwork.publicUrlLabel') }}</span>
              <div class="flex flex-col gap-2 sm:flex-row sm:items-center">
                <input
                  v-model="publicUrlInput"
                  type="url"
                  class="field min-w-0 flex-1 font-mono text-base sm:text-sm"
                  placeholder="https://marquee.example.com"
                />
                <button
                  type="button"
                  class="btn h-10 sm:h-9 shrink-0"
                  @click="useCurrentBrowserUrl"
                >
                  <Link2 class="h-3.5 w-3.5" />
                  <span>{{ t('settingsNetwork.useCurrentUrl') }}</span>
                </button>
              </div>
              <p class="text-xs text-muted leading-relaxed">
                {{ t('settingsNetwork.publicUrlHint') }}
              </p>
            </div>

            <!-- Trusted Proxies & CSP frame-ancestors -->
            <div class="grid grid-cols-1 md:grid-cols-2 gap-4">
              <label class="block space-y-1.5">
                <span class="micro-label">{{ t('settingsNetwork.trustedProxiesLabel') }}</span>
                <input
                  v-model="trustedProxiesInput"
                  type="text"
                  class="field font-mono text-base sm:text-sm"
                  placeholder="127.0.0.1/32,172.16.0.0/12,10.0.0.0/8,192.168.0.0/16"
                />
                <p class="text-xs text-muted leading-relaxed">
                  {{ t('settingsNetwork.trustedProxiesHint') }}
                </p>
              </label>

              <label class="block space-y-1.5">
                <span class="micro-label">{{ t('settingsNetwork.frameAncestorsLabel') }}</span>
                <input
                  v-model="frameAncestorsInput"
                  type="text"
                  class="field font-mono text-base sm:text-sm"
                  placeholder="'self'"
                />
                <p class="text-xs text-muted leading-relaxed">
                  {{ t('settingsNetwork.frameAncestorsHint') }}
                </p>
              </label>
            </div>
          </div>

          <footer
            class="border-t border-border bg-obi px-4 py-3 flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between"
          >
            <span class="text-xs text-muted">{{ t('settingsNetwork.liveApplyNote') }}</span>
            <div class="flex flex-wrap items-center gap-2 sm:justify-end">
              <button
                v-if="isProxyDirty"
                type="button"
                class="btn h-10 sm:h-8"
                :disabled="savingProxy"
                @click="discardProxyChanges"
              >
                <RotateCcw class="h-3.5 w-3.5" />
                <span>{{ t('settingsNetwork.discard') }}</span>
              </button>
              <button type="submit" class="btn btn-primary h-10 sm:h-8" :disabled="savingProxy">
                <Loader2 v-if="savingProxy" class="h-3.5 w-3.5 animate-spin" />
                <Save v-else class="h-3.5 w-3.5" />
                <span>{{ savingProxy ? t('settingsNetwork.saving') : t('settingsNetwork.saveProxy') }}</span>
              </button>
            </div>
          </footer>
        </form>

        <!-- Secondary Card: Instance Identity & Runtime -->
        <form class="border border-border bg-card rounded-ui overflow-hidden" @submit.prevent="saveInstance">
          <header class="border-b border-border bg-obi px-4 py-2.5 flex items-center justify-between gap-2">
            <div class="flex items-center gap-2">
              <SlidersHorizontal class="h-3.5 w-3.5 text-muted" />
              <span class="micro-label">{{ t('settingsNetwork.instanceCardTitle') }}</span>
            </div>
            <span class="text-xs text-muted hidden sm:inline">{{ t('settingsNetwork.instanceCardDesc') }}</span>
          </header>

          <div class="p-4 grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-4">
            <label class="block space-y-1">
              <span class="micro-label">{{ t('settingsNetwork.instanceName') }}</span>
              <input
                v-model="instanceForm.instance_name"
                type="text"
                class="field text-base sm:text-sm"
                required
              />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">{{ t('settingsNetwork.timezone') }}</span>
              <input
                v-model="instanceForm.timezone"
                type="text"
                class="field font-mono text-base sm:text-sm"
              />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">{{ t('settingsNetwork.language') }}</span>
              <input
                v-model="instanceForm.language"
                type="text"
                class="field font-mono text-base sm:text-sm"
              />
            </label>
            <label class="block space-y-1">
              <span class="micro-label">{{ t('settingsNetwork.logLevel') }}</span>
              <select v-model="instanceForm.log_level" class="field text-base sm:text-sm">
                <option value="error">error</option>
                <option value="warn">warn</option>
                <option value="info">info</option>
                <option value="debug">debug</option>
                <option value="trace">trace</option>
              </select>
            </label>
          </div>

          <footer class="border-t border-border bg-obi px-4 py-2.5 flex justify-end">
            <button
              type="submit"
              class="btn h-10 sm:h-8"
              :class="{ 'btn-primary': isInstanceDirty }"
              :disabled="savingInstance"
            >
              <Loader2 v-if="savingInstance" class="h-3.5 w-3.5 animate-spin" />
              <Save v-else class="h-3.5 w-3.5" />
              <span>{{ t('settingsNetwork.saveInstance') }}</span>
            </button>
          </footer>
        </form>
      </div>

      <!-- TAB 2: Proxy & Auth Diagnostics -->
      <section v-else class="space-y-4">
        <div class="border border-border bg-card rounded-ui overflow-hidden">
          <header
            class="border-b border-border bg-obi px-4 py-3 flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between"
          >
            <div class="min-w-0 space-y-0.5">
              <span class="micro-label">{{ t('settingsNetwork.diagTitle') }}</span>
              <p class="text-xs text-muted">{{ t('settingsNetwork.diagDesc') }}</p>
            </div>
            <button
              type="button"
              class="btn btn-sm h-10 sm:h-8 shrink-0"
              :disabled="refreshing"
              @click="loadDiagnostics"
            >
              <RefreshCw class="h-3.5 w-3.5" :class="{ 'animate-spin': refreshing }" />
              <span>{{ t('settingsNetwork.refresh') }}</span>
            </button>
          </header>

          <div v-if="diagnostics" class="p-4 sm:p-5 space-y-5">
            <!-- Actionable Suggestions -->
            <div
              v-if="diagnostics.suggestions.length"
              class="border border-warn/40 border-l-2 border-l-warn bg-warn-soft rounded-ui p-3.5 space-y-2"
            >
              <div class="flex items-center justify-between gap-2 flex-wrap">
                <div class="flex items-center gap-2 text-xs font-semibold text-warn">
                  <AlertTriangle class="h-4 w-4 shrink-0" />
                  <span>{{ t('settingsNetwork.suggestionsTitle') }}</span>
                </div>
                <button
                  v-if="!diagnostics.matched_trusted_proxy && diagnostics.observed_peer_ip"
                  type="button"
                  class="btn btn-sm h-9 sm:h-7"
                  @click="addCurrentPeerIp(true)"
                >
                  <Plus class="h-3 w-3" />
                  <span>{{ t('settingsNetwork.trustPeerAndReview', { ip: diagnostics.observed_peer_ip }) }}</span>
                </button>
              </div>
              <ul class="list-disc pl-5 space-y-1 text-xs text-fg">
                <li v-for="(s, idx) in diagnostics.suggestions" :key="idx">{{ s }}</li>
              </ul>
            </div>

            <!-- 3-Column Live Telemetry -->
            <div class="grid grid-cols-1 sm:grid-cols-3 gap-3">
              <div class="border border-border bg-bg rounded-ui p-3 space-y-1.5">
                <div class="micro-label text-[10px]">{{ t('settingsNetwork.tcpPeerIp') }}</div>
                <div class="flex flex-wrap items-center gap-2">
                  <code class="font-mono tabular-nums text-sm text-fg break-all">
                    {{ diagnostics.observed_peer_ip || '—' }}
                  </code>
                  <span
                    class="inline-flex items-center px-1.5 py-0.5 rounded-chip border font-mono text-[10px]"
                    :class="
                      diagnostics.matched_trusted_proxy
                        ? 'border-ok/40 bg-ok-soft text-ok'
                        : 'border-border bg-chip text-muted'
                    "
                  >
                    {{
                      diagnostics.matched_trusted_proxy
                        ? t('settingsNetwork.trustedBadge')
                        : t('settingsNetwork.untrustedBadge')
                    }}
                  </span>
                </div>
              </div>

              <div class="border border-border bg-bg rounded-ui p-3 space-y-1.5">
                <div class="micro-label text-[10px]">{{ t('settingsNetwork.resolvedClientIp') }}</div>
                <code class="block font-mono tabular-nums text-sm text-fg break-all">
                  {{ diagnostics.effective_client_ip || '—' }}
                </code>
              </div>

              <div class="border border-border bg-bg rounded-ui p-3 space-y-1.5">
                <div class="micro-label text-[10px]">{{ t('settingsNetwork.effectiveOriginTls') }}</div>
                <div class="flex flex-wrap items-center gap-2">
                  <code class="font-mono text-sm text-fg break-all">
                    {{ diagnostics.effective_origin || '—' }}
                  </code>
                  <span
                    class="inline-flex items-center px-1.5 py-0.5 rounded-chip border font-mono text-[10px]"
                    :class="
                      diagnostics.is_https
                        ? 'border-ok/40 bg-ok-soft text-ok'
                        : 'border-warn/40 bg-warn-soft text-warn'
                    "
                  >
                    {{
                      diagnostics.is_https
                        ? t('settingsNetwork.httpsSecureCookies')
                        : t('settingsNetwork.httpBadge')
                    }}
                  </span>
                </div>
              </div>
            </div>

            <!-- Active Runtime Proxy State -->
            <div class="space-y-2">
              <div class="micro-label text-[10px]">{{ t('settingsNetwork.activeRuntimeTitle') }}</div>
              <div class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-3">
                <div class="border border-border bg-bg rounded-ui px-3 py-2 space-y-0.5">
                  <div class="text-[11px] text-muted">{{ t('settingsNetwork.activePublicUrl') }}</div>
                  <code class="block font-mono text-xs text-fg break-all">
                    {{ diagnostics.active_public_url || t('settingsNetwork.notSet') }}
                  </code>
                </div>
                <div class="border border-border bg-bg rounded-ui px-3 py-2 space-y-0.5">
                  <div class="text-[11px] text-muted">{{ t('settingsNetwork.activeBasePath') }}</div>
                  <code class="block font-mono text-xs text-fg break-all">
                    {{ diagnostics.mounted_base_path || '/' }}
                    <span v-if="restartRequiredForSubpath" class="text-warn">
                      → {{ diagnostics.active_base_path || '/' }}
                    </span>
                  </code>
                </div>
                <div class="border border-border bg-bg rounded-ui px-3 py-2 space-y-0.5">
                  <div class="text-[11px] text-muted">{{ t('settingsNetwork.activeTrustedCount') }}</div>
                  <code class="block font-mono tabular-nums text-xs text-fg">
                    {{ t('settingsNetwork.rangesCount', { count: diagnostics.active_trusted_proxies.length }) }}
                  </code>
                </div>
                <div class="border border-border bg-bg rounded-ui px-3 py-2 space-y-0.5">
                  <div class="text-[11px] text-muted">{{ t('settingsNetwork.activeFrameAncestors') }}</div>
                  <code class="block font-mono text-xs text-fg break-all">
                    {{ diagnostics.active_frame_ancestors }}
                  </code>
                </div>
              </div>
            </div>

            <!-- Observed Request Headers -->
            <div class="border border-border rounded-ui overflow-hidden">
              <header class="border-b border-border bg-obi px-3.5 py-2">
                <span class="micro-label text-[10px]">{{ t('settingsNetwork.observedHeadersTitle') }}</span>
              </header>
              <div class="divide-y divide-border font-mono text-xs bg-bg">
                <div
                  v-for="row in headerRows"
                  :key="row.name"
                  class="px-3.5 py-2 flex flex-col gap-0.5 sm:flex-row sm:items-center sm:justify-between sm:gap-4"
                >
                  <span class="text-muted shrink-0">{{ row.name }}</span>
                  <span class="text-fg break-all sm:text-right">{{ row.value || '—' }}</span>
                </div>
                <div
                  class="px-3.5 py-2 flex flex-col gap-0.5 sm:flex-row sm:items-center sm:justify-between sm:gap-4"
                >
                  <span class="text-muted shrink-0">{{ t('settingsNetwork.forwardAuthHeaders') }}</span>
                  <span class="text-fg break-all sm:text-right">
                    {{
                      detectedForwardAuthList.length > 0
                        ? detectedForwardAuthList.map(([k, v]) => `${k}: ${v}`).join(', ')
                        : t('settingsNetwork.none')
                    }}
                  </span>
                </div>
              </div>
            </div>

            <!-- Derived Callback & Integration URLs -->
            <div class="border border-border rounded-ui overflow-hidden">
              <header class="border-b border-border bg-obi px-3.5 py-2">
                <span class="micro-label text-[10px]">{{ t('settingsNetwork.callbacksTitle') }}</span>
              </header>
              <div class="divide-y divide-border font-mono text-xs bg-bg">
                <div class="px-3.5 py-2 flex items-center justify-between gap-2">
                  <div class="min-w-0 flex-1">
                    <div class="text-[11px] font-sans text-muted">{{ t('settingsNetwork.oidcCallback') }}</div>
                    <code class="text-fg break-all">{{ diagnostics.oidc_callback_url }}</code>
                  </div>
                  <button
                    type="button"
                    class="btn btn-sm h-10 w-10 sm:h-8 sm:w-8 p-0 justify-center shrink-0"
                    :aria-label="t('settingsNetwork.oidcCallback')"
                    @click="copyText('oidc', diagnostics.oidc_callback_url)"
                  >
                    <Check v-if="copiedKey === 'oidc'" class="h-3.5 w-3.5 text-ok" />
                    <Copy v-else class="h-3.5 w-3.5" />
                  </button>
                </div>
                <div class="px-3.5 py-2 flex items-center justify-between gap-2">
                  <div class="min-w-0 flex-1">
                    <div class="text-[11px] font-sans text-muted">{{ t('settingsNetwork.plexCallback') }}</div>
                    <code class="text-fg break-all">{{ diagnostics.plex_callback_url }}</code>
                  </div>
                  <button
                    type="button"
                    class="btn btn-sm h-10 w-10 sm:h-8 sm:w-8 p-0 justify-center shrink-0"
                    :aria-label="t('settingsNetwork.plexCallback')"
                    @click="copyText('plex', diagnostics.plex_callback_url)"
                  >
                    <Check v-if="copiedKey === 'plex'" class="h-3.5 w-3.5 text-ok" />
                    <Copy v-else class="h-3.5 w-3.5" />
                  </button>
                </div>
                <div class="px-3.5 py-2 flex items-center justify-between gap-2">
                  <div class="min-w-0 flex-1">
                    <div class="text-[11px] font-sans text-muted">{{ t('settingsNetwork.arrShimBase') }}</div>
                    <code class="text-fg break-all">{{ effectiveOrigin }}/api/v3</code>
                  </div>
                  <button
                    type="button"
                    class="btn btn-sm h-10 w-10 sm:h-8 sm:w-8 p-0 justify-center shrink-0"
                    :aria-label="t('settingsNetwork.arrShimBase')"
                    @click="copyText('arr', `${effectiveOrigin}/api/v3`)"
                  >
                    <Check v-if="copiedKey === 'arr'" class="h-3.5 w-3.5 text-ok" />
                    <Copy v-else class="h-3.5 w-3.5" />
                  </button>
                </div>
              </div>
            </div>
          </div>
        </div>
      </section>
    </template>
  </div>
</template>

