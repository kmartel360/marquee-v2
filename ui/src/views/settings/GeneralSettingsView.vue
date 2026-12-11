<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from 'vue';
import {
  Activity,
  AlertTriangle,
  Check,
  CheckCircle2,
  Copy,
  Globe,
  Loader2,
  RefreshCw,
  Save,
} from 'lucide-vue-next';
import PageTabs from '@/components/primitives/PageTabs.vue';
import {
  getGeneralSettings,
  getProxyDiagnostics,
  putGeneralSettings,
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
  { id: 'direct', label: 'Direct (No Proxy)', cidrs: '', tip: 'Accessed directly on LAN without a reverse proxy.' },
  {
    id: 'npm',
    label: 'Nginx Proxy Manager',
    cidrs: '127.0.0.1/32,172.16.0.0/12,10.0.0.0/8,192.168.0.0/16',
    tip: 'Trusts Docker bridge and LAN proxy networks.',
    snippet:
      'proxy_set_header X-Forwarded-Proto $scheme;\nproxy_set_header X-Forwarded-Host $host;\nproxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;',
  },
  {
    id: 'caddy',
    label: 'Caddy',
    cidrs: '127.0.0.1/32,172.16.0.0/12',
    tip: 'Caddy forwards standard X-Forwarded-* headers automatically.',
    snippet: 'marquee.example.com {\n    reverse_proxy marquee:9898\n}',
  },
  {
    id: 'traefik',
    label: 'Traefik',
    cidrs: '127.0.0.1/32,172.16.0.0/12,10.0.0.0/8',
    tip: 'Trusts standard Docker / Kubernetes Traefik ingress networks.',
  },
  {
    id: 'cloudflare',
    label: 'Cloudflare Tunnel',
    cidrs: '127.0.0.1/32,172.16.0.0/12,10.0.0.0/8,192.168.0.0/16',
    tip: 'Set TRUST_CF_CONNECTING_IP=true if routing through cloudflared.',
  },
  {
    id: 'pangolin',
    label: 'Pangolin / Newt',
    cidrs: '127.0.0.1/32,172.16.0.0/12,10.0.0.0/8,192.168.0.0/16',
    tip: 'Trusts local tunnel and container bridge subnets.',
  },
  {
    id: 'tailscale',
    label: 'Tailscale Serve',
    cidrs: '127.0.0.1/32,::1/128,172.16.0.0/12',
    tip: 'Trusts loopback and local Tailscale proxy sidecars.',
  },
  { id: 'custom', label: 'Custom CIDRs', cidrs: '', tip: 'Enter specific trusted proxy IPs or CIDR ranges.' },
];

const activeTab = ref<'general' | 'diagnostics'>('general');
const loading = ref(true);
const savingGeneral = ref(false);
const loadingDiag = ref(false);
const error = ref('');
const feedback = ref('');
const copiedKey = ref<string | null>(null);

const selectedPreset = ref('direct');
const trustedProxiesText = ref('');
const diagnostics = ref<ProxyDiagnosticsResponse | null>(null);

const general = reactive({
  instance_name: 'Marquee',
  public_url: '',
  trusted_proxies: [] as string[],
  frame_ancestors: "'self'",
  timezone: 'UTC',
  language: 'en',
  log_level: 'info',
  analytics_enabled: false,
});

const activePreset = computed(
  () => PROXY_PRESETS.find((p) => p.id === selectedPreset.value) ?? PROXY_PRESETS[PROXY_PRESETS.length - 1]!,
);

const effectiveOrigin = computed(() => {
  const configured = general.public_url.trim().replace(/\/+$/, '');
  if (configured) return configured;
  return typeof window !== 'undefined' ? window.location.origin : 'http://localhost:9898';
});

const tabs = computed(() => [
  { id: 'general', label: 'Instance & Reverse Proxy', icon: Globe },
  { id: 'diagnostics', label: 'Proxy Diagnostics', icon: Activity },
]);

function onPresetChange(): void {
  const preset = activePreset.value;
  if (preset.id === 'direct') {
    trustedProxiesText.value = '';
  } else if (preset.id !== 'custom') {
    trustedProxiesText.value = preset.cidrs;
  }
}

function useCurrentBrowserUrl(): void {
  if (typeof window === 'undefined') return;
  general.public_url = window.location.origin;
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
    trustedProxiesText.value = (g.trusted_proxies ?? []).join(',');
    const matched = PROXY_PRESETS.find((p) => p.cidrs && p.cidrs === trustedProxiesText.value);
    selectedPreset.value = !trustedProxiesText.value ? 'direct' : matched ? matched.id : 'custom';
    diagnostics.value = d;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load general settings.';
  } finally {
    loading.value = false;
  }
}

