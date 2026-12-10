<script setup lang="ts">
import { ref } from 'vue';
import { useRouter } from 'vue-router';
import { useI18n } from 'vue-i18n';
import MarqueeLogo from '@/components/MarqueeLogo.vue';
import { ApiClientError } from '@/lib/api';
import { useAuthStore } from '@/stores/auth';
import { useShellStore } from '@/stores/shell';

const { t } = useI18n();
const router = useRouter();
const auth = useAuthStore();
const shell = useShellStore();

const username = ref('');
const email = ref('');
const password = ref('');
const errorMsg = ref('');
const submitting = ref(false);

async function submit(): Promise<void> {
  errorMsg.value = '';
  submitting.value = true;
  try {
    await auth.setup({
      username: username.value.trim(),
      email: email.value.trim() || null,
      password: password.value,
    });
    await shell.initShellTelemetry();
    await router.replace('/');
  } catch (err) {
    errorMsg.value =
      err instanceof ApiClientError ? err.message : t('auth.login.failed');
  } finally {
    submitting.value = false;
  }
}
</script>

<template>
  <div class="flex min-h-dvh items-center justify-center bg-bg px-4 py-8 text-fg">
    <div class="w-full max-w-sm border border-border-strong bg-card rounded-ui overflow-hidden">
      <div class="border-b border-border bg-rail px-5 py-4 text-rail-fg">
        <MarqueeLogo />
      </div>

      <form class="p-5 space-y-4" @submit.prevent="submit">
        <div>
          <h1 class="text-base font-semibold tracking-tight text-fg">
            {{ t('auth.setup.title') }}
          </h1>
          <p class="mt-1 text-xs text-muted">
            {{ t('auth.setup.subtitle') }}
          </p>
        </div>

        <div
          v-if="errorMsg"
          role="alert"
          class="border border-err/50 bg-err-soft px-3 py-2 text-xs text-err rounded-ui"
        >
          {{ errorMsg }}
        </div>

        <div class="space-y-1.5">
          <label for="setup-username" class="block text-xs font-medium text-fg">
            {{ t('auth.setup.username') }}
          </label>
          <input
            id="setup-username"
            v-model="username"
            type="text"
            autocomplete="username"
            required
            class="h-10 sm:h-9 w-full border border-border bg-bg px-3 text-base sm:text-sm text-fg rounded-ui focus:border-border-strong focus:outline-none"
          />
        </div>

        <div class="space-y-1.5">
          <label for="setup-email" class="block text-xs font-medium text-fg">
            {{ t('auth.setup.email') }}
          </label>
          <input
            id="setup-email"
            v-model="email"
            type="email"
            autocomplete="email"
            class="h-10 sm:h-9 w-full border border-border bg-bg px-3 text-base sm:text-sm text-fg rounded-ui focus:border-border-strong focus:outline-none"
          />
        </div>

        <div class="space-y-1.5">
          <label for="setup-password" class="block text-xs font-medium text-fg">
            {{ t('auth.setup.password') }}
          </label>
          <input
            id="setup-password"
            v-model="password"
            type="password"
            autocomplete="new-password"
            required
            class="h-10 sm:h-9 w-full border border-border bg-bg px-3 text-base sm:text-sm text-fg rounded-ui focus:border-border-strong focus:outline-none"
          />
        </div>

        <button
          type="submit"
          :disabled="submitting"
          class="h-10 sm:h-9 w-full bg-accent text-xs font-semibold text-accent-fg rounded-ui cursor-pointer disabled:opacity-55"
        >
          {{ submitting ? t('auth.setup.creating') : t('auth.setup.submit') }}
        </button>
      </form>
    </div>
  </div>
</template>
