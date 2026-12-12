<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from 'vue';
import {
  Activity,
  AlertTriangle,
  Check,
  CheckCircle2,
  Copy,
  Globe,
  Info,
  Loader2,
  Plus,
  RefreshCw,
  RotateCcw,
  Save,
  Server,
  ShieldCheck,
} from 'lucide-vue-next';
import PageTabs from '@/components/primitives/PageTabs.vue';
import {
  getGeneralSettings,
  getProxyDiagnostics,
  putGeneralSettings,
  type GeneralSettingsDto,
  type ProxyDiagnosticsResponse,
} from '@/api/settings';
import { ApiClientError } from '@/lib/api';
import { copyToClipboard } from '@/lib/clipboard';

interface ProxyPreset {
  id: string;
  label: string;
  cidrs: string;
  tip: string;
  snippet?: string;
}

const PROXY_PRESETS: ProxyPreset[] = [
  {
    id: 'direct',
    label: 'Direct (LAN / Localhost, No Proxy)',
    cidrs: '',
    tip: 'Marquee is accessed directly without a reverse proxy. Forwarded headers are ignored.',
  },
  {
    id: 'pangolin',
    label: 'Pangolin / Newt Tunnel',
    cidrs: '127.0.0.1/32,::1/128,172.16.0.0/12,10.0.0.0/8,192.168.0.0/16',
    tip: 'Pangolin / Newt tunnels terminate TLS and forward X-Forwarded-Proto and Remote-* headers over your Docker/LAN bridge. If your Newt peer IP is outside these ranges, click "+ Trust IP" above.',
  },
  {
    id: 'npm',
    label: 'Nginx Proxy Manager / Nginx',
    cidrs: '127.0.0.1/32,::1/128,172.16.0.0/12,10.0.0.0/8,192.168.0.0/16',
    tip: 'Trusts Docker bridge and private LAN proxy subnets. Ensure Websockets Support is enabled in NPM.',
    snippet:
      'proxy_set_header Host $host;\nproxy_set_header X-Forwarded-Proto $scheme;\nproxy_set_header X-Forwarded-Host $host;\nproxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;',
  },
  {
    id: 'caddy',
    label: 'Caddy',
    cidrs: '127.0.0.1/32,::1/128,172.16.0.0/12',
    tip: 'Caddy sets standard X-Forwarded-For, X-Forwarded-Proto, and X-Forwarded-Host headers automatically.',
    snippet: 'marquee.example.com {\n    reverse_proxy marquee:9898\n}',
  },
  {
    id: 'traefik',
    label: 'Traefik',
    cidrs: '127.0.0.1/32,::1/128,172.16.0.0/12,10.0.0.0/8',
    tip: 'Trusts standard Docker / Kubernetes Traefik ingress networks.',
    snippet:
      'labels:\n  - "traefik.http.routers.marquee.rule=Host(`marquee.example.com`)"\n  - "traefik.http.services.marquee.loadbalancer.server.port=9898"',
  },
  {
    id: 'cloudflare',
    label: 'Cloudflare Tunnel (cloudflared)',
    cidrs: '127.0.0.1/32,::1/128,172.16.0.0/12,10.0.0.0/8,192.168.0.0/16',
    tip: 'Set TRUST_CF_CONNECTING_IP=true in the container environment if you want Marquee to prefer CF-Connecting-IP.',
  },
  {
    id: 'tailscale',
    label: 'Tailscale Serve',
    cidrs: '127.0.0.1/32,::1/128,172.16.0.0/12,100.64.0.0/10',
    tip: 'Trusts loopback, Docker sidecar, and Tailscale CGNAT (100.64.0.0/10) proxies.',
    snippet: 'tailscale serve --bg 9898',
  },
  {
    id: 'custom',
    label: 'Custom Proxy CIDRs',
    cidrs: '',
    tip: 'Enter specific trusted proxy IPs or CIDR ranges (comma-separated) below.',
  },
];

const activeTab = ref<'proxy' | 'diagnostics'>('proxy');
const loading = ref(true);
const savingGeneral = ref(false);
const loadingDiag = ref(false);
const error = ref('');
const feedback = ref('');
const copiedKey = ref<string | null>(null);

const selectedPreset = ref('direct');
const trustedProxiesText = ref('');
const diagnostics = ref<ProxyDiagnosticsResponse | null>(null);
const savedSnapshot = ref<GeneralSettingsDto | null>(null);