async function saveGeneral(): Promise<void> {
  savingGeneral.value = true;
  error.value = '';
  feedback.value = '';
  try {
    const trusted_proxies = trustedProxiesText.value
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean);
    const saved = await putGeneralSettings({
      ...general,
      trusted_proxies,
      frame_ancestors: general.frame_ancestors.trim() || "'self'",
    });
    Object.assign(general, saved);
    trustedProxiesText.value = (saved.trusted_proxies ?? []).join(',');
    feedback.value = 'General & reverse-proxy settings saved.';
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save general settings.';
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
    <p class="text-sm text-muted">
      Instance identity, public URL subpath routing, reverse-proxy trust configuration, and live header diagnostics.
    </p>

    <PageTabs v-model="activeTab" :tabs="tabs" aria-label="General settings sections" />

    <div
      v-if="feedback"
      class="flex items-center gap-2 border border-ok/40 bg-ok-soft text-ok px-3.5 py-2.5 rounded-ui text-xs font-mono"
      role="status"
    >
      <CheckCircle2 class="h-4 w-4 shrink-0" />
      <span>{{ feedback }}</span>
    </div>
    <p v-if="error" class="alert alert-err" role="alert">{{ error }}</p>

    <div v-if="loading" class="py-12 flex items-center justify-center gap-2 text-muted font-mono text-xs">
      <Loader2 class="h-5 w-5 animate-spin text-accent" />
      <span>Loading settings…</span>
    </div>

    <!-- Tab 1: Instance & Reverse Proxy -->
    <form
      v-else-if="activeTab === 'general'"
      class="border border-border bg-card rounded-ui overflow-hidden"
      @submit.prevent="saveGeneral"
    >
      <header class="border-b border-border bg-obi px-4 py-2.5">
        <span class="micro-label">INSTANCE IDENTITY &amp; REVERSE PROXY</span>
      </header>

      <div class="p-4 space-y-4">
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-4">
          <label class="block space-y-1">
            <span class="micro-label">Instance Name</span>
            <input v-model="general.instance_name" type="text" class="field text-base sm:text-sm" required />
          </label>
          <div class="space-y-1">
            <div class="flex items-center justify-between gap-2">
              <span class="micro-label">Public URL (Reverse Proxy / Subpath)</span>
              <button type="button" class="text-[11px] font-mono text-accent hover:underline" @click="useCurrentBrowserUrl">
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

        <div class="grid grid-cols-1 sm:grid-cols-3 gap-4">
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

        <!-- Reverse Proxy Presets -->
        <div class="border-t border-border pt-4 space-y-3">
          <div class="grid grid-cols-1 sm:grid-cols-2 gap-4">
            <label class="block space-y-1">
              <span class="micro-label">Reverse Proxy Preset</span>
              <select v-model="selectedPreset" class="field text-base sm:text-sm" @change="onPresetChange">
                <option v-for="p in PROXY_PRESETS" :key="p.id" :value="p.id">{{ p.label }}</option>
              </select>
            </label>
            <label class="block space-y-1">
              <span class="micro-label">CSP frame-ancestors</span>
              <input
                v-model="general.frame_ancestors"
                type="text"
                class="field font-mono text-base sm:text-sm"
                placeholder="'self'"
              />
            </label>
          </div>

          <p class="text-xs text-muted">{{ activePreset.tip }}</p>

          <label class="block space-y-1">
            <span class="micro-label">Trusted Proxies (comma-separated CIDRs / IPs)</span>
            <input
              v-model="trustedProxiesText"
              type="text"
              class="field font-mono text-base sm:text-sm"
              placeholder="127.0.0.1/32,172.16.0.0/12"
            />
          </label>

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
        </div>

        <!-- Derived Callback Endpoints -->
        <div class="border border-border bg-bg rounded-ui p-3 space-y-2 font-mono text-xs">
          <div class="micro-label text-[10px]">DERIVED CALLBACK ENDPOINTS</div>
          <div class="flex items-center justify-between gap-2">
            <span class="text-muted shrink-0">OIDC Redirect URI</span>
            <div class="flex items-center gap-1.5 min-w-0">
              <span class="text-fg truncate">{{ effectiveOrigin }}/auth/oidc/callback</span>
              <button
                type="button"
                class="btn btn-sm shrink-0"
                @click="copyText('oidc', `${effectiveOrigin}/auth/oidc/callback`)"
              >
                <Check v-if="copiedKey === 'oidc'" class="h-3 w-3 text-ok" />
                <Copy v-else class="h-3 w-3" />
              </button>
            </div>
          </div>
          <div class="flex items-center justify-between gap-2">
            <span class="text-muted shrink-0">*arr v3 Shim Base</span>
            <div class="flex items-center gap-1.5 min-w-0">
              <span class="text-fg truncate">{{ effectiveOrigin }}/api/v3</span>
              <button type="button" class="btn btn-sm shrink-0" @click="copyText('arr', `${effectiveOrigin}/api/v3`)">
                <Check v-if="copiedKey === 'arr'" class="h-3 w-3 text-ok" />
                <Copy v-else class="h-3 w-3" />
              </button>
            </div>
          </div>
        </div>
      </div>

      <footer class="border-t border-border bg-obi px-4 py-2.5 flex justify-end">
        <button type="submit" class="btn btn-primary" :disabled="savingGeneral">
          <Loader2 v-if="savingGeneral" class="h-3.5 w-3.5 animate-spin" />
          <Save v-else class="h-3.5 w-3.5" />
          <span>Save General Settings</span>
        </button>
      </footer>
    </form>

    <!-- Tab 2: Proxy Diagnostics -->
    <section v-else class="space-y-4">
      <div class="flex justify-end">
        <button type="button" class="btn btn-sm" :disabled="loadingDiag" @click="loadDiagnostics">
          <RefreshCw class="h-3.5 w-3.5" :class="{ 'animate-spin': loadingDiag }" />
          <span>Refresh Live Probe</span>
        </button>
      </div>

      <div v-if="diagnostics" class="space-y-4">
        <div v-if="diagnostics.suggestions.length" class="border border-warn/40 bg-warn-soft rounded-ui p-3.5 space-y-1.5">
          <div class="flex items-center gap-2 text-xs font-semibold text-warn">
            <AlertTriangle class="h-4 w-4 shrink-0" />
            <span>Proxy Configuration Suggestions</span>
          </div>
          <ul class="list-disc pl-5 space-y-1 text-xs text-fg">
            <li v-for="(s, idx) in diagnostics.suggestions" :key="idx">{{ s }}</li>
          </ul>
        </div>

        <div class="grid grid-cols-2 sm:grid-cols-4 gap-3">
          <div class="border border-border bg-card rounded-ui p-3 space-y-1">
            <div class="micro-label">PEER IP</div>
            <div class="font-mono text-xs font-semibold text-fg">{{ diagnostics.observed_peer_ip || 'unknown' }}</div>
          </div>
          <div class="border border-border bg-card rounded-ui p-3 space-y-1">
            <div class="micro-label">EFFECTIVE CLIENT IP</div>
            <div class="font-mono text-xs font-semibold text-fg">{{ diagnostics.effective_client_ip || 'unknown' }}</div>
          </div>
          <div class="border border-border bg-card rounded-ui p-3 space-y-1">
            <div class="micro-label">TRUSTED PROXY</div>
            <div class="font-mono text-xs font-semibold" :class="diagnostics.matched_trusted_proxy ? 'text-ok' : 'text-muted'">
              {{ diagnostics.matched_trusted_proxy ? 'Matched' : 'Not Matched' }}
            </div>
          </div>
          <div class="border border-border bg-card rounded-ui p-3 space-y-1">
            <div class="micro-label">HTTPS DETECTED</div>
            <div class="font-mono text-xs font-semibold" :class="diagnostics.is_https ? 'text-ok' : 'text-warn'">
              {{ diagnostics.is_https ? 'Yes' : 'No' }}
            </div>
          </div>
        </div>

        <div class="border border-border bg-card rounded-ui overflow-hidden">
          <header class="border-b border-border bg-obi px-4 py-2">
            <span class="micro-label">OBSERVED PROXY HEADERS</span>
          </header>
          <div class="divide-y divide-border font-mono text-xs">
            <div class="px-4 py-2 flex justify-between gap-2">
              <span class="text-muted">Host</span>
              <span class="text-fg break-all">{{ diagnostics.observed_headers.host || '—' }}</span>
            </div>
            <div class="px-4 py-2 flex justify-between gap-2">
              <span class="text-muted">X-Forwarded-For</span>
              <span class="text-fg break-all">{{ diagnostics.observed_headers.x_forwarded_for || '—' }}</span>
            </div>
            <div class="px-4 py-2 flex justify-between gap-2">
              <span class="text-muted">X-Forwarded-Proto</span>
              <span class="text-fg break-all">{{ diagnostics.observed_headers.x_forwarded_proto || '—' }}</span>
            </div>
            <div class="px-4 py-2 flex justify-between gap-2">
              <span class="text-muted">X-Forwarded-Host</span>
              <span class="text-fg break-all">{{ diagnostics.observed_headers.x_forwarded_host || '—' }}</span>
            </div>
            <div class="px-4 py-2 flex justify-between gap-2">
              <span class="text-muted">CF-Connecting-IP</span>
              <span class="text-fg break-all">{{ diagnostics.observed_headers.cf_connecting_ip || '—' }}</span>
            </div>
          </div>
        </div>

        <div
          v-if="Object.keys(diagnostics.detected_forward_auth_headers).length > 0"
          class="border border-border bg-card rounded-ui overflow-hidden"
        >
          <header class="border-b border-border bg-obi px-4 py-2">
            <span class="micro-label">DETECTED FORWARD-AUTH HEADERS</span>
          </header>
          <div class="divide-y divide-border font-mono text-xs">
            <div
              v-for="(val, key) in diagnostics.detected_forward_auth_headers"
              :key="key"
              class="px-4 py-2 flex justify-between gap-2"
            >
              <span class="text-muted">{{ key }}</span>
              <span class="text-fg break-all">{{ val }}</span>
            </div>
          </div>
        </div>
      </div>
    </section>
  </div>
</template>
