import { ref } from 'vue';
import { defineStore } from 'pinia';
import { apiFetch } from '@/lib/api';

type PrefsDoc = Record<string, unknown>;

const PUT_DEBOUNCE_MS = 450;
/** Server cap is 64 KiB; stay safely below it. */
const MAX_PREFS_BYTES = 60 * 1024;

function isPlainObject(value: unknown): value is PrefsDoc {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

/**
 * Per-user UI preference document synced to `GET/PUT /api/v1/auth/me/preferences`.
 *
 * The server stores one JSON document (PUT replaces it), so every feature writes
 * its own top-level namespace (`appearance`, `dashboard`, `library`, `discover`, …)
 * through `setSection()` and this store merges + debounces the full-document PUT.
 * PUT requires cookie-session auth; failures degrade silently to local-only.
 */
export const usePreferencesStore = defineStore('preferences', () => {
  const doc = ref<PrefsDoc>({});
  const loaded = ref(false);
  const syncState = ref<'idle' | 'saving' | 'synced' | 'local'>('idle');
  let timer: ReturnType<typeof setTimeout> | null = null;
  let pending: Promise<boolean> | null = null;
  let pendingResolvers: Array<(ok: boolean) => void> = [];
  const listeners = new Set<(doc: PrefsDoc) => void>();

  function resolvePending(ok: boolean): void {
    if (pendingResolvers.length === 0) return;
    const resolvers = pendingResolvers;
    pendingResolvers = [];
    for (const resolve of resolvers) resolve(ok);
  }

  async function load(): Promise<PrefsDoc> {
    try {
      const raw = await apiFetch<unknown>('/api/v1/auth/me/preferences');
      doc.value = isPlainObject(raw) ? raw : {};
    } catch {
      doc.value = {};
    }
    loaded.value = true;
    for (const listener of listeners) listener(doc.value);
    return doc.value;
  }

  /** Called with the full document after every successful load (hydrate feature stores). */
  function onLoaded(listener: (doc: PrefsDoc) => void): () => void {
    listeners.add(listener);
    if (loaded.value) listener(doc.value);
    return () => listeners.delete(listener);
  }

  function getSection<T = unknown>(key: string): T | undefined {
    return doc.value[key] as T | undefined;
  }

  async function flush(): Promise<boolean> {
    if (timer) {
      clearTimeout(timer);
      timer = null;
    }
    const body = JSON.parse(JSON.stringify(doc.value)) as PrefsDoc;
    if (JSON.stringify(body).length > MAX_PREFS_BYTES) {
      syncState.value = 'local';
      resolvePending(false);
      return false;
    }
    syncState.value = 'saving';
    pending = apiFetch<unknown>('/api/v1/auth/me/preferences', { method: 'PUT', body })
      .then(() => {
        syncState.value = 'synced';
        resolvePending(true);
        return true;
      })
      .catch(() => {
        syncState.value = 'local';
        resolvePending(false);
        return false;
      });
    return pending;
  }

  /** Replace one top-level section and schedule a debounced PUT of the whole document. */
  function setSection(key: string, value: unknown, immediate = false): Promise<boolean> {
    // Plain JSON copy: never hand Vue reactive proxies to serializers/structuredClone.
    const plain = value === undefined ? undefined : JSON.parse(JSON.stringify(value));
    const next = { ...doc.value };
    if (plain === undefined) delete next[key];
    else next[key] = plain;
    doc.value = next;
    if (immediate) return flush();
    if (timer) clearTimeout(timer);
    return new Promise((resolve) => {
      pendingResolvers.push(resolve);
      timer = setTimeout(() => {
        void flush();
      }, PUT_DEBOUNCE_MS);
    });
  }

  function reset(): void {
    if (timer) clearTimeout(timer);
    timer = null;
    pending = null;
    resolvePending(false);
    doc.value = {};
    loaded.value = false;
    syncState.value = 'idle';
  }

  return { doc, loaded, syncState, load, onLoaded, getSection, setSection, flush, reset };
});