const general = reactive<GeneralSettingsDto>({
  instance_name: 'Marquee',
  public_url: '',
  trusted_proxies: [],
  frame_ancestors: "'self'",
  timezone: 'UTC',
  language: 'en',
  log_level: 'info',
  analytics_enabled: false,
});

const activePreset = computed(
  () => PROXY_PRESETS.find((p) => p.id === selectedPreset.value) ?? PROXY_PRESETS[PROXY_PRESETS.length - 1]!,
);

const parsedTrustedProxies = computed(() =>
  trustedProxiesText.value
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean),
);

const hasUnsavedChanges = computed(() => {
  const snap = savedSnapshot.value;
  if (!snap) return false;
  return (
    general.instance_name.trim() !== snap.instance_name ||
    general.public_url.trim().replace(/\/+$/, '') !== (snap.public_url ?? '').trim().replace(/\/+$/, '') ||
    parsedTrustedProxies.value.join(',') !== (snap.trusted_proxies ?? []).join(',') ||
    (general.frame_ancestors.trim() || "'self'") !== (snap.frame_ancestors || "'self'") ||
    general.timezone.trim() !== snap.timezone ||
    general.language.trim() !== snap.language ||
    general.log_level !== snap.log_level
  );
});

const needsSubpathRestart = computed(() => {
  if (!diagnostics.value) return false;
  return diagnostics.value.active_base_path !== diagnostics.value.mounted_base_path;
});

const effectiveOrigin = computed(() => {
  const configured = general.public_url.trim().replace(/\/+$/, '');
  if (configured) return configured;
  if (diagnostics.value?.effective_origin) {
    return `${diagnostics.value.effective_origin}${diagnostics.value.active_base_path || ''}`;
  }
  return typeof window !== 'undefined' ? window.location.origin : 'http://localhost:9898';
});

const tabs = computed(() => [
  { id: 'proxy', label: 'Proxy & URLs', icon: Globe },
  { id: 'diagnostics', label: 'Proxy & Auth Diagnostics', icon: Activity },
]);

function detectPreset(cidrsText: string): string {
  const normalized = cidrsText.trim();
  if (!normalized) return 'direct';
  const matched = PROXY_PRESETS.find((p) => p.cidrs && p.cidrs === normalized);
  return matched ? matched.id : 'custom';
}

function onPresetChange(): void {
  const preset = activePreset.value;
  if (preset.id === 'direct') {
    trustedProxiesText.value = '';
  } else if (preset.id !== 'custom') {
    trustedProxiesText.value = preset.cidrs;
  }
}

function onTrustedProxiesInput(): void {
  selectedPreset.value = detectPreset(trustedProxiesText.value);
}

function trustObservedPeerIp(): void {
  const ip = diagnostics.value?.observed_peer_ip;
  if (!ip) return;
  const cidr = ip.includes(':') ? `${ip}/128` : `${ip}/32`;
  const list = [...parsedTrustedProxies.value];
  if (!list.includes(ip) && !list.includes(cidr)) {
    list.push(cidr);
    trustedProxiesText.value = list.join(',');
    selectedPreset.value = detectPreset(trustedProxiesText.value);
  }
  if (activeTab.value === 'diagnostics') {
    activeTab.value = 'proxy';
  }
}

function useCurrentBrowserUrl(): void {
  if (typeof window === 'undefined') return;
  general.public_url = window.location.origin;
}

function discardChanges(): void {
  if (!savedSnapshot.value) return;
  Object.assign(general, savedSnapshot.value);
  trustedProxiesText.value = (savedSnapshot.value.trusted_proxies ?? []).join(',');
  selectedPreset.value = detectPreset(trustedProxiesText.value);
  feedback.value = '';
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
  loadingDiag.value = true;
  try {
    diagnostics.value = await getProxyDiagnostics();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load proxy diagnostics.';
  } finally {
    loadingDiag.value = false;
  }
}

async function load(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    const [g, d] = await Promise.all([
      getGeneralSettings(),
      getProxyDiagnostics().catch(() => null),
    ]);
    Object.assign(general, g);
    savedSnapshot.value = { ...g, trusted_proxies: [...(g.trusted_proxies ?? [])] };
    trustedProxiesText.value = (g.trusted_proxies ?? []).join(',');
    selectedPreset.value = detectPreset(trustedProxiesText.value);
    diagnostics.value = d;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load network & URL settings.';
  } finally {
    loading.value = false;
  }
}

async function saveGeneral(): Promise<void> {
  savingGeneral.value = true;
  error.value = '';
  feedback.value = '';
  try {
    const saved = await putGeneralSettings({
      ...general,
      instance_name: general.instance_name.trim() || 'Marquee',
      public_url: general.public_url.trim().replace(/\/+$/, ''),
      trusted_proxies: parsedTrustedProxies.value,
      frame_ancestors: general.frame_ancestors.trim() || "'self'",
    });
    Object.assign(general, saved);
    savedSnapshot.value = { ...saved, trusted_proxies: [...(saved.trusted_proxies ?? [])] };
    trustedProxiesText.value = (saved.trusted_proxies ?? []).join(',');
    selectedPreset.value = detectPreset(trustedProxiesText.value);
    // Re-probe immediately so peer trust & origin badges reflect the live reload.
    await loadDiagnostics();
    feedback.value = 'Network, reverse-proxy, and instance settings saved and applied live.';
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save settings.';
  } finally {
    savingGeneral.value = false;
  }
}

watch(activeTab, (tab) => {
  if (tab === 'diagnostics') void loadDiagnostics();
});

onMounted(() => void load());
</script>

<template>
  <div class="space-y-4 max-w-5xl min-w-0">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <p class="text-sm text-muted">
        Configure your public URL, reverse-proxy trust rules, CSP framing policy, and inspect live proxy headers.
      </p>
      <span
        v-if="hasUnsavedChanges"
        class="inline-flex items-center gap-1.5 px-2.5 py-0.5 rounded-ui border border-warn/40 bg-warn-soft text-warn font-mono text-[11px]"
      >
        Unsaved changes
      </span>
    </div>

    <PageTabs v-model="activeTab" :tabs="tabs" aria-label="Network and URLs sections" />

    <div
      v-if="feedback"
      class="flex items-center gap-2 border border-ok/40 bg-ok-soft text-ok px-3.5 py-2.5 rounded-ui text-xs font-mono"
      role="status"
    >
      <CheckCircle2 class="h-4 w-4 shrink-0" />
      <span>{{ feedback }}</span>
    </div>
    <p v-if="error" class="alert alert-err" role="alert">{{ error }}</p>

    <div
      v-if="needsSubpathRestart && diagnostics"
      class="flex items-start gap-2.5 border border-warn/40 bg-warn-soft text-fg px-3.5 py-3 rounded-ui text-xs"
      role="status"
    >
      <AlertTriangle class="h-4 w-4 text-warn shrink-0 mt-0.5" />
      <div class="space-y-0.5">
        <p class="font-semibold text-warn">Restart Required for Subpath Change</p>
        <p class="text-muted">
          The active Public URL subpath changed from
          <code class="font-mono text-fg">{{ diagnostics.mounted_base_path || '/' }}</code> to
          <code class="font-mono text-fg">{{ diagnostics.active_base_path || '/' }}</code>.
          Origin checks and headers are already live, but restarting Marquee is required to re-mount routes under the new subpath.
        </p>
      </div>
    </div>

    <div v-if="loading" class="py-12 flex items-center justify-center gap-2 text-muted font-mono text-xs">
      <Loader2 class="h-5 w-5 animate-spin text-accent" />
      <span>Loading network &amp; URL settings…</span>
    </div>

    <!-- Tab 1: Proxy & URLs + Instance Identity -->
    <form v-else-if="activeTab === 'proxy'" class="space-y-4" @submit.prevent="saveGeneral">
      <!-- Card 1: Reverse Proxy & Public URL -->
      <section class="border border-border bg-card rounded-ui overflow-hidden">
        <header class="border-b border-border bg-obi px-4 py-2.5 flex flex-wrap items-center justify-between gap-2">
          <div class="flex items-center gap-2">
            <Globe class="h-3.5 w-3.5 text-accent shrink-0" />
            <span class="micro-label">REVERSE PROXY &amp; PUBLIC URL</span>
          </div>

          <div v-if="diagnostics?.observed_peer_ip" class="flex flex-wrap items-center gap-2 font-mono text-[11px]">
            <span class="text-muted">Peer IP: <strong class="text-fg">{{ diagnostics.observed_peer_ip }}</strong></span>
            <span
              class="inline-flex items-center gap-1 px-2 py-0.5 rounded-ui border"
              :class="
                diagnostics.matched_trusted_proxy
                  ? 'border-ok/40 bg-ok-soft text-ok'
                  : 'border-border bg-bg text-muted'
              "
            >
              <ShieldCheck v-if="diagnostics.matched_trusted_proxy" class="h-3 w-3" />
              {{ diagnostics.matched_trusted_proxy ? 'Trusted' : 'Direct / Untrusted' }}
            </span>
            <button
              v-if="!diagnostics.matched_trusted_proxy"
              type="button"
              class="btn btn-sm"
              @click="trustObservedPeerIp"
            >
              <Plus class="h-3 w-3" />
              <span>Trust IP</span>
            </button>
          </div>
        </header>

        <div class="p-4 space-y-4">
          <div class="grid grid-cols-1 sm:grid-cols-2 gap-4">
            <label class="block space-y-1">
              <span class="micro-label">Access / Reverse Proxy Preset</span>
              <select v-model="selectedPreset" class="field text-base sm:text-sm" @change="onPresetChange">
                <option v-for="p in PROXY_PRESETS" :key="p.id" :value="p.id">{{ p.label }}</option>
              </select>
            </label>

            <div class="space-y-1">
              <div class="flex items-center justify-between gap-2">
                <span class="micro-label">Public URL</span>
                <button
                  type="button"
                  class="text-[11px] font-mono text-accent hover:underline"
                  @click="useCurrentBrowserUrl"
                >
                  Use Current URL
                </button>
              </div>
              <input
                v-model="general.public_url"
                type="url"
                class="field font-mono text-base sm:text-sm"
                placeholder="https://marquee.example.com"
              />
            </div>
          </div>

          <div class="flex items-start gap-2 border border-border bg-bg rounded-ui px-3 py-2 text-xs text-muted">
            <Info class="h-3.5 w-3.5 text-accent shrink-0 mt-0.5" />
            <span>{{ activePreset.tip }}</span>
          </div>

          <div class="grid grid-cols-1 sm:grid-cols-2 gap-4">
            <label class="block space-y-1">
              <span class="micro-label">Trusted Proxies (comma-separated CIDRs / IPs)</span>
              <input
                v-model="trustedProxiesText"
                type="text"
                class="field font-mono text-base sm:text-sm"
                placeholder="127.0.0.1/32,172.16.0.0/12"
                @input="onTrustedProxiesInput"
              />
              <span class="block text-[11px] text-muted">
                X-Forwarded-* and Forward-Auth headers are honored only from peers matching these ranges. Applied immediately on save.
              </span>
            </label>

            <label class="block space-y-1">
              <span class="micro-label">CSP frame-ancestors</span>
              <input
                v-model="general.frame_ancestors"
                type="text"
                class="field font-mono text-base sm:text-sm"
                placeholder="'self'"
              />
              <span class="block text-[11px] text-muted">
                Use <code class="font-mono text-fg">'self'</code> or add dashboard origins (e.g.
                <code class="font-mono text-fg">'self' https://dash.example.com</code>) to allow iframe embedding.
              </span>
            </label>
          </div>

          <div v-if="activePreset.snippet" class="border border-border bg-bg rounded-ui p-3 space-y-1.5">
            <div class="flex items-center justify-between gap-2">
              <span class="micro-label text-[10px]">{{ activePreset.label.toUpperCase() }} SNIPPET</span>
              <button type="button" class="btn btn-sm" @click="copyText('snippet', activePreset.snippet!)">
                <Check v-if="copiedKey === 'snippet'" class="h-3.5 w-3.5 text-ok" />
                <Copy v-else class="h-3.5 w-3.5" />
                <span>{{ copiedKey === 'snippet' ? 'Copied' : 'Copy' }}</span>
              </button>
            </div>
            <pre class="font-mono text-xs text-fg overflow-x-auto">{{ activePreset.snippet }}</pre>
          </div>

          <!-- Derived Callback Endpoints -->
          <div class="border border-border bg-bg rounded-ui p-3 space-y-2 font-mono text-xs">
            <div class="micro-label text-[10px]">DERIVED CALLBACK &amp; INTEGRATION ENDPOINTS</div>
            <div class="flex items-center justify-between gap-2">
              <span class="text-muted shrink-0">OIDC Redirect URI</span>
              <div class="flex items-center gap-1.5 min-w-0">
                <span class="text-fg truncate">{{ effectiveOrigin }}/auth/oidc/callback</span>
                <button
                  type="button"
                  class="btn btn-sm shrink-0"
                  aria-label="Copy OIDC Redirect URI"
                  @click="copyText('oidc', `${effectiveOrigin}/auth/oidc/callback`)"
                >
                  <Check v-if="copiedKey === 'oidc'" class="h-3 w-3 text-ok" />
                  <Copy v-else class="h-3 w-3" />
                </button>
              </div>
            </div>
            <div class="flex items-center justify-between gap-2">
              <span class="text-muted shrink-0">Login / Forward-Auth URL</span>
              <div class="flex items-center gap-1.5 min-w-0">
                <span class="text-fg truncate">{{ effectiveOrigin }}/login</span>
                <button
                  type="button"
                  class="btn btn-sm shrink-0"
                  aria-label="Copy Login URL"
                  @click="copyText('login', `${effectiveOrigin}/login`)"
                >
                  <Check v-if="copiedKey === 'login'" class="h-3 w-3 text-ok" />
                  <Copy v-else class="h-3 w-3" />
                </button>
              </div>
            </div>
            <div class="flex items-center justify-between gap-2">
              <span class="text-muted shrink-0">*arr v3 Shim Base</span>
              <div class="flex items-center gap-1.5 min-w-0">
                <span class="text-fg truncate">{{ effectiveOrigin }}/api/v3</span>
                <button
                  type="button"
                  class="btn btn-sm shrink-0"
                  aria-label="Copy *arr v3 Shim Base"
                  @click="copyText('arr', `${effectiveOrigin}/api/v3`)"
                >
                  <Check v-if="copiedKey === 'arr'" class="h-3 w-3 text-ok" />
                  <Copy v-else class="h-3 w-3" />
                </button>
              </div>
            </div>
          </div>
        </div>
      </section>

      <!-- Card 2: Instance Identity & Defaults -->
      <section class="border border-border bg-card rounded-ui overflow-hidden">
        <header class="border-b border-border bg-obi px-4 py-2.5 flex items-center gap-2">
          <Server class="h-3.5 w-3.5 text-muted shrink-0" />
          <span class="micro-label">INSTANCE IDENTITY &amp; DEFAULTS</span>
        </header>

        <div class="p-4 grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-4">
          <label class="block space-y-1">
            <span class="micro-label">Instance Name</span>
            <input v-model="general.instance_name" type="text" class="field text-base sm:text-sm" required />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Timezone</span>
            <input v-model="general.timezone" type="text" class="field font-mono text-base sm:text-sm" />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Default Language</span>
            <input v-model="general.language" type="text" class="field font-mono text-base sm:text-sm" />
          </label>
          <label class="block space-y-1">
            <span class="micro-label">Log Level</span>
            <select v-model="general.log_level" class="field text-base sm:text-sm">
              <option value="error">error</option>
              <option value="warn">warn</option>
              <option value="info">info</option>
              <option value="debug">debug</option>
              <option value="trace">trace</option>
            </select>
          </label>
        </div>

        <footer class="border-t border-border bg-obi px-4 py-2.5 flex flex-wrap items-center justify-end gap-2">
          <button
            v-if="hasUnsavedChanges"
            type="button"
            class="btn btn-sm"
            :disabled="savingGeneral"
            @click="discardChanges"
          >
            <RotateCcw class="h-3.5 w-3.5" />
            <span>Discard</span>
          </button>
          <button type="submit" class="btn btn-primary" :disabled="savingGeneral">
            <Loader2 v-if="savingGeneral" class="h-3.5 w-3.5 animate-spin" />
            <Save v-else class="h-3.5 w-3.5" />
            <span>Save Network &amp; URL Settings</span>
          </button>
        </footer>
      </section>
    </form>

    <!-- Tab 2: Proxy & Auth Diagnostics -->
    <section v-else class="space-y-4">
      <div class="flex flex-wrap items-center justify-between gap-2">
        <p class="text-xs text-muted">
          Live inspection of the TCP peer IP, proxy forwarding headers, and resolved origin as seen by Marquee on this request.
        </p>
        <button type="button" class="btn btn-sm" :disabled="loadingDiag" @click="loadDiagnostics">
          <RefreshCw class="h-3.5 w-3.5" :class="{ 'animate-spin': loadingDiag }" />
          <span>Refresh Live Probe</span>
        </button>
      </div>

      <div v-if="diagnostics" class="space-y-4">
        <div
          v-if="diagnostics.suggestions.length"
          class="border border-warn/40 bg-warn-soft rounded-ui p-3.5 space-y-1.5"
        >
          <div class="flex items-center gap-2 text-xs font-semibold text-warn">
            <AlertTriangle class="h-4 w-4 shrink-0" />
            <span>Proxy Configuration Suggestions</span>
          </div>
          <ul class="list-disc pl-5 space-y-1 text-xs text-fg">
            <li v-for="(s, idx) in diagnostics.suggestions" :key="idx">{{ s }}</li>
          </ul>
        </div>

        <!-- 3-Column Summary Cards -->
        <div class="grid grid-cols-1 sm:grid-cols-3 gap-3">
          <div class="border border-border bg-card rounded-ui p-3.5 space-y-2">
            <div class="flex items-center justify-between gap-2">
              <span class="micro-label">TCP PEER IP</span>
              <span
                class="font-mono text-[10px] px-1.5 py-0.5 rounded-ui border"
                :class="
                  diagnostics.matched_trusted_proxy
                    ? 'border-ok/40 bg-ok-soft text-ok'
                    : 'border-border bg-bg text-muted'
                "
              >
                {{ diagnostics.matched_trusted_proxy ? 'Trusted' : 'Untrusted' }}
              </span>
            </div>
            <div class="flex items-center justify-between gap-2">
              <span class="font-mono text-sm font-semibold text-fg break-all">
                {{ diagnostics.observed_peer_ip || 'unknown' }}
              </span>
              <button
                v-if="diagnostics.observed_peer_ip && !diagnostics.matched_trusted_proxy"
                type="button"
                class="btn btn-sm shrink-0"
                @click="trustObservedPeerIp"
              >
                <Plus class="h-3 w-3" />
                <span>Trust IP</span>
              </button>
            </div>
          </div>

          <div class="border border-border bg-card rounded-ui p-3.5 space-y-2">
            <div class="micro-label">RESOLVED CLIENT IP</div>
            <div class="font-mono text-sm font-semibold text-fg break-all">
              {{ diagnostics.effective_client_ip || 'unknown' }}
            </div>
            <div class="text-[11px] text-muted">
              Used for auth rate limiting and audit logs.
            </div>
          </div>

          <div class="border border-border bg-card rounded-ui p-3.5 space-y-2">
            <div class="flex items-center justify-between gap-2">
              <span class="micro-label">EFFECTIVE ORIGIN</span>
              <span
                class="font-mono text-[10px] px-1.5 py-0.5 rounded-ui border"
                :class="
                  diagnostics.is_https
                    ? 'border-ok/40 bg-ok-soft text-ok'
                    : 'border-warn/40 bg-warn-soft text-warn'
                "
              >
                {{ diagnostics.is_https ? 'HTTPS (Secure Cookies)' : 'HTTP' }}
              </span>
            </div>
            <div class="font-mono text-sm font-semibold text-fg break-all">
              {{ diagnostics.effective_origin || 'unknown' }}
            </div>
          </div>
        </div>

        <!-- Observed Headers + Forward-Auth Headers -->
        <div class="grid grid-cols-1 lg:grid-cols-2 gap-4">
          <div class="border border-border bg-card rounded-ui overflow-hidden">
            <header class="border-b border-border bg-obi px-4 py-2">
              <span class="micro-label">OBSERVED PROXY HEADERS</span>
            </header>
            <div class="divide-y divide-border font-mono text-xs">
              <div class="px-4 py-2 flex justify-between gap-3">
                <span class="text-muted shrink-0">Host</span>
                <span class="text-fg break-all text-right">{{ diagnostics.observed_headers.host || '—' }}</span>
              </div>
              <div class="px-4 py-2 flex justify-between gap-3">
                <span class="text-muted shrink-0">X-Forwarded-For</span>
                <span class="text-fg break-all text-right">{{ diagnostics.observed_headers.x_forwarded_for || '—' }}</span>
              </div>
              <div class="px-4 py-2 flex justify-between gap-3">
                <span class="text-muted shrink-0">X-Forwarded-Proto</span>
                <span class="text-fg break-all text-right">{{ diagnostics.observed_headers.x_forwarded_proto || '—' }}</span>
              </div>
              <div class="px-4 py-2 flex justify-between gap-3">
                <span class="text-muted shrink-0">X-Forwarded-Host</span>
                <span class="text-fg break-all text-right">{{ diagnostics.observed_headers.x_forwarded_host || '—' }}</span>
              </div>
              <div class="px-4 py-2 flex justify-between gap-3">
                <span class="text-muted shrink-0">CF-Connecting-IP</span>
                <span class="text-fg break-all text-right">{{ diagnostics.observed_headers.cf_connecting_ip || '—' }}</span>
              </div>
            </div>
          </div>

          <div class="border border-border bg-card rounded-ui overflow-hidden flex flex-col">
            <header class="border-b border-border bg-obi px-4 py-2">
              <span class="micro-label">DETECTED FORWARD-AUTH HEADERS</span>
            </header>
            <div
              v-if="Object.keys(diagnostics.detected_forward_auth_headers).length > 0"
              class="divide-y divide-border font-mono text-xs"
            >
              <div
                v-for="(val, key) in diagnostics.detected_forward_auth_headers"
                :key="key"
                class="px-4 py-2 flex justify-between gap-3"
              >
                <span class="text-muted shrink-0">{{ key }}</span>
                <span class="text-fg break-all text-right">{{ val }}</span>
              </div>
            </div>
            <div v-else class="p-4 text-xs text-muted my-auto">
              No Forward-Auth headers detected on this request.
            </div>
          </div>
        </div>

        <!-- Active Runtime & Callback URLs -->
        <div class="border border-border bg-card rounded-ui overflow-hidden">
          <header class="border-b border-border bg-obi px-4 py-2">
            <span class="micro-label">ACTIVE RUNTIME &amp; CALLBACK URLS</span>
          </header>
          <div class="divide-y divide-border font-mono text-xs">
            <div class="px-4 py-2 flex flex-wrap justify-between gap-2">
              <span class="text-muted">Active Trusted Proxies</span>
              <span class="text-fg break-all">
                {{ diagnostics.active_trusted_proxies.length ? diagnostics.active_trusted_proxies.join(', ') : 'None (direct only)' }}
              </span>
            </div>
            <div class="px-4 py-2 flex flex-wrap justify-between gap-2">
              <span class="text-muted">Subpath (Active / Mounted)</span>
              <span class="text-fg">
                {{ diagnostics.active_base_path || '/' }} / {{ diagnostics.mounted_base_path || '/' }}
              </span>
            </div>
            <div class="px-4 py-2 flex flex-wrap justify-between gap-2">
              <span class="text-muted">CSP frame-ancestors</span>
              <span class="text-fg break-all">{{ diagnostics.active_frame_ancestors }}</span>
            </div>
            <div class="px-4 py-2 flex items-center justify-between gap-2">
              <span class="text-muted shrink-0">OIDC Redirect URI</span>
              <div class="flex items-center gap-1.5 min-w-0">
                <span class="text-fg truncate">{{ diagnostics.oidc_callback_url }}</span>
                <button
                  type="button"
                  class="btn btn-sm shrink-0"
                  @click="copyText('diag-oidc', diagnostics.oidc_callback_url)"
                >
                  <Check v-if="copiedKey === 'diag-oidc'" class="h-3 w-3 text-ok" />
                  <Copy v-else class="h-3 w-3" />
                </button>
              </div>
            </div>
            <div class="px-4 py-2 flex items-center justify-between gap-2">
              <span class="text-muted shrink-0">Plex / Login Callback URL</span>
              <div class="flex items-center gap-1.5 min-w-0">
                <span class="text-fg truncate">{{ diagnostics.plex_callback_url }}</span>
                <button
                  type="button"
                  class="btn btn-sm shrink-0"
                  @click="copyText('diag-plex', diagnostics.plex_callback_url)"
                >
                  <Check v-if="copiedKey === 'diag-plex'" class="h-3 w-3 text-ok" />
                  <Copy v-else class="h-3 w-3" />
                </button>
              </div>
            </div>
          </div>
        </div>
      </div>
    </section>
  </div>
</template>
